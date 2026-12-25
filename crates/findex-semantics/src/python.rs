//! Python and its stub files to `ir`.

use crate::ir::*;
use crate::lower::{children, has_token, Lower, MAX_DEPTH};
use tree_sitter::Node;

pub fn lower(names: &Names, path: &str, source: &str, library: bool) -> Option<File> {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .ok()?;
    let tree = parser.parse(source, None)?;
    let mut lower = Lower::new(names, path, source, Lang::Py, library);
    lower.file.has_errors = tree.root_node().has_error();
    lower.py_block(tree.root_node());
    lower.join_overloads();
    Some(lower.file)
}

/// Does control never reach what follows this block?
fn leaves(node: Node) -> bool {
    match node.kind() {
        "return_statement" | "raise_statement" | "continue_statement" | "break_statement" => true,
        "block" => children(node).last().is_some_and(|n| leaves(*n)),
        _ => false,
    }
}

/// Version that decides `sys.version_info` conditions.
const PYTHON: (u32, u32) = (3, 13);

impl<'a> Lower<'a> {
    fn py_block(&mut self, node: Node) {
        let from = self.scope;
        for item in children(node) {
            self.py_statement(item);
            let (test, yes) = match item.kind() {
                "assert_statement" => (item.named_child(0), true),
                "if_statement" => {
                    let alone = item.child_by_field_name("alternative").is_none();
                    let gone = item.child_by_field_name("consequence").is_some_and(leaves);
                    (
                        item.child_by_field_name("condition")
                            .filter(|_| alone && gone),
                        false,
                    )
                }
                _ => (None, false),
            };
            if let Some(test) = test {
                let guards = self.py_guards(test, yes, item.end_byte());
                self.file.scopes[from as usize].guards.extend(guards);
            }
        }
    }

    /// A block that may not run: a scope of its own, so that flow is known, though its names belong to the function.
    fn py_branch(&mut self, node: Node, test: Option<(Node, bool)>) {
        let outer = self.scope;
        let scope = self.push_scope(ScopeKind::Block, self.def, node.start_byte());
        if let Some((test, yes)) = test {
            let guards = self.py_guards(test, yes, node.start_byte());
            self.file.scopes[scope as usize].guards = guards;
        }
        if node.kind() == "block" {
            self.py_block(node);
        } else {
            self.py_statement(node);
        }
        self.scope = outer;
    }

    /// Conditions with one answer on every current Python: `sys.version_info >= (3, 11)`, `TYPE_CHECKING`.
    fn known(&self, test: Node) -> Option<bool> {
        match test.kind() {
            "identifier" | "attribute" => {
                let name = self.text(test);
                (name == "TYPE_CHECKING" || name.ends_with(".TYPE_CHECKING")).then_some(true)
            }
            "parenthesized_expression" => self.known(test.named_child(0)?),
            "not_operator" => Some(!self.known(test.child_by_field_name("argument")?)?),
            "boolean_operator" => {
                let left = self.known(test.child_by_field_name("left")?);
                let right = self.known(test.child_by_field_name("right")?);
                let any = has_token(test, "or");
                if left == Some(any) || right == Some(any) {
                    Some(any)
                } else {
                    left.and(right)
                }
            }
            "comparison_operator" => {
                let left = self.text(test.named_child(0)?);
                if left != "sys.version_info" && left != "version_info" {
                    return None;
                }
                let right = test.named_child(1).filter(|r| r.kind() == "tuple")?;
                let part = |i| self.text(right.named_child(i)?).parse::<u32>().ok();
                let wanted = (part(0)?, part(1).unwrap_or(0));
                if has_token(test, ">=") || has_token(test, ">") {
                    Some(PYTHON >= wanted)
                } else if has_token(test, "<") || has_token(test, "<=") {
                    Some(PYTHON < wanted)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Drops the names that a branch which never runs would bind.
    fn forget(&mut self, branch: Node) {
        let gone = branch.start_byte() as u32..branch.end_byte() as u32;
        let scope = self.function_scope() as usize;
        self.file.scopes[scope].names.retain(|_, bindings| {
            bindings.retain(|b| !gone.contains(&b.at));
            !bindings.is_empty()
        });
        if let (ScopeKind::Class, Some(class)) =
            (self.file.scopes[scope].kind, self.file.scopes[scope].owner)
        {
            self.d(class).members.retain(|m| !gone.contains(&m.at));
        }
    }

    fn py_statement(&mut self, node: Node) {
        if self.depth > MAX_DEPTH {
            return;
        }
        self.depth += 1;
        self.py_statement_inner(node);
        self.depth -= 1;
    }

    fn py_bind(&mut self, name: Sym, kind: Bind, at: usize, end: usize) {
        let scope = self.function_scope();
        let already = &self.file.scopes[scope as usize].names;
        if let Some(Binding {
            kind: Bind::Outer, ..
        }) = already.get(&name).and_then(|b| b.first())
        {
            // `global x`: the module's name. `nonlocal x`: the nearest function that has it.
            let mut at_scope = self.file.scopes[scope as usize].parent;
            let mut target = 0;
            while let Some(s) = at_scope {
                if self.file.scopes[s as usize].kind == ScopeKind::Function
                    && self.file.scopes[s as usize].names.contains_key(&name)
                {
                    target = s;
                    break;
                }
                at_scope = self.file.scopes[s as usize].parent;
            }
            self.bind(target, name, kind, at, end);
            return;
        }
        self.bind(scope, name, kind, at, end);
    }

    fn py_statement_inner(&mut self, node: Node) {
        match node.kind() {
            "expression_statement" => {
                for child in children(node) {
                    self.py_statement(child);
                }
            }
            "assignment" => self.py_assignment(node),
            "augmented_assignment" => {
                let left = node.child_by_field_name("left").map(|n| self.py(n));
                let _ = (left, node.child_by_field_name("right").map(|n| self.py(n)));
            }
            "import_statement" => {
                for one in children(node) {
                    let (name, alias) = match one.kind() {
                        "aliased_import" => (
                            one.child_by_field_name("name"),
                            one.child_by_field_name("alias"),
                        ),
                        _ => (Some(one), None),
                    };
                    let Some(name) = name else { continue };
                    let module = self.sym(name);
                    match alias {
                        Some(alias) => {
                            let local = self.sym(alias);
                            self.py_bind(
                                local,
                                Bind::Import(module, None, true),
                                alias.start_byte(),
                                node.end_byte(),
                            );
                        }
                        None => {
                            // `import a.b` binds `a`.
                            let first = self.text(name).split('.').next().unwrap_or_default();
                            let local = self.names.id(first);
                            self.py_bind(
                                local,
                                Bind::Import(module, None, false),
                                name.start_byte(),
                                node.end_byte(),
                            );
                        }
                    }
                }
            }
            "import_from_statement" => {
                let Some(module) = node.child_by_field_name("module_name") else {
                    return;
                };
                let from = self.sym(module);
                for one in children(node) {
                    if one == module {
                        continue;
                    }
                    let (name, alias) = match one.kind() {
                        "aliased_import" => (
                            one.child_by_field_name("name"),
                            one.child_by_field_name("alias"),
                        ),
                        "wildcard_import" => {
                            if self.function_scope() == 0 {
                                self.file.stars.push(from);
                            }
                            continue;
                        }
                        _ => (Some(one), None),
                    };
                    let Some(name) = name else { continue };
                    let sym = self.sym(name);
                    let local = alias.map_or(sym, |a| self.sym(a));
                    self.file.imports.push(ImportSite {
                        at: name.start_byte() as u32,
                        name: sym,
                        local,
                        module: from,
                    });
                    self.py_bind(
                        local,
                        Bind::Import(from, Some(sym), false),
                        alias.unwrap_or(name).start_byte(),
                        node.end_byte(),
                    );
                }
            }
            "future_import_statement"
            | "pass_statement"
            | "break_statement"
            | "continue_statement"
            | "comment" => {}
            "global_statement" | "nonlocal_statement" => {
                let scope = self.function_scope();
                for one in children(node) {
                    let sym = self.sym(one);
                    self.bind(scope, sym, Bind::Outer, one.start_byte(), node.end_byte());
                }
            }
            "function_definition" | "class_definition" => {
                self.py_definition(node, &[]);
            }
            "decorated_definition" => {
                let decorators: Vec<Node> = children(node)
                    .into_iter()
                    .filter(|c| c.kind() == "decorator")
                    .collect();
                if let Some(inner) = node.child_by_field_name("definition") {
                    self.py_definition(inner, &decorators);
                }
            }
            "if_statement" => {
                let test = node.child_by_field_name("condition");
                if let Some(test) = test {
                    self.py(test);
                }
                let holds = test.and_then(|t| self.known(t));
                if let Some(body) = node.child_by_field_name("consequence") {
                    self.py_branch(body, test.map(|t| (t, true)));
                    if holds == Some(false) {
                        self.forget(body);
                    }
                }
                let mut cursor = node.walk();
                let others: Vec<Node> = node
                    .children_by_field_name("alternative", &mut cursor)
                    .collect();
                for other in others {
                    let outer = self.scope;
                    // What failed before holds for the rest.
                    let scope = self.push_scope(ScopeKind::Block, self.def, other.start_byte());
                    if let Some(test) = test {
                        let guards = self.py_guards(test, false, other.start_byte());
                        self.file.scopes[scope as usize].guards = guards;
                    }
                    let own = other.child_by_field_name("condition");
                    if let Some(own) = own {
                        self.py(own);
                    }
                    if let Some(body) = other
                        .child_by_field_name("consequence")
                        .or_else(|| other.child_by_field_name("body"))
                    {
                        self.py_branch(body, own.map(|t| (t, true)));
                    }
                    self.scope = outer;
                    if holds == Some(true) {
                        self.forget(other);
                    }
                }
            }
            "while_statement" => {
                let test = node.child_by_field_name("condition");
                if let Some(test) = test {
                    self.py(test);
                }
                if let Some(body) = node.child_by_field_name("body") {
                    self.py_branch(body, test.map(|t| (t, true)));
                }
                if let Some(other) = node
                    .child_by_field_name("alternative")
                    .and_then(|a| a.child_by_field_name("body"))
                {
                    self.py_branch(other, None);
                }
            }
            "for_statement" => {
                let value = node.child_by_field_name("right").map(|v| self.py(v));
                let from = if has_token(node, "async") {
                    From::AsyncItems
                } else {
                    From::Items
                };
                if let Some(left) = node.child_by_field_name("left") {
                    let var = Var {
                        ty: None,
                        value,
                        from,
                        path: Vec::new(),
                        constant: false,
                    };
                    let end = node
                        .child_by_field_name("body")
                        .map_or(node.end_byte(), |b| b.start_byte());
                    self.py_target(left, var, end);
                }
                if let Some(body) = node.child_by_field_name("body") {
                    self.py_branch(body, None);
                }
                if let Some(other) = node
                    .child_by_field_name("alternative")
                    .and_then(|a| a.child_by_field_name("body"))
                {
                    self.py_branch(other, None);
                }
            }
            "with_statement" => {
                let from = if has_token(node, "async") {
                    From::AsyncEnter
                } else {
                    From::Enter
                };
                for clause in children(node)
                    .into_iter()
                    .filter(|c| c.kind() == "with_clause")
                {
                    for item in children(clause) {
                        let Some(value) = item.child_by_field_name("value") else {
                            continue;
                        };
                        if value.kind() == "as_pattern" {
                            let inner = value.named_child(0).map(|v| self.py(v));
                            if let Some(target) = value
                                .child_by_field_name("alias")
                                .and_then(|t| t.named_child(0))
                            {
                                let var = Var {
                                    ty: None,
                                    value: inner,
                                    from,
                                    path: Vec::new(),
                                    constant: false,
                                };
                                self.py_target(target, var, item.end_byte());
                            }
                        } else {
                            self.py(value);
                        }
                    }
                }
                if let Some(body) = node.child_by_field_name("body") {
                    self.py_block(body);
                }
            }
            "try_statement" => {
                for part in children(node) {
                    match part.kind() {
                        "block" => self.py_branch(part, None),
                        "except_clause" | "except_group_clause" => {
                            let outer = self.scope;
                            self.push_scope(ScopeKind::Block, self.def, part.start_byte());
                            for one in children(part) {
                                match one.kind() {
                                    "block" => self.py_block(one),
                                    "as_pattern" => {
                                        let inner = one.named_child(0).map(|v| self.py(v));
                                        if let Some(target) = one
                                            .child_by_field_name("alias")
                                            .and_then(|t| t.named_child(0))
                                        {
                                            let var = Var {
                                                ty: None,
                                                value: inner,
                                                from: From::Caught,
                                                path: Vec::new(),
                                                constant: false,
                                            };
                                            self.py_target(target, var, one.end_byte());
                                        }
                                    }
                                    _ => {
                                        self.py(one);
                                    }
                                }
                            }
                            self.scope = outer;
                        }
                        _ => {
                            for one in children(part).into_iter().filter(|c| c.kind() == "block") {
                                self.py_block(one);
                            }
                        }
                    }
                }
            }
            "match_statement" => {
                let mut cursor = node.walk();
                let subjects: Vec<Node> = node
                    .children_by_field_name("subject", &mut cursor)
                    .collect();
                let on: Vec<ExprId> = subjects.into_iter().map(|s| self.py(s)).collect();
                for case in node
                    .child_by_field_name("body")
                    .map(children)
                    .unwrap_or_default()
                {
                    if case.kind() != "case_clause" {
                        continue;
                    }
                    let outer = self.scope;
                    let scope = self.push_scope(ScopeKind::Block, self.def, case.start_byte());
                    for part in children(case) {
                        match part.kind() {
                            "case_pattern" => {
                                let class = self.py_pattern(part);
                                let path =
                                    on.first().and_then(|o| self.file.exprs[*o as usize].path);
                                if let (Some(class), Some(path)) = (class, path) {
                                    let from = part.end_byte() as u32;
                                    self.file.scopes[scope as usize].guards.push(Guard {
                                        path,
                                        test: Test::Is(class),
                                        yes: true,
                                        from,
                                    });
                                }
                            }
                            "if_clause" => {
                                if let Some(test) = part.named_child(0) {
                                    self.py(test);
                                }
                            }
                            "block" => self.py_block(part),
                            _ => {}
                        }
                    }
                    self.scope = outer;
                }
            }
            "return_statement" => {
                for child in children(node) {
                    let value = self.py(child);
                    if let Some(def) = self.def {
                        self.d(def).returns.push(value);
                        self.context(value, Context::Return(def));
                    }
                }
            }
            "type_alias_statement" => {
                let parts = children(node);
                if let [left, right, ..] = &parts[..] {
                    let name = left.named_child(0).unwrap_or(*left);
                    let name = name
                        .named_child(0)
                        .filter(|n| n.kind() == "identifier")
                        .unwrap_or(name);
                    let sym = self.sym(name);
                    let def = self.new_def(DefKind::Alias, Some(sym), name.start_byte(), node);
                    let ty = self.annotation(*right);
                    self.d(def).alias = Some(ty);
                    self.py_bind(sym, Bind::Def(def), name.start_byte(), node.end_byte());
                }
            }
            "block" => self.py_block(node),
            "assert_statement" | "raise_statement" | "delete_statement" | "print_statement"
            | "exec_statement" => {
                for child in children(node) {
                    self.py(child);
                }
            }
            _ => {
                self.py(node);
            }
        }
    }

    /// `case Point(x=0):`: the class, when the whole pattern is one; names it binds have no known type.
    fn py_pattern(&mut self, node: Node) -> Option<ExprId> {
        let inner = node.named_child(0)?;
        let mut pending = vec![inner];
        let mut class = None;
        while let Some(one) = pending.pop() {
            match one.kind() {
                "class_pattern" => {
                    if let Some(name) = one.named_child(0) {
                        let last = name.kind() == "dotted_name";
                        let parts = if last { children(name) } else { vec![name] };
                        let mut value = None;
                        for part in parts {
                            let sym = self.sym(part);
                            let kind = match value {
                                Some(object) => Expr::Member(object, sym),
                                None => Expr::Name(sym),
                            };
                            let id = self.expr(kind, part.start_byte(), name.start_byte());
                            self.site(part.start_byte(), sym, Role::Value, What::Expr(id));
                            value = Some(id);
                        }
                        if one == inner {
                            class = value;
                        }
                    }
                    pending.extend(children(one).into_iter().skip(1));
                }
                "dotted_name" => {
                    let parts = children(one);
                    if let [only] = parts[..] {
                        let sym = self.sym(only);
                        let var = Var {
                            ty: None,
                            value: None,
                            from: From::Value,
                            path: Vec::new(),
                            constant: false,
                        };
                        self.py_bind(sym, Bind::Var(var), only.start_byte(), only.end_byte());
                    } else {
                        let mut value = None;
                        for part in parts {
                            let sym = self.sym(part);
                            let kind = match value {
                                Some(object) => Expr::Member(object, sym),
                                None => Expr::Name(sym),
                            };
                            let id = self.expr(kind, part.start_byte(), one.start_byte());
                            self.site(part.start_byte(), sym, Role::Value, What::Expr(id));
                            value = Some(id);
                        }
                    }
                }
                _ => pending.extend(children(one)),
            }
        }
        class
    }

    fn py_assignment(&mut self, node: Node) {
        let Some(left) = node.child_by_field_name("left") else {
            return;
        };
        let ty = node.child_by_field_name("type").map(|t| self.annotation(t));
        let mut targets = vec![left];
        let mut right = node.child_by_field_name("right");
        while let Some(next) = right.filter(|r| r.kind() == "assignment") {
            targets.extend(next.child_by_field_name("left"));
            right = next.child_by_field_name("right");
        }
        let value = right.map(|r| self.py(r));
        if let (Some(value), Some(ty)) = (value, ty) {
            self.context(value, Context::Typed(ty));
        }
        if let (Some(value), true) = (value, ty.is_none()) {
            if let Expr::Def(def) = self.file.exprs[value as usize].kind {
                if left.kind() == "identifier" && self.file.defs[def as usize].name.is_none() {
                    self.d(def).is_arrow = true;
                }
            }
        }
        for target in targets {
            let var = Var {
                ty,
                value,
                from: From::Value,
                path: Vec::new(),
                constant: false,
            };
            self.py_target(target, var, node.end_byte());
        }
    }

    fn py_target(&mut self, node: Node, var: Var, end: usize) {
        match node.kind() {
            "identifier" => {
                let sym = self.sym(node);
                let class =
                    self.file.scopes[self.function_scope() as usize].kind == ScopeKind::Class;
                if let (true, Some(def)) = (class, self.def) {
                    self.d(def).members.push(Member {
                        name: Some(sym),
                        at: node.start_byte() as u32,
                        kind: MemberKind::Field(var.clone()),
                        is_static: true,
                    });
                }
                self.py_bind(sym, Bind::Var(var), node.start_byte(), end);
            }
            "attribute" => {
                let id = self.py(node);
                let (Expr::Member(object, name), at) = (
                    self.file.exprs[id as usize].kind.clone(),
                    self.file.exprs[id as usize].at,
                ) else {
                    return;
                };
                let Expr::Name(object) = self.file.exprs[object as usize].kind else {
                    return;
                };
                // `self.x = v` in a method declares a field of the class.
                let mut def = self.def;
                while let Some(one) = def {
                    let d = &self.file.defs[one as usize];
                    let first = d.params.first().and_then(|p| p.name);
                    if let (This::Def(class), true) =
                        (d.this, first == Some(object) && !d.is_static)
                    {
                        let is_static = d.is_class_method;
                        self.d(class).members.push(Member {
                            name: Some(name),
                            at,
                            kind: MemberKind::Field(var),
                            is_static,
                        });
                        return;
                    }
                    def = d.parent;
                }
            }
            "pattern_list" | "tuple_pattern" | "list_pattern" | "tuple" | "list"
            | "expression_list" => {
                let parts = children(node);
                let mut seen_rest = false;
                for (index, part) in parts.into_iter().enumerate() {
                    let mut inner = var.clone();
                    if part.kind() == "list_splat_pattern" || part.kind() == "list_splat" {
                        seen_rest = true;
                        inner.path.push(Step::Rest);
                        if let Some(name) = part.named_child(0) {
                            self.py_target(name, inner, end);
                        }
                        continue;
                    }
                    inner.path.push(if seen_rest {
                        Step::At(u32::MAX)
                    } else {
                        Step::At(index as u32)
                    });
                    self.py_target(part, inner, end);
                }
            }
            "parenthesized_expression" | "as_pattern_target" => {
                if let Some(inner) = node.named_child(0) {
                    self.py_target(inner, var, end);
                }
            }
            _ => {
                self.py(node);
            }
        }
    }

    fn py_definition(&mut self, node: Node, decorators: &[Node]) {
        let mut found = Vec::new();
        let (mut fixed, mut class_method, mut accessor) = (false, false, Accessor::None);
        for one in decorators {
            let Some(inner) = one.named_child(0) else {
                continue;
            };
            match self.text(inner) {
                "staticmethod" => fixed = true,
                "classmethod" => class_method = true,
                "property" => accessor = Accessor::Get,
                text if text.ends_with(".setter") || text.ends_with(".deleter") => {
                    accessor = Accessor::Set
                }
                text if text.ends_with("cached_property") || text.ends_with("abstractproperty") => {
                    accessor = Accessor::Get
                }
                _ => {}
            }
            let role = if inner.kind() == "call" {
                Role::Value
            } else {
                Role::Decorator
            };
            found.push(self.py_as(inner, role));
        }
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        let sym = self.sym(name);
        let class = self.file.scopes[self.function_scope() as usize].kind == ScopeKind::Class;
        let holder = if class { self.def } else { None };
        let def = if node.kind() == "class_definition" {
            self.py_class(node, sym, name)
        } else {
            self.py_function(node, sym, name, holder, (fixed, class_method, accessor))
        };
        self.d(def).decorators = found;
        self.py_bind(sym, Bind::Def(def), name.start_byte(), node.end_byte());
        if let Some(holder) = holder {
            self.d(holder).members.push(Member {
                name: Some(sym),
                at: name.start_byte() as u32,
                kind: MemberKind::Def(def),
                is_static: fixed || class_method,
            });
        }
    }

    fn py_enter(
        &mut self,
        def: DefId,
        node: Node,
        kind: ScopeKind,
    ) -> (ScopeId, Option<DefId>, Option<DefId>, This) {
        let before = (self.scope, self.def, self.owner, self.this);
        let scope = self.push_scope(kind, Some(def), node.start_byte());
        self.d(def).scope = scope;
        self.def = Some(def);
        before
    }

    fn py_leave(&mut self, before: (ScopeId, Option<DefId>, Option<DefId>, This)) {
        (self.scope, self.def, self.owner, self.this) = before;
    }

    fn py_type_params(&mut self, def: DefId, node: Node) {
        let Some(list) = node.child_by_field_name("type_parameters") else {
            return;
        };
        for one in children(list) {
            let mut name = one;
            while name.kind() != "identifier" {
                match name.named_child(0) {
                    Some(inner) => name = inner,
                    None => return,
                }
            }
            let sym = self.sym(name);
            let index = self.file.defs[def as usize].type_params.len() as u32;
            self.d(def).type_params.push(TypeParam {
                name: sym,
                bound: None,
                default: None,
            });
            self.bind(
                self.scope,
                sym,
                Bind::TypeParam(def, index),
                name.start_byte(),
                one.end_byte(),
            );
        }
    }

    fn py_class(&mut self, node: Node, sym: Sym, name: Node) -> DefId {
        let def = self.new_def(DefKind::Class, Some(sym), name.start_byte(), node);
        for base in node
            .child_by_field_name("superclasses")
            .map(children)
            .unwrap_or_default()
        {
            if base.kind() == "keyword_argument" {
                if let Some(value) = base.child_by_field_name("value") {
                    self.py(value);
                }
                continue;
            }
            // `Base[T]`: the class is the value, the whole gives its arguments.
            let sites = self.file.sites.len();
            let (value_node, args_from) = if base.kind() == "subscript" {
                let ty = self.annotation(base);
                self.file.sites.truncate(sites);
                for part in children(base).into_iter().skip(1) {
                    self.annotation(part);
                }
                (base.child_by_field_name("value").unwrap_or(base), Some(ty))
            } else {
                (base, None)
            };
            let value = self.py(value_node);
            let end = value_node
                .child_by_field_name("attribute")
                .unwrap_or(value_node);
            let name = self.sym(end);
            self.d(def).bases.push(Base {
                value: Some(value),
                ty: None,
                args_from,
                implements: false,
                at: end.start_byte() as u32,
                name,
            });
        }
        let before = self.py_enter(def, node, ScopeKind::Class);
        self.py_type_params(def, node);
        self.owner = Some(def);
        self.this = This::Def(def);
        if let Some(body) = node.child_by_field_name("body") {
            self.py_block(body);
        }
        self.py_leave(before);
        def
    }

    fn py_function(
        &mut self,
        node: Node,
        sym: Sym,
        name: Node,
        class: Option<DefId>,
        (fixed, class_method, accessor): (bool, bool, Accessor),
    ) -> DefId {
        let kind = if class.is_some() {
            DefKind::Method
        } else {
            DefKind::Function
        };
        let def = self.new_def(kind, Some(sym), name.start_byte(), node);
        let text = self.text(name);
        let d = self.d(def);
        d.this = class.map_or(This::None, This::Def);
        d.is_static = fixed;
        d.is_class_method =
            class_method || matches!(text, "__init_subclass__" | "__class_getitem__" | "__new__");
        d.accessor = accessor;
        d.is_async = false;
        d.has_body = true;
        let is_async = has_token(node, "async");
        self.d(def).is_async = is_async;
        let before = self.py_enter(def, node, ScopeKind::Function);
        self.py_type_params(def, node);
        self.owner = Some(def);
        if let Some(list) = node.child_by_field_name("parameters") {
            self.py_params(def, list);
        }
        // Annotations are read in the scope around the function, defaults too; names bound inside do not shadow them.
        let ret = node
            .child_by_field_name("return_type")
            .map(|t| self.annotation(t));
        self.d(def).ret = ret;
        if let Some(body) = node.child_by_field_name("body") {
            self.py_block(body);
        }
        let d = self.d(def);
        d.is_generator = !d.yields.is_empty() || !d.yields_from.is_empty();
        self.py_leave(before);
        def
    }

    fn py_params(&mut self, def: DefId, list: Node) {
        let mut keyword_only = false;
        for one in children(list) {
            let (mut name, mut ty, mut default) = (one, None, None);
            match one.kind() {
                "keyword_separator" => {
                    keyword_only = true;
                    continue;
                }
                "positional_separator" => continue,
                "typed_parameter" => {
                    ty = one.child_by_field_name("type").map(|t| self.annotation(t));
                    name = one.named_child(0).unwrap_or(one);
                }
                "default_parameter" | "typed_default_parameter" => {
                    ty = one.child_by_field_name("type").map(|t| self.annotation(t));
                    default = one.child_by_field_name("value").map(|v| self.py(v));
                    name = one.child_by_field_name("name").unwrap_or(one);
                }
                _ => {}
            }
            let rest = name.kind() == "list_splat_pattern";
            let kwargs = name.kind() == "dictionary_splat_pattern";
            if rest || kwargs {
                name = name.named_child(0).unwrap_or(name);
            }
            if name.kind() != "identifier" {
                continue;
            }
            let sym = self.sym(name);
            let index = self.file.defs[def as usize].params.len() as u32;
            self.d(def).params.push(Param {
                name: Some(sym),
                ty,
                default,
                rest,
                kwargs,
                optional: default.is_some(),
                keyword_only,
            });
            keyword_only |= rest;
            self.bind(
                self.scope,
                sym,
                Bind::Param(def, index),
                name.start_byte(),
                one.end_byte(),
            );
        }
    }

    // ------------------------------------------------------------ expressions

    fn py(&mut self, node: Node) -> ExprId {
        self.py_as(node, Role::Value)
    }

    fn py_as(&mut self, node: Node, role: Role) -> ExprId {
        if self.depth > MAX_DEPTH {
            return self.expr(Expr::Unknown, node.start_byte(), node.start_byte());
        }
        self.depth += 1;
        let id = self.py_inner(node, role);
        self.depth -= 1;
        id
    }

    fn py_all(&mut self, node: Node) {
        for child in children(node) {
            self.py(child);
        }
    }

    fn py_inner(&mut self, node: Node, role: Role) -> ExprId {
        let start = node.start_byte();
        match node.kind() {
            "identifier" => {
                let sym = self.sym(node);
                let id = self.expr(Expr::Name(sym), start, start);
                self.site(start, sym, role, What::Expr(id));
                id
            }
            "attribute" => {
                let (Some(object), Some(name)) = (
                    node.child_by_field_name("object"),
                    node.child_by_field_name("attribute"),
                ) else {
                    return self.expr(Expr::Unknown, start, start);
                };
                let object = self.py(object);
                let sym = self.sym(name);
                let id = self.expr(Expr::Member(object, sym), name.start_byte(), start);
                self.site(name.start_byte(), sym, role, What::Expr(id));
                id
            }
            "call" => self.py_call(node),
            "subscript"
                if node
                    .child_by_field_name("value")
                    .is_some_and(|v| self.text(v).rsplit('.').next() == Some("Callable")) =>
            {
                let ty = self.annotation(node);
                self.expr(Expr::Written(ty), start, start)
            }
            "subscript" => {
                let object = node.child_by_field_name("value").map(|v| self.py(v));
                let mut cursor = node.walk();
                let subs: Vec<Node> = node
                    .children_by_field_name("subscript", &mut cursor)
                    .collect();
                let subs: Vec<ExprId> = subs.into_iter().map(|s| self.py(s)).collect();
                match object {
                    Some(object) => self.expr(Expr::Index(object, subs), start, start),
                    None => self.expr(Expr::Unknown, start, start),
                }
            }
            "string" | "concatenated_string" => {
                let mut pending = vec![node];
                while let Some(one) = pending.pop() {
                    if one.kind() == "interpolation" {
                        if let Some(inner) = one.child_by_field_name("expression") {
                            self.py(inner);
                        }
                    } else {
                        pending.extend(children(one));
                    }
                }
                let text = self.text(node);
                if text.starts_with(['b', 'B']) {
                    return self.expr(Expr::Prim(Prim::Bytes), start, start);
                }
                match (
                    node.kind(),
                    text.trim_matches(['"', '\'']).len() < 80 && text.starts_with(['"', '\'']),
                ) {
                    ("string", true) => {
                        let sym = self.names.id(text.trim_matches(['"', '\'']));
                        self.expr(Expr::Str(sym), start, start)
                    }
                    _ => self.expr(Expr::Prim(Prim::Str), start, start),
                }
            }
            "integer" => match self.text(node).parse::<u32>() {
                Ok(n) => self.expr(Expr::Int(n), start, start),
                Err(_) => self.expr(Expr::Prim(Prim::Num), start, start),
            },
            "float" => self.expr(Expr::Prim(Prim::Num), start, start),
            "true" | "false" => self.expr(Expr::Prim(Prim::Bool), start, start),
            "none" => self.expr(Expr::Prim(Prim::Null), start, start),
            "lambda" => {
                let def = self.new_def(DefKind::Function, None, start, node);
                self.d(def).this = This::None;
                self.d(def).has_body = true;
                let before = self.py_enter(def, node, ScopeKind::Function);
                if let Some(list) = node.child_by_field_name("parameters") {
                    self.py_params(def, list);
                }
                if let Some(body) = node.child_by_field_name("body") {
                    let value = self.py(body);
                    self.d(def).returns.push(value);
                }
                self.py_leave(before);
                self.expr(Expr::Def(def), start, start)
            }
            "conditional_expression" => {
                let parts = children(node);
                let [yes, test, no] = parts[..] else {
                    self.py_all(node);
                    return self.expr(Expr::Unknown, start, start);
                };
                self.py(test);
                let mut sides = Vec::new();
                for (side, holds) in [(yes, true), (no, false)] {
                    sides.push(self.py_guarded(side, test, holds));
                }
                let id = self.expr(Expr::Any(sides.clone()), start, start);
                for side in sides {
                    self.context(side, Context::Through(id));
                }
                id
            }
            "boolean_operator" => {
                let (Some(left), Some(right)) = (
                    node.child_by_field_name("left"),
                    node.child_by_field_name("right"),
                ) else {
                    return self.expr(Expr::Unknown, start, start);
                };
                let and = has_token(node, "and");
                let left_id = self.py(left);
                let right_id = self.py_guarded(right, left, and);
                let sides = if and {
                    vec![right_id]
                } else {
                    vec![left_id, right_id]
                };
                self.expr(Expr::Any(sides), start, start)
            }
            "not_operator" | "comparison_operator" => {
                self.py_all(node);
                self.expr(Expr::Prim(Prim::Bool), start, start)
            }
            "binary_operator" => {
                let (Some(left), Some(right)) = (
                    node.child_by_field_name("left"),
                    node.child_by_field_name("right"),
                ) else {
                    return self.expr(Expr::Unknown, start, start);
                };
                let operator = node
                    .child_by_field_name("operator")
                    .map_or("", |o| self.text(o));
                let (left, right) = (self.py(left), self.py(right));
                let operator = self.names.id(operator);
                self.expr(Expr::Binary(operator, left, right), start, start)
            }
            "unary_operator" => {
                let inner = node.child_by_field_name("argument").map(|a| self.py(a));
                match inner {
                    Some(inner) => self.expr(Expr::Same(inner), start, start),
                    None => self.expr(Expr::Unknown, start, start),
                }
            }
            "parenthesized_expression" => match node.named_child(0) {
                Some(inner) => {
                    let id = self.py_as(inner, role);
                    self.expr(Expr::Same(id), start, start)
                }
                None => self.expr(Expr::Unknown, start, start),
            },
            "list" | "tuple" | "set" | "expression_list" | "pattern_list" => {
                let mut items = Vec::new();
                for one in children(node) {
                    if one.kind() == "list_splat" {
                        let inner = one.named_child(0).map(|i| self.py(i));
                        if let Some(inner) = inner {
                            items.push(self.expr(
                                Expr::Spread(inner),
                                one.start_byte(),
                                one.start_byte(),
                            ));
                        }
                    } else {
                        items.push(self.py(one));
                    }
                }
                let kind = match node.kind() {
                    "list" => Container::List,
                    "set" => Container::Set,
                    _ => Container::Tuple,
                };
                self.expr(Expr::List(items, kind), start, start)
            }
            "dictionary" => {
                let mut pairs = Vec::new();
                for one in children(node) {
                    if let (Some(key), Some(value)) = (
                        one.child_by_field_name("key"),
                        one.child_by_field_name("value"),
                    ) {
                        pairs.push((self.py(key), self.py(value)));
                    } else {
                        self.py_all(one);
                    }
                }
                self.expr(Expr::Dict(pairs), start, start)
            }
            "list_comprehension"
            | "set_comprehension"
            | "generator_expression"
            | "dictionary_comprehension" => {
                // The names of its `for` live in a scope of their own.
                let before = (self.scope, self.def, self.owner, self.this);
                self.file.scopes.push(Scope {
                    parent: Some(self.scope),
                    kind: ScopeKind::Function,
                    owner: None,
                    names: Default::default(),
                    guards: Vec::new(),
                    start: start as u32,
                });
                self.scope = self.file.scopes.len() as ScopeId - 1;
                let inner_scope = self.scope;
                for one in children(node).into_iter().skip(1) {
                    match one.kind() {
                        "for_in_clause" => {
                            let mut cursor = one.walk();
                            let rights: Vec<Node> =
                                one.children_by_field_name("right", &mut cursor).collect();
                            let ids: Vec<ExprId> = rights
                                .into_iter()
                                .filter(|r| r.is_named())
                                .map(|r| self.py(r))
                                .collect();
                            let from = if has_token(one, "async") {
                                From::AsyncItems
                            } else {
                                From::Items
                            };
                            if let Some(left) = one.child_by_field_name("left") {
                                let var = Var {
                                    ty: None,
                                    value: ids.first().copied(),
                                    from,
                                    path: Vec::new(),
                                    constant: false,
                                };
                                self.py_target(left, var, start);
                            }
                        }
                        "if_clause" => {
                            if let Some(test) = one.named_child(0) {
                                self.py(test);
                                let guards = self.py_guards(test, true, start);
                                self.file.scopes[inner_scope as usize].guards.extend(guards);
                            }
                        }
                        _ => {}
                    }
                }
                let body = node.child_by_field_name("body");
                let made = match body {
                    Some(pair) if pair.kind() == "pair" => {
                        let key = pair.child_by_field_name("key").map(|k| self.py(k));
                        let value = pair.child_by_field_name("value").map(|v| self.py(v));
                        match (key, value) {
                            (Some(k), Some(v)) => Expr::Dict(vec![(k, v)]),
                            _ => Expr::Unknown,
                        }
                    }
                    Some(body) => {
                        let kind = match node.kind() {
                            "list_comprehension" => Container::List,
                            "set_comprehension" => Container::Set,
                            _ => Container::Generator,
                        };
                        Expr::Comp(self.py(body), kind)
                    }
                    None => Expr::Unknown,
                };
                (self.scope, self.def, self.owner, self.this) = before;
                self.expr(made, start, start)
            }
            "await" => match node.named_child(0) {
                Some(inner) => {
                    let id = self.py(inner);
                    self.expr(Expr::Await(id), start, start)
                }
                None => self.expr(Expr::Unknown, start, start),
            },
            "yield" => {
                let all = has_token(node, "from");
                for child in children(node) {
                    let value = self.py(child);
                    if let Some(def) = self.def {
                        if all {
                            self.d(def).yields_from.push(value);
                        } else {
                            self.d(def).yields.push(value);
                        }
                    }
                }
                self.expr(Expr::Unknown, start, start)
            }
            "named_expression" => {
                let (Some(name), Some(value)) = (
                    node.child_by_field_name("name"),
                    node.child_by_field_name("value"),
                ) else {
                    return self.expr(Expr::Unknown, start, start);
                };
                let id = self.py(value);
                let sym = self.sym(name);
                let var = Var {
                    ty: None,
                    value: Some(id),
                    from: From::Value,
                    path: Vec::new(),
                    constant: false,
                };
                self.py_bind(sym, Bind::Var(var), name.start_byte(), node.end_byte());
                self.expr(Expr::Same(id), start, start)
            }
            "assignment" => {
                self.py_assignment(node);
                self.expr(Expr::Unknown, start, start)
            }
            "list_splat" | "dictionary_splat" => {
                let inner = node.named_child(0).map(|i| self.py(i));
                match inner {
                    Some(inner) => self.expr(Expr::Spread(inner), start, start),
                    None => self.expr(Expr::Unknown, start, start),
                }
            }
            "comment" | "ellipsis" => self.expr(Expr::Unknown, start, start),
            _ => {
                self.py_all(node);
                self.expr(Expr::Unknown, start, start)
            }
        }
    }

    fn py_guarded(&mut self, node: Node, test: Node, yes: bool) -> ExprId {
        let guards = self.py_guards(test, yes, node.start_byte());
        let outer = self.scope;
        if !guards.is_empty() {
            let scope = self.push_scope(ScopeKind::Block, self.def, node.start_byte());
            self.file.scopes[scope as usize].guards = guards;
        }
        let id = self.py(node);
        self.scope = outer;
        id
    }

    fn py_call(&mut self, node: Node) -> ExprId {
        let start = node.start_byte();
        let (Some(callee), Some(arguments)) = (
            node.child_by_field_name("function"),
            node.child_by_field_name("arguments"),
        ) else {
            return self.expr(Expr::Unknown, start, start);
        };
        let name = self.text(callee);
        if name == "super" {
            self.py(callee);
            self.py_all(arguments);
            return self.expr(Expr::Super, start, start);
        }
        let function = self.py_as(callee, Role::Call);
        let mut args = Vec::new();
        if arguments.kind() == "generator_expression" {
            let value = self.py(arguments);
            args.push(Arg {
                name: None,
                value,
                spread: false,
            });
        } else {
            for (index, one) in children(arguments).into_iter().enumerate() {
                match one.kind() {
                    "keyword_argument" => {
                        if let (Some(name), Some(value)) = (
                            one.child_by_field_name("name"),
                            one.child_by_field_name("value"),
                        ) {
                            let (name, value) = (self.sym(name), self.py(value));
                            args.push(Arg {
                                name: Some(name),
                                value,
                                spread: false,
                            });
                        }
                    }
                    "list_splat" | "dictionary_splat" => {
                        if let Some(inner) = one.named_child(0) {
                            let value = self.py(inner);
                            args.push(Arg {
                                name: None,
                                value,
                                spread: true,
                            });
                        }
                    }
                    _ => {
                        // `cast(T, v)`: the first argument is a type.
                        if index == 0 && matches!(name, "cast" | "typing.cast" | "t.cast") {
                            let sites = self.file.sites.len();
                            let ty = self.annotation(one);
                            self.file.sites.truncate(sites);
                            let first = self.py(one);
                            let rest: Vec<ExprId> = children(arguments)
                                .into_iter()
                                .skip(1)
                                .map(|a| self.py(a))
                                .collect();
                            let value = rest.first().copied().unwrap_or(first);
                            return self.expr(Expr::Cast(ty, value), start, start);
                        }
                        let value = self.py(one);
                        args.push(Arg {
                            name: None,
                            value,
                            spread: false,
                        });
                    }
                }
            }
        }
        let list: Vec<ExprId> = args.iter().map(|a| a.value).collect();
        let id = self.expr(Expr::Call(function, args, Vec::new(), false), start, start);
        for (i, value) in list.into_iter().enumerate() {
            self.context(value, Context::Arg(id, i as u32));
        }
        id
    }

    fn py_guards(&mut self, node: Node, yes: bool, from: usize) -> Vec<Guard> {
        let sites = self.file.sites.len();
        let out = self.py_guard(node, yes, from as u32, 0);
        self.file.sites.truncate(sites);
        out
    }

    fn py_guard(&mut self, node: Node, yes: bool, from: u32, depth: u32) -> Vec<Guard> {
        if depth > 8 {
            return Vec::new();
        }
        match node.kind() {
            "parenthesized_expression" => match node.named_child(0) {
                Some(inner) => self.py_guard(inner, yes, from, depth + 1),
                None => Vec::new(),
            },
            "not_operator" => match node.child_by_field_name("argument") {
                Some(inner) => self.py_guard(inner, !yes, from, depth + 1),
                None => Vec::new(),
            },
            "boolean_operator" => {
                let and = has_token(node, "and");
                match (
                    node.child_by_field_name("left"),
                    node.child_by_field_name("right"),
                ) {
                    (Some(left), Some(right)) if and == yes => [
                        self.py_guard(left, yes, from, depth + 1),
                        self.py_guard(right, yes, from, depth + 1),
                    ]
                    .concat(),
                    _ => Vec::new(),
                }
            }
            "call" => {
                let (Some(callee), Some(arguments)) = (
                    node.child_by_field_name("function"),
                    node.child_by_field_name("arguments"),
                ) else {
                    return Vec::new();
                };
                let args = children(arguments);
                if self.text(callee) != "isinstance" || args.len() != 2 {
                    return Vec::new();
                }
                let (value, class) = (self.py(args[0]), self.py(args[1]));
                match self.file.exprs[value as usize].path {
                    Some(path) => vec![Guard {
                        path,
                        test: Test::Is(class),
                        yes,
                        from,
                    }],
                    None => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    // ------------------------------------------------------------ annotations

    /// An annotation is an expression that names types.
    fn annotation(&mut self, node: Node) -> TypeId {
        if self.depth > MAX_DEPTH {
            return self.ty(TypeNode::Unknown, node.start_byte());
        }
        self.depth += 1;
        let id = self.annotation_inner(node);
        self.depth -= 1;
        id
    }

    fn annotation_name(&mut self, node: Node, args: Vec<TypeId>) -> TypeId {
        let at = node.start_byte();
        match node.kind() {
            "attribute" | "member_type" => {
                let (object, name) = match (
                    node.child_by_field_name("object"),
                    node.child_by_field_name("attribute"),
                ) {
                    (Some(o), Some(n)) => (o, n),
                    _ => match children(node)[..] {
                        [o, n] => (o, n),
                        _ => return self.ty(TypeNode::Unknown, at),
                    },
                };
                let qualifier = self.annotation_name(object, Vec::new());
                let sym = self.sym(name);
                let id = self.ty(TypeNode::Ref(sym, Some(qualifier), args), name.start_byte());
                self.site(name.start_byte(), sym, Role::Type, What::Type(id));
                id
            }
            "type" => match node.named_child(0) {
                Some(inner) => self.annotation_name(inner, args),
                None => self.ty(TypeNode::Unknown, at),
            },
            _ => {
                let sym = self.sym(node);
                let id = self.ty(TypeNode::Ref(sym, None, args), at);
                self.site(at, sym, Role::Type, What::Type(id));
                id
            }
        }
    }

    fn annotation_inner(&mut self, node: Node) -> TypeId {
        let at = node.start_byte();
        match node.kind() {
            "type" | "parenthesized_expression" => match node.named_child(0) {
                Some(inner) => self.annotation(inner),
                None => self.ty(TypeNode::Unknown, at),
            },
            "identifier" | "attribute" | "member_type" => self.annotation_name(node, Vec::new()),
            "none" => self.ty(TypeNode::Prim(Prim::Null), at),
            "binary_operator" | "union_type" => {
                let parts: Vec<TypeId> = children(node)
                    .into_iter()
                    .map(|c| self.annotation(c))
                    .collect();
                self.ty(TypeNode::Union(parts), at)
            }
            "subscript" | "generic_type" => {
                let parts = children(node);
                let Some(name) = parts.first().copied() else {
                    return self.ty(TypeNode::Unknown, at);
                };
                let mut inner: Vec<Node> = parts[1..].to_vec();
                if let [only] = inner[..] {
                    if matches!(only.kind(), "type_parameter" | "tuple" | "expression_list") {
                        inner = children(only);
                    }
                }
                let last = self
                    .text(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                match last.as_str() {
                    "Literal" => {
                        self.annotation_name(name, Vec::new());
                        let parts: Vec<TypeId> = inner
                            .into_iter()
                            .map(|n| {
                                let text = self.text(n);
                                let kind = if text.starts_with(['"', '\'']) {
                                    TypeNode::Str(self.names.id(text.trim_matches(['"', '\''])))
                                } else {
                                    TypeNode::Prim(Prim::Bool)
                                };
                                self.ty(kind, n.start_byte())
                            })
                            .collect();
                        self.ty(TypeNode::Union(parts), at)
                    }
                    "Annotated" => {
                        self.annotation_name(name, Vec::new());
                        let mut found = None;
                        for (i, one) in inner.into_iter().enumerate() {
                            if i == 0 {
                                found = Some(self.annotation(one));
                            } else {
                                self.py(if one.kind() == "type" {
                                    one.named_child(0).unwrap_or(one)
                                } else {
                                    one
                                });
                            }
                        }
                        found.unwrap_or_else(|| self.ty(TypeNode::Unknown, at))
                    }
                    "Callable" => {
                        self.annotation_name(name, Vec::new());
                        let def = self.new_def(DefKind::Signature, None, at, node);
                        self.d(def).this = This::None;
                        if let Some(list) = inner.first() {
                            let list = if list.kind() == "type" {
                                list.named_child(0).unwrap_or(*list)
                            } else {
                                *list
                            };
                            if list.kind() == "list" {
                                for one in children(list) {
                                    let ty = Some(self.annotation(one));
                                    self.d(def).params.push(Param {
                                        name: None,
                                        ty,
                                        default: None,
                                        rest: false,
                                        kwargs: false,
                                        optional: false,
                                        keyword_only: false,
                                    });
                                }
                            }
                        }
                        let ret = inner.get(1).map(|r| self.annotation(*r));
                        self.d(def).ret = ret;
                        self.ty(TypeNode::Def(def), at)
                    }
                    _ => {
                        let args = inner.into_iter().map(|a| self.annotation(a)).collect();
                        self.annotation_name(name, args)
                    }
                }
            }
            "string" => {
                // `"Node"`: the text is an annotation too; its names stand at the string's own positions.
                let text = self.text(node);
                let quote = if text.starts_with("\"\"\"") { 3 } else { 1 };
                let Some(inner) = text.get(quote..text.len().saturating_sub(quote)) else {
                    return self.ty(TypeNode::Unknown, at);
                };
                self.quoted(inner.trim(), at + quote)
            }
            "list" => {
                let parts: Vec<TypeId> = children(node)
                    .into_iter()
                    .map(|c| self.annotation(c))
                    .collect();
                self.ty(TypeNode::Tuple(parts), at)
            }
            "list_splat" | "splat_type" => {
                let inner = node.named_child(0).map(|n| self.annotation(n));
                match inner {
                    Some(inner) => self.ty(TypeNode::Rest(inner), at),
                    None => self.ty(TypeNode::Unknown, at),
                }
            }
            "ellipsis" => self.ty(TypeNode::Any, at),
            "call" => {
                self.py(node);
                self.ty(TypeNode::Unknown, at)
            }
            _ => self.ty(TypeNode::Unknown, at),
        }
    }

    fn quoted(&mut self, text: &str, at: usize) -> TypeId {
        let mut parser = tree_sitter::Parser::new();
        if parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .is_err()
            || self.source.get(at..at + text.len()) != Some(text)
        {
            return self.ty(TypeNode::Unknown, at);
        }
        // Only this range of the file is parsed, so that positions are those of the file.
        let point = |at: usize| {
            let (line, col) = self.file.line_col(at as u32);
            tree_sitter::Point::new(line as usize - 1, col as usize)
        };
        let range = tree_sitter::Range {
            start_byte: at,
            end_byte: at + text.len(),
            start_point: point(at),
            end_point: point(at + text.len()),
        };
        if parser.set_included_ranges(&[range]).is_err() {
            return self.ty(TypeNode::Unknown, at);
        }
        let Some(tree) = parser.parse(self.source, None) else {
            return self.ty(TypeNode::Unknown, at);
        };
        let inner = tree
            .root_node()
            .named_child(0)
            .and_then(|s| s.named_child(0));
        match inner {
            Some(inner) if !tree.root_node().has_error() => self.annotation(inner),
            _ => self.ty(TypeNode::Unknown, at),
        }
    }
}
