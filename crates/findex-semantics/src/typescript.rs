//! TypeScript, TSX and JavaScript to `ir`.

use crate::ir::*;
use crate::lower::{children, has_token, Lower, MAX_DEPTH};
use std::collections::HashMap;
use tree_sitter::Node;

pub fn lower(names: &Names, path: &str, source: &str, library: bool) -> Option<File> {
    let mut parser = tree_sitter::Parser::new();
    let plain = path.ends_with(".ts") || path.ends_with(".mts") || path.ends_with(".cts");
    let language = if plain {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT
    } else {
        tree_sitter_typescript::LANGUAGE_TSX
    };
    parser.set_language(&language.into()).ok()?;
    let mut tree = parser.parse(source, None)?;
    let mut text = std::borrow::Cow::Borrowed(source);
    if tree.root_node().has_error() {
        let separated = separate_signatures(source);
        let again = parser.parse(&separated, None)?;
        if errors(again.root_node()) < errors(tree.root_node()) {
            (tree, text) = (again, separated.into());
        }
    }
    let mut lower = Lower::new(names, path, &text, Lang::Ts, library);
    lower.file.lines = line_starts(source);
    lower.file.has_errors = tree.root_node().has_error();
    lower.statements(&children(tree.root_node()));
    lower.join_overloads();
    Some(lower.file)
}

/// Bytes that the grammar could not place.
fn errors(node: Node) -> usize {
    if node.is_error() || node.is_missing() {
        return node.end_byte() - node.start_byte() + 1;
    }
    if !node.has_error() {
        return 0;
    }
    let mut cursor = node.walk();
    node.children(&mut cursor).map(errors).sum()
}

/// The grammar reads `(a: T): T` and a next line `<U>(b: U): U` as one type `T<U>`. A `;` in place of the line break
/// between two signatures keeps them apart and every position as it was.
fn separate_signatures(source: &str) -> String {
    let mut out = source.as_bytes().to_vec();
    let mut end_of_code: Option<usize> = None;
    let mut start = 0;
    while start < source.len() {
        let end = source[start..]
            .find('\n')
            .map_or(source.len(), |i| start + i);
        let line = source[start..end].trim();
        let comment = line.is_empty()
            || line.starts_with("//")
            || line.starts_with("/*")
            || line.starts_with('*');
        if line.starts_with('<') {
            if let Some(at) = end_of_code {
                let before = source[..at].trim_end().bytes().next_back().unwrap_or(b';');
                if before.is_ascii_alphanumeric()
                    || matches!(before, b'>' | b']' | b'}' | b'"' | b'\'' | b'_' | b'$')
                {
                    out[at] = b';';
                }
            }
        }
        if !comment {
            end_of_code = Some(end).filter(|e| *e < source.len());
        }
        start = end + 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| source.to_owned())
}

fn name_of(kind: &str) -> bool {
    matches!(
        kind,
        "identifier"
            | "type_identifier"
            | "property_identifier"
            | "private_property_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
    )
}

impl<'a> Lower<'a> {
    fn block(&mut self, node: Node) {
        self.push_scope(ScopeKind::Block, self.def, node.start_byte());
        let outer = self.file.scopes[self.scope as usize].parent.unwrap_or(0);
        self.statements(&children(node));
        self.scope = outer;
    }

    fn statements(&mut self, items: &[Node]) {
        let from = self.scope;
        for item in items {
            self.statement(*item);
            // `if (!(x instanceof A)) return;` narrows the rest of the block.
            if item.kind() == "if_statement" && item.child_by_field_name("alternative").is_none() {
                if let (Some(test), Some(body)) = (
                    item.child_by_field_name("condition"),
                    item.child_by_field_name("consequence"),
                ) {
                    if leaves(body) {
                        let guards = self.guards_of(test, false, item.end_byte());
                        self.file.scopes[from as usize].guards.extend(guards);
                    }
                }
            }
        }
    }

    fn statement(&mut self, node: Node) {
        if self.depth > MAX_DEPTH {
            return;
        }
        self.depth += 1;
        self.statement_inner(node);
        self.depth -= 1;
    }

    fn statement_inner(&mut self, node: Node) {
        match node.kind() {
            "import_statement" => self.import(node),
            "export_statement" => self.export(node),
            "lexical_declaration" | "variable_declaration" => self.variables(node),
            "function_declaration" | "generator_function_declaration" | "function_signature" => {
                let name = node.child_by_field_name("name");
                let def = self.function(node, DefKind::Function, name);
                if let Some(name) = name {
                    self.bind(
                        self.scope,
                        self.sym(name),
                        Bind::Def(def),
                        name.start_byte(),
                        node.end_byte(),
                    );
                }
            }
            "class_declaration" | "abstract_class_declaration" => {
                let def = self.class(node);
                if let Some(name) = node.child_by_field_name("name") {
                    self.bind(
                        self.scope,
                        self.sym(name),
                        Bind::Def(def),
                        name.start_byte(),
                        node.end_byte(),
                    );
                }
            }
            "interface_declaration" => self.interface(node),
            "type_alias_declaration" => {
                let Some(name) = node.child_by_field_name("name") else {
                    return;
                };
                let sym = self.sym(name);
                let def = self.new_def(DefKind::Alias, Some(sym), name.start_byte(), node);
                self.bind(
                    self.scope,
                    sym,
                    Bind::Def(def),
                    name.start_byte(),
                    node.end_byte(),
                );
                let (scope, outer) = (self.scope, self.def);
                self.enter(def, node, ScopeKind::Block);
                self.type_params(def, node);
                let value = node.child_by_field_name("value").map(|v| self.type_expr(v));
                self.d(def).alias = value;
                self.leave(scope, outer);
            }
            "enum_declaration" => self.enumeration(node),
            "internal_module" | "module" => self.namespace(node),
            "ambient_declaration" => {
                for child in children(node) {
                    if child.kind() == "statement_block" {
                        for item in children(child) {
                            self.statement(item);
                        }
                    } else {
                        self.statement(child);
                    }
                }
            }
            "expression_statement" => {
                for child in children(node) {
                    if child.kind() == "internal_module" {
                        self.namespace(child);
                    } else {
                        self.value(child);
                    }
                }
            }
            "statement_block" => self.block(node),
            "if_statement" => {
                let test = node.child_by_field_name("condition");
                if let Some(test) = test {
                    self.value(test);
                }
                for (field, yes) in [("consequence", true), ("alternative", false)] {
                    if let Some(body) = node.child_by_field_name(field) {
                        let outer = self.scope;
                        let scope = self.push_scope(ScopeKind::Block, self.def, body.start_byte());
                        if let Some(test) = test {
                            let guards = self.guards_of(test, yes, body.start_byte());
                            self.file.scopes[scope as usize].guards = guards;
                        }
                        if body.kind() == "statement_block" {
                            self.statements(&children(body));
                        } else {
                            self.statement(body);
                        }
                        self.scope = outer;
                    }
                }
            }
            "else_clause" => {
                for child in children(node) {
                    self.statement(child);
                }
            }
            "for_statement" => {
                let outer = self.scope;
                self.push_scope(ScopeKind::Block, self.def, node.start_byte());
                for field in ["initializer", "condition", "increment", "body"] {
                    if let Some(part) = node.child_by_field_name(field) {
                        if part.kind().ends_with("statement")
                            || part.kind().ends_with("declaration")
                            || field == "body"
                        {
                            self.statement(part);
                        } else {
                            self.value(part);
                        }
                    }
                }
                self.scope = outer;
            }
            "for_in_statement" => {
                let outer = self.scope;
                let value = node.child_by_field_name("right").map(|v| self.value(v));
                self.push_scope(ScopeKind::Block, self.def, node.start_byte());
                let of = node
                    .child_by_field_name("operator")
                    .is_some_and(|o| self.text(o) == "of");
                if let Some(left) = node.child_by_field_name("left") {
                    if node.child_by_field_name("kind").is_some() {
                        let from = match (of, has_token(node, "await")) {
                            (true, true) => From::AsyncItems,
                            (true, false) => From::Items,
                            _ => From::Keys,
                        };
                        let var = Var {
                            ty: None,
                            value,
                            from,
                            path: Vec::new(),
                            constant: true,
                        };
                        self.pattern(left, var, self.scope, node.end_byte());
                    } else {
                        self.value(left);
                    }
                }
                if let Some(body) = node.child_by_field_name("body") {
                    self.statement(body);
                }
                self.scope = outer;
            }
            "switch_statement" => {
                let on = node.child_by_field_name("value").map(|v| self.value(v));
                let outer = self.scope;
                self.push_scope(ScopeKind::Block, self.def, node.start_byte());
                let mut pending: Vec<ExprId> = Vec::new();
                for case in node
                    .child_by_field_name("body")
                    .map(children)
                    .unwrap_or_default()
                {
                    let test = case.child_by_field_name("value");
                    let test_value = test.map(|v| self.value(v));
                    pending.extend(test_value);
                    let body: Vec<Node> = children(case)
                        .into_iter()
                        .filter(|c| Some(*c) != test)
                        .collect();
                    let inner = self.scope;
                    let scope = self.push_scope(ScopeKind::Block, self.def, case.start_byte());
                    if let ([only], Some(on)) = (&pending[..], on) {
                        if let Some(guard) = self.equals(on, *only, true, case.start_byte()) {
                            self.file.scopes[scope as usize].guards.push(guard);
                        }
                    }
                    if !body.is_empty() {
                        pending.clear();
                        // Names of a case belong to the whole switch.
                        for item in &body {
                            self.statement(*item);
                        }
                    }
                    self.scope = inner;
                    let moved = std::mem::take(&mut self.file.scopes[scope as usize].names);
                    for (name, bindings) in moved {
                        self.file.scopes[inner as usize]
                            .names
                            .entry(name)
                            .or_default()
                            .extend(bindings.clone());
                        self.file.scopes[scope as usize]
                            .names
                            .insert(name, bindings);
                    }
                }
                self.scope = outer;
            }
            "catch_clause" => {
                let outer = self.scope;
                self.push_scope(ScopeKind::Block, self.def, node.start_byte());
                if let Some(name) = node.child_by_field_name("parameter") {
                    let ty = node.child_by_field_name("type").map(|t| self.type_expr(t));
                    let var = Var {
                        ty,
                        value: None,
                        from: From::Value,
                        path: Vec::new(),
                        constant: false,
                    };
                    self.pattern(name, var, self.scope, node.end_byte());
                }
                if let Some(body) = node.child_by_field_name("body") {
                    self.block(body);
                }
                self.scope = outer;
            }
            "return_statement" => {
                for child in children(node) {
                    let value = self.value(child);
                    if let Some(def) = self.def {
                        self.d(def).returns.push(value);
                        self.context(value, Context::Return(def));
                    }
                }
            }
            "labeled_statement" => {
                if let Some(body) = node.child_by_field_name("body") {
                    self.statement(body);
                }
            }
            "break_statement" | "continue_statement" | "empty_statement" | "debugger_statement"
            | "comment" | "hash_bang_line" => {}
            "try_statement" | "finally_clause" | "while_statement" | "do_statement"
            | "throw_statement" | "with_statement" => {
                for child in children(node) {
                    if child.kind().ends_with("statement")
                        || child.kind().ends_with("clause")
                        || child.kind() == "statement_block"
                    {
                        self.statement(child);
                    } else {
                        self.value(child);
                    }
                }
            }
            _ => {
                self.value(node);
            }
        }
    }

    fn enter(&mut self, def: DefId, node: Node, kind: ScopeKind) {
        let scope = self.push_scope(kind, Some(def), node.start_byte());
        self.d(def).scope = scope;
        self.def = Some(def);
    }

    fn leave(&mut self, scope: ScopeId, def: Option<DefId>) {
        self.scope = scope;
        self.def = def;
    }

    fn import(&mut self, node: Node) {
        let Some(module) = node.child_by_field_name("source").map(|s| self.string(s)) else {
            // `import x = require("m")`, `import x = A.B`
            for clause in children(node) {
                if clause.kind() == "import_require_clause" {
                    let parts = children(clause);
                    if let (Some(name), Some(source)) =
                        (parts.first(), clause.child_by_field_name("source"))
                    {
                        let module = self.string(source);
                        self.bind(
                            self.scope,
                            self.sym(*name),
                            Bind::Import(module, None, true),
                            name.start_byte(),
                            node.end_byte(),
                        );
                    }
                }
            }
            return;
        };
        for clause in children(node)
            .into_iter()
            .filter(|c| c.kind() == "import_clause")
        {
            for part in children(clause) {
                match part.kind() {
                    "identifier" => {
                        let (local, name) = (self.sym(part), self.names.id("default"));
                        self.file.imports.push(ImportSite {
                            at: part.start_byte() as u32,
                            name,
                            local,
                            module,
                        });
                        self.bind(
                            self.scope,
                            local,
                            Bind::Import(module, Some(name), false),
                            part.start_byte(),
                            node.end_byte(),
                        );
                    }
                    "namespace_import" => {
                        if let Some(name) = part.named_child(0) {
                            self.bind(
                                self.scope,
                                self.sym(name),
                                Bind::Import(module, None, false),
                                name.start_byte(),
                                node.end_byte(),
                            );
                        }
                    }
                    "named_imports" => {
                        for one in children(part) {
                            let Some(name) = one.child_by_field_name("name") else {
                                continue;
                            };
                            let local = one.child_by_field_name("alias").unwrap_or(name);
                            let (from, to) = (
                                self.names.id(self.text(name).trim_matches(['"', '\''])),
                                self.sym(local),
                            );
                            self.file.imports.push(ImportSite {
                                at: name.start_byte() as u32,
                                name: from,
                                local: to,
                                module,
                            });
                            self.bind(
                                self.scope,
                                to,
                                Bind::Import(module, Some(from), false),
                                local.start_byte(),
                                node.end_byte(),
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn export(&mut self, node: Node) {
        let source = node.child_by_field_name("source").map(|s| self.string(s));
        let default = self.names.id("default");
        let decorators: Vec<Node> = children(node)
            .into_iter()
            .filter(|c| c.kind() == "decorator")
            .collect();
        if let Some(declaration) = node.child_by_field_name("declaration") {
            let before: HashMap<Sym, usize> = self.file.scopes[self.scope as usize]
                .names
                .iter()
                .map(|(k, v)| (*k, v.len()))
                .collect();
            let first = self.file.defs.len();
            self.statement(declaration);
            if !decorators.is_empty() && self.file.defs.len() > first {
                let found: Vec<ExprId> = decorators
                    .iter()
                    .filter_map(|d| self.decorator(*d))
                    .collect();
                self.file.defs[first].decorators.extend(found);
            }
            let added: Vec<Sym> = self.file.scopes[self.scope as usize]
                .names
                .iter()
                .filter(|(k, v)| before.get(k).copied().unwrap_or(0) < v.len())
                .map(|(k, _)| *k)
                .collect();
            let is_default = has_token(node, "default");
            for name in added {
                let as_name = if is_default { default } else { name };
                self.file
                    .exports
                    .entry(as_name)
                    .or_default()
                    .push(Export::Local(name));
            }
            if is_default
                && self.file.exports.get(&default).is_none()
                && self.file.defs.len() > first
            {
                let at = self.file.defs[first].name_at as usize;
                let value = self.expr(Expr::Def(first as DefId), at, at);
                self.file
                    .exports
                    .entry(default)
                    .or_default()
                    .push(Export::Value(value));
            }
            return;
        }
        if let Some(value) = node.child_by_field_name("value") {
            let id = self.value(value);
            self.file
                .exports
                .entry(default)
                .or_default()
                .push(Export::Value(id));
            return;
        }
        for part in children(node) {
            match part.kind() {
                "export_clause" => {
                    for one in children(part) {
                        let Some(name) = one.child_by_field_name("name") else {
                            continue;
                        };
                        let to = one.child_by_field_name("alias").unwrap_or(name);
                        let from = self.names.id(self.text(name).trim_matches(['"', '\'']));
                        let to = self.names.id(self.text(to).trim_matches(['"', '\'']));
                        match source {
                            Some(module) => {
                                self.file.imports.push(ImportSite {
                                    at: name.start_byte() as u32,
                                    name: from,
                                    local: to,
                                    module,
                                });
                                self.file
                                    .exports
                                    .entry(to)
                                    .or_default()
                                    .push(Export::From(module, from));
                            }
                            None => {
                                let expr = self.expr(
                                    Expr::Name(from),
                                    name.start_byte(),
                                    name.start_byte(),
                                );
                                self.site(name.start_byte(), from, Role::Export, What::Expr(expr));
                                self.file
                                    .exports
                                    .entry(to)
                                    .or_default()
                                    .push(Export::Local(from));
                            }
                        }
                    }
                }
                "namespace_export" => {
                    if let (Some(name), Some(module)) = (part.named_child(0), source) {
                        let name = self.names.id(self.text(name).trim_matches(['"', '\'']));
                        self.file
                            .exports
                            .entry(name)
                            .or_default()
                            .push(Export::Namespace(module));
                    }
                }
                _ => {}
            }
        }
        if has_token(node, "*")
            && !children(node)
                .iter()
                .any(|c| c.kind() == "namespace_export")
        {
            self.file.stars.extend(source);
        }
        // `export = x`
        if has_token(node, "=") {
            if let Some(value) = children(node).last() {
                let id = self.value(*value);
                self.file.export_equals = Some(id);
            }
        }
    }

    fn string(&mut self, node: Node) -> Sym {
        let raw = self.text(node);
        self.names.id(raw.trim_matches(['"', '\'', '`']))
    }

    fn variables(&mut self, node: Node) {
        let constant = has_token(node, "const");
        let scope = if node.kind() == "variable_declaration" {
            self.function_scope()
        } else {
            self.scope
        };
        for one in children(node)
            .into_iter()
            .filter(|c| c.kind() == "variable_declarator")
        {
            let Some(name) = one.child_by_field_name("name") else {
                continue;
            };
            let ty = one.child_by_field_name("type").map(|t| self.type_expr(t));
            let first = self.file.defs.len();
            let value = one
                .child_by_field_name("value")
                .map(|v| self.named_value(v, name));
            if let (Some(value), Some(ty)) = (value, ty) {
                self.context(value, Context::Typed(ty));
            }
            let _ = first;
            let var = Var {
                ty,
                value,
                from: From::Value,
                path: Vec::new(),
                constant,
            };
            self.pattern(name, var, scope, one.end_byte());
        }
    }

    /// A function or class without a name of its own takes the one it is assigned to.
    fn named_value(&mut self, value: Node, name: Node) -> ExprId {
        let mut inner = value;
        while matches!(
            inner.kind(),
            "parenthesized_expression" | "as_expression" | "satisfies_expression"
        ) {
            match inner.named_child(0) {
                Some(next) => inner = next,
                None => break,
            }
        }
        let nameless = matches!(
            inner.kind(),
            "arrow_function" | "function_expression" | "generator_function" | "class"
        );
        if nameless
            && (name_of(name.kind())
                || name.kind() == "member_expression"
                || name.kind() == "string")
        {
            let name = name.child_by_field_name("property").unwrap_or(name);
            let id = match inner.kind() {
                "class" => self.class_named(inner, Some(name)),
                _ => self.function(inner, DefKind::Function, Some(name)),
            };
            let made = self.expr(Expr::Def(id), name.start_byte(), inner.start_byte());
            // `(…) as T`: used as T, but still this function.
            let cast = Some(value)
                .filter(|v| v.kind() == "as_expression")
                .and_then(|v| v.named_child(1));
            return match cast {
                Some(ty) if ty != inner => {
                    let ty = self.type_expr(ty);
                    self.context(made, Context::Typed(ty));
                    self.expr(Expr::Cast(ty, made), name.start_byte(), inner.start_byte())
                }
                _ => made,
            };
        }
        self.value(value)
    }

    fn pattern(&mut self, node: Node, var: Var, scope: ScopeId, end: usize) {
        match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => {
                self.bind(
                    scope,
                    self.sym(node),
                    Bind::Var(var),
                    node.start_byte(),
                    end,
                );
            }
            "object_pattern" => {
                for part in children(node) {
                    let mut inner = var.clone();
                    // `const { a }: { a: T } = v`: each name has a part of the declared type.
                    match part.kind() {
                        "shorthand_property_identifier_pattern" => {
                            inner.path.push(Step::Key(self.sym(part)));
                            self.pattern(part, inner, scope, end);
                        }
                        "pair_pattern" => {
                            if let (Some(key), Some(value)) = (
                                part.child_by_field_name("key"),
                                part.child_by_field_name("value"),
                            ) {
                                let name = self.string(key);
                                inner.path.push(Step::Key(name));
                                self.pattern(value, inner, scope, end);
                            }
                        }
                        "object_assignment_pattern" => {
                            if let (Some(left), Some(right)) = (
                                part.child_by_field_name("left"),
                                part.child_by_field_name("right"),
                            ) {
                                let default = self.value(right);
                                if left.kind() == "shorthand_property_identifier_pattern" {
                                    inner.path.push(Step::Key(self.sym(left)));
                                }
                                inner.path.push(Step::Default(default));
                                self.pattern(left, inner, scope, end);
                            }
                        }
                        "rest_pattern" => {
                            if let Some(name) = part.named_child(0) {
                                inner.path.push(Step::Remainder);
                                self.pattern(name, inner, scope, end);
                            }
                        }
                        _ => {}
                    }
                }
            }
            "array_pattern" => {
                let mut index = 0;
                let mut cursor = node.walk();
                let parts: Vec<Node> = node.children(&mut cursor).collect();
                for part in parts {
                    match part.kind() {
                        "," => index += 1,
                        "[" | "]" | "comment" => {}
                        "rest_pattern" => {
                            if let Some(name) = part.named_child(0) {
                                let mut inner = var.clone();
                                inner.path.push(Step::Rest);
                                self.pattern(name, inner, scope, end);
                            }
                        }
                        _ => {
                            let mut inner = var.clone();
                            inner.path.push(Step::At(index));
                            self.pattern(part, inner, scope, end);
                        }
                    }
                }
            }
            "assignment_pattern" => {
                if let (Some(left), Some(right)) = (
                    node.child_by_field_name("left"),
                    node.child_by_field_name("right"),
                ) {
                    let default = self.value(right);
                    let mut inner = var;
                    inner.path.push(Step::Default(default));
                    self.pattern(left, inner, scope, end);
                }
            }
            "rest_pattern" => {
                if let Some(name) = node.named_child(0) {
                    self.pattern(name, var, scope, end);
                }
            }
            _ => {}
        }
    }

    fn type_params(&mut self, def: DefId, node: Node) {
        let Some(list) = node.child_by_field_name("type_parameters") else {
            return;
        };
        for one in children(list) {
            let Some(name) = one.child_by_field_name("name") else {
                continue;
            };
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
        for (index, one) in children(list).into_iter().enumerate() {
            let bound = one
                .child_by_field_name("constraint")
                .and_then(|c| c.named_child(0))
                .map(|t| self.type_expr(t));
            let default = one
                .child_by_field_name("value")
                .and_then(|c| c.named_child(0))
                .map(|t| self.type_expr(t));
            if let Some(param) = self.d(def).type_params.get_mut(index) {
                param.bound = bound;
                param.default = default;
            }
        }
    }

    fn params(&mut self, def: DefId, node: Node) {
        let list = node.child_by_field_name("parameters");
        if let Some(single) = node.child_by_field_name("parameter") {
            let sym = self.sym(single);
            self.d(def).params.push(plain_param(Some(sym)));
            self.bind(
                self.scope,
                sym,
                Bind::Param(def, 0),
                single.start_byte(),
                single.end_byte(),
            );
        }
        let class = match self.file.defs[def as usize].this {
            This::Def(class) => Some(class),
            _ => None,
        };
        for one in list.map(children).unwrap_or_default() {
            let Some(pattern) = one
                .child_by_field_name("pattern")
                .or_else(|| one.named_child(0))
            else {
                continue;
            };
            let ty = one.child_by_field_name("type").map(|t| self.type_expr(t));
            if pattern.kind() == "this" || self.text(pattern) == "this" {
                let this = self.names.id("this");
                let var = Var {
                    ty,
                    value: None,
                    from: From::Value,
                    path: Vec::new(),
                    constant: true,
                };
                self.bind(
                    self.scope,
                    this,
                    Bind::Var(var),
                    pattern.start_byte(),
                    one.end_byte(),
                );
                continue;
            }
            let default = one.child_by_field_name("value").map(|v| self.value(v));
            if let (Some(value), Some(ty)) = (default, ty) {
                self.context(value, Context::Typed(ty));
            }
            for part in children(one)
                .into_iter()
                .filter(|c| c.kind() == "decorator")
            {
                self.decorator(part);
            }
            let index = self.file.defs[def as usize].params.len() as u32;
            let rest = pattern.kind() == "rest_pattern";
            let target = if rest {
                pattern.named_child(0).unwrap_or(pattern)
            } else {
                pattern
            };
            let named = target.kind() == "identifier";
            let name = named.then(|| self.sym(target));
            self.d(def).params.push(Param {
                name,
                ty,
                default,
                rest,
                kwargs: false,
                optional: one.kind() == "optional_parameter" || default.is_some(),
                keyword_only: false,
            });
            if let Some(name) = name {
                self.bind(
                    self.scope,
                    name,
                    Bind::Param(def, index),
                    target.start_byte(),
                    one.end_byte(),
                );
                // `constructor(private a: A)` declares a field.
                if children(one).iter().any(|c| {
                    c.kind() == "accessibility_modifier" || c.kind() == "override_modifier"
                }) || has_token(one, "readonly")
                {
                    if let Some(class) = class {
                        let var = Var {
                            ty,
                            value: default,
                            from: From::Value,
                            path: Vec::new(),
                            constant: false,
                        };
                        self.d(class).members.push(Member {
                            name: Some(name),
                            at: target.start_byte() as u32,
                            kind: MemberKind::Field(var),
                            is_static: false,
                        });
                    }
                }
            } else {
                // A destructured parameter reads the parameter through a name no source can write.
                let hidden = self.names.id(&format!("{{{index}}}"));
                self.bind(
                    self.scope,
                    hidden,
                    Bind::Param(def, index),
                    target.start_byte(),
                    target.start_byte(),
                );
                let at = target.start_byte();
                let value = self.expr(Expr::Name(hidden), at, at);
                let var = Var {
                    ty: None,
                    value: Some(value),
                    from: From::Value,
                    path: Vec::new(),
                    constant: true,
                };
                self.pattern(target, var, self.scope, one.end_byte());
            }
        }
    }

    fn function(&mut self, node: Node, kind: DefKind, name: Option<Node>) -> DefId {
        let own = node.child_by_field_name("name");
        // `const f = function g() {}` is called `f` outside.
        let name = name.or(own);
        let sym = name.map(|n| self.names.id(self.text(n).trim_matches(['"', '\''])));
        let def = self.new_def(
            kind,
            sym,
            name.map_or(node.start_byte(), |n| n.start_byte()),
            node,
        );
        let (scope, outer, owner, this) = (self.scope, self.def, self.owner, self.this);
        let arrow = node.kind() == "arrow_function";
        if kind == DefKind::Function && !arrow {
            self.this = This::None;
            self.d(def).this = This::None;
        }
        self.enter(def, node, ScopeKind::Function);
        if name.is_some() && kind != DefKind::Signature {
            self.owner = Some(def);
        }
        if own.is_some() && node.kind() == "function_expression" {
            if let Some(name) = own {
                self.bind(
                    self.scope,
                    self.sym(name),
                    Bind::Def(def),
                    name.start_byte(),
                    node.end_byte(),
                );
            }
        }
        self.type_params(def, node);
        self.params(def, node);
        let ret = node
            .child_by_field_name("return_type")
            .or_else(|| {
                // `new <T>(): A<T>`
                node.child_by_field_name("type")
                    .filter(|_| node.kind() == "construct_signature")
            })
            .map(|t| self.type_expr(t));
        let body = node.child_by_field_name("body");
        let generator = node.kind().starts_with("generator") || has_token(node, "*");
        let is_async = has_token(node, "async");
        let d = self.d(def);
        d.ret = ret;
        d.is_arrow = arrow;
        d.is_async = is_async;
        d.is_generator = generator;
        d.has_body = body.is_some();
        d.is_abstract = body.is_none();
        if let Some(body) = body {
            if body.kind() == "statement_block" {
                self.statements(&children(body));
            } else {
                let value = self.value(body);
                self.d(def).returns.push(value);
                self.context(value, Context::Return(def));
            }
        }
        self.owner = owner;
        self.this = this;
        self.leave(scope, outer);
        def
    }

    fn decorator(&mut self, node: Node) -> Option<ExprId> {
        let inner = node.named_child(0)?;
        let role = if inner.kind() == "call_expression" {
            Role::Value
        } else {
            Role::Decorator
        };
        Some(self.value_as(inner, role))
    }

    fn class(&mut self, node: Node) -> DefId {
        self.class_named(node, None)
    }

    fn class_named(&mut self, node: Node, given: Option<Node>) -> DefId {
        let name = node.child_by_field_name("name").or(given);
        let sym = name.map(|n| self.sym(n));
        let def = self.new_def(
            DefKind::Class,
            sym,
            name.map_or(node.start_byte(), |n| n.start_byte()),
            node,
        );
        let (scope, outer, owner, this) = (self.scope, self.def, self.owner, self.this);
        let mut decorators: Vec<ExprId> = Vec::new();
        for one in children(node)
            .into_iter()
            .filter(|c| c.kind() == "decorator")
        {
            decorators.extend(self.decorator(one));
        }
        self.d(def).decorators = decorators;
        self.enter(def, node, ScopeKind::Class);
        if let (Some(own), "class") = (node.child_by_field_name("name"), node.kind()) {
            self.bind(
                self.scope,
                self.sym(own),
                Bind::Def(def),
                own.start_byte(),
                node.end_byte(),
            );
        }
        if sym.is_some() {
            self.owner = Some(def);
        }
        self.type_params(def, node);
        for heritage in children(node)
            .into_iter()
            .filter(|c| c.kind() == "class_heritage")
        {
            let clauses = children(heritage);
            for clause in &clauses {
                match clause.kind() {
                    "extends_clause" => {
                        if let Some(value) = clause.child_by_field_name("value") {
                            let args = clause.child_by_field_name("type_arguments");
                            self.base(def, value, args);
                        }
                    }
                    "implements_clause" => {
                        for ty in children(*clause) {
                            self.base_type(def, ty, true);
                        }
                    }
                    // JavaScript: `class A extends B` without a clause node.
                    _ => self.base(def, *clause, None),
                }
            }
        }
        self.this = This::Def(def);
        let mut pending: Vec<Node> = Vec::new();
        for member in node
            .child_by_field_name("body")
            .map(children)
            .unwrap_or_default()
        {
            if member.kind() == "decorator" {
                pending.push(member);
                continue;
            }
            self.member(def, member, &pending);
            pending.clear();
        }
        self.this = this;
        self.owner = owner;
        self.leave(scope, outer);
        self.fields_of_this(def);
        def
    }

    /// JavaScript declares fields by assigning them: `this.x = v` in a constructor or method.
    fn fields_of_this(&mut self, class: DefId) {
        if !self.file.is_js {
            return;
        }
        let this_added: Vec<(Sym, u32, ExprId)> = self
            .file
            .added
            .iter()
            .filter(|a| {
                matches!(self.file.exprs[a.object as usize].kind, Expr::This)
                    && self.this_of(self.file.exprs[a.object as usize].scope) == This::Def(class)
            })
            .map(|a| (a.name, a.at, a.value))
            .collect();
        for (name, at, value) in this_added {
            let var = Var {
                ty: None,
                value: Some(value),
                from: From::Value,
                path: Vec::new(),
                constant: false,
            };
            self.d(class).members.push(Member {
                name: Some(name),
                at,
                kind: MemberKind::Field(var),
                is_static: false,
            });
        }
    }

    /// What `this` is in a scope, past arrow functions.
    fn this_of(&self, mut scope: ScopeId) -> This {
        loop {
            let s = &self.file.scopes[scope as usize];
            if let (ScopeKind::Function, Some(owner)) = (s.kind, s.owner) {
                let def = &self.file.defs[owner as usize];
                if !def.is_arrow {
                    return def.this;
                }
            }
            match s.parent {
                Some(parent) => scope = parent,
                None => return This::None,
            }
        }
    }

    fn base(&mut self, def: DefId, node: Node, args: Option<Node>) {
        let value = self.value(node);
        let args_from = args.map(|a| {
            let list = children(a).into_iter().map(|t| self.type_expr(t)).collect();
            self.ty(TypeNode::Tuple(list), a.start_byte())
        });
        let end = node.child_by_field_name("property").unwrap_or(node);
        let end = if node.kind() == "call_expression" {
            node.child_by_field_name("function").unwrap_or(node)
        } else {
            end
        };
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

    fn base_type(&mut self, def: DefId, node: Node, implements: bool) {
        let ty = self.type_expr(node);
        let mut end = node;
        while let Some(inner) = end.child_by_field_name("name") {
            end = inner;
        }
        let name = self.sym(end);
        self.d(def).bases.push(Base {
            value: None,
            ty: Some(ty),
            args_from: None,
            implements,
            at: end.start_byte() as u32,
            name,
        });
    }

    /// The name of a member, when it is written out: `a`, `"a"`, `#a`, `[Symbol.iterator]`.
    fn key(&mut self, node: Node) -> Option<Sym> {
        match node.kind() {
            "computed_property_name" => {
                let inner = node.named_child(0)?;
                self.value(inner);
                let text = self.text(inner);
                match inner.kind() {
                    "string" => Some(self.string(inner)),
                    "member_expression" if text.starts_with("Symbol.") => {
                        Some(self.names.id(&format!("[{text}]")))
                    }
                    _ => None,
                }
            }
            "string" => Some(self.string(node)),
            _ => Some(self.sym(node)),
        }
    }

    fn member(&mut self, class: DefId, node: Node, decorators: &[Node]) {
        let is_static = has_token(node, "static");
        match node.kind() {
            "method_definition" | "abstract_method_signature" | "method_signature" => {
                let Some(name) = node.child_by_field_name("name") else {
                    return;
                };
                let key = self.key(name);
                self.this = This::Def(class);
                let id = self.function(node, DefKind::Method, Some(name));
                let accessor = if has_token(node, "get") {
                    Accessor::Get
                } else if has_token(node, "set") {
                    Accessor::Set
                } else {
                    Accessor::None
                };
                let found: Vec<ExprId> = decorators
                    .iter()
                    .filter_map(|d| self.decorator(*d))
                    .collect();
                let d = self.d(id);
                d.name = key;
                d.accessor = accessor;
                d.is_static = is_static;
                d.decorators = found;
                self.d(class).members.push(Member {
                    name: key,
                    at: name.start_byte() as u32,
                    kind: MemberKind::Def(id),
                    is_static,
                });
            }
            "public_field_definition" | "property_signature" => {
                let Some(name) = node.child_by_field_name("name") else {
                    return;
                };
                let key = self.key(name);
                let ty = node.child_by_field_name("type").map(|t| self.type_expr(t));
                let value = node
                    .child_by_field_name("value")
                    .map(|v| self.named_value(v, name));
                if let Some(value) = value {
                    if let Some(ty) = ty {
                        self.context(value, Context::Typed(ty));
                    }
                    if let Expr::Def(d) = self.file.exprs[value as usize].kind {
                        if self.file.defs[d as usize].kind == DefKind::Function {
                            self.d(d).kind = DefKind::Method;
                            self.d(d).this = This::Def(class);
                        }
                    }
                }
                for one in children(node)
                    .into_iter()
                    .filter(|c| c.kind() == "decorator")
                {
                    self.decorator(one);
                }
                for one in decorators {
                    self.decorator(*one);
                }
                let var = Var {
                    ty,
                    value,
                    from: From::Value,
                    path: Vec::new(),
                    constant: false,
                };
                self.d(class).members.push(Member {
                    name: key,
                    at: name.start_byte() as u32,
                    kind: MemberKind::Field(var),
                    is_static,
                });
            }
            "index_signature" => {
                let key = node
                    .child_by_field_name("index_type")
                    .map(|t| self.type_expr(t));
                let value = node.child_by_field_name("type").map(|t| self.type_expr(t));
                if let (Some(key), Some(value)) = (key, value) {
                    self.d(class).members.push(Member {
                        name: None,
                        at: node.start_byte() as u32,
                        kind: MemberKind::Index(key, value),
                        is_static: false,
                    });
                }
            }
            "call_signature" | "construct_signature" => {
                let id = self.function(node, DefKind::Signature, None);
                let kind = if node.kind() == "call_signature" {
                    MemberKind::Call(id)
                } else {
                    MemberKind::New(id)
                };
                self.d(class).members.push(Member {
                    name: None,
                    at: node.start_byte() as u32,
                    kind,
                    is_static: false,
                });
            }
            "class_static_block" => {
                if let Some(body) = node.child_by_field_name("body") {
                    self.block(body);
                }
            }
            _ => {}
        }
    }

    fn interface(&mut self, node: Node) {
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        let sym = self.sym(name);
        let def = self.new_def(DefKind::Interface, Some(sym), name.start_byte(), node);
        self.bind(
            self.scope,
            sym,
            Bind::Def(def),
            name.start_byte(),
            node.end_byte(),
        );
        let (scope, outer, this) = (self.scope, self.def, self.this);
        self.enter(def, node, ScopeKind::Class);
        self.type_params(def, node);
        for clause in children(node)
            .into_iter()
            .filter(|c| c.kind() == "extends_type_clause")
        {
            for ty in children(clause) {
                self.base_type(def, ty, false);
            }
        }
        for member in node
            .child_by_field_name("body")
            .map(children)
            .unwrap_or_default()
        {
            self.member(def, member, &[]);
        }
        self.this = this;
        self.leave(scope, outer);
    }

    fn enumeration(&mut self, node: Node) {
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        let sym = self.sym(name);
        let def = self.new_def(DefKind::Enum, Some(sym), name.start_byte(), node);
        self.bind(
            self.scope,
            sym,
            Bind::Def(def),
            name.start_byte(),
            node.end_byte(),
        );
        for one in node
            .child_by_field_name("body")
            .map(children)
            .unwrap_or_default()
        {
            let key = one.child_by_field_name("name").unwrap_or(one);
            if let Some(value) = one.child_by_field_name("value") {
                self.value(value);
            }
            let member = self.string(key);
            let var = Var {
                ty: None,
                value: None,
                from: From::Value,
                path: Vec::new(),
                constant: true,
            };
            self.d(def).members.push(Member {
                name: Some(member),
                at: key.start_byte() as u32,
                kind: MemberKind::Field(var),
                is_static: true,
            });
        }
    }

    fn namespace(&mut self, node: Node) {
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        if name.kind() == "string" {
            // `declare module "x" { … }`: declarations for another module; read for the names it uses.
            let outer = self.scope;
            self.push_scope(ScopeKind::Block, self.def, node.start_byte());
            let exports = std::mem::take(&mut self.file.exports);
            for item in children(body) {
                self.statement(item);
            }
            self.file.exports = exports;
            self.scope = outer;
            return;
        }
        let sym = self.sym(name);
        let def = self.new_def(DefKind::Namespace, Some(sym), name.start_byte(), node);
        self.bind(
            self.scope,
            sym,
            Bind::Def(def),
            name.start_byte(),
            node.end_byte(),
        );
        let (scope, outer) = (self.scope, self.def);
        self.enter(def, node, ScopeKind::Function);
        let exports = std::mem::take(&mut self.file.exports);
        for item in children(body) {
            self.statement(item);
        }
        self.file.exports = exports;
        self.leave(scope, outer);
    }

    // ------------------------------------------------------------ expressions

    fn value(&mut self, node: Node) -> ExprId {
        self.value_as(node, Role::Value)
    }

    fn value_as(&mut self, node: Node, role: Role) -> ExprId {
        if self.depth > MAX_DEPTH {
            return self.expr(Expr::Unknown, node.start_byte(), node.start_byte());
        }
        self.depth += 1;
        let id = self.value_inner(node, role);
        self.depth -= 1;
        id
    }

    fn first(&mut self, node: Node, role: Role) -> ExprId {
        match children(node).first() {
            Some(inner) => self.value_as(*inner, role),
            None => self.expr(Expr::Unknown, node.start_byte(), node.start_byte()),
        }
    }

    fn value_inner(&mut self, node: Node, role: Role) -> ExprId {
        let start = node.start_byte();
        match node.kind() {
            "identifier" | "undefined" => {
                if self.text(node) == "undefined" {
                    return self.expr(Expr::Prim(Prim::Void), start, start);
                }
                let sym = self.sym(node);
                let id = self.expr(Expr::Name(sym), start, start);
                self.site(start, sym, role, What::Expr(id));
                id
            }
            "member_expression" => {
                let (Some(object), Some(property)) = (
                    node.child_by_field_name("object"),
                    node.child_by_field_name("property"),
                ) else {
                    return self.first(node, role);
                };
                let object = self.value(object);
                let sym = self.sym(property);
                let id = self.expr(Expr::Member(object, sym), property.start_byte(), start);
                self.site(property.start_byte(), sym, role, What::Expr(id));
                id
            }
            "subscript_expression" => {
                let object = node.child_by_field_name("object").map(|n| self.value(n));
                let index = node.child_by_field_name("index").map(|n| self.value(n));
                match (object, index) {
                    (Some(object), Some(index)) => {
                        self.expr(Expr::Index(object, vec![index]), start, start)
                    }
                    _ => self.expr(Expr::Unknown, start, start),
                }
            }
            "call_expression" => self.call(node, false),
            "new_expression" => self.call(node, true),
            "arrow_function" | "function_expression" | "generator_function" => {
                let def = self.function(node, DefKind::Function, None);
                let at = self.file.defs[def as usize].name_at as usize;
                self.expr(Expr::Def(def), at, start)
            }
            "class" => {
                let def = self.class(node);
                self.expr(Expr::Def(def), start, start)
            }
            "object" => self.object(node),
            "array" => {
                let mut items = Vec::new();
                for one in children(node) {
                    if one.kind() == "spread_element" {
                        let inner = self.first(one, Role::Value);
                        items.push(self.expr(
                            Expr::Spread(inner),
                            one.start_byte(),
                            one.start_byte(),
                        ));
                    } else {
                        items.push(self.value(one));
                    }
                }
                let id = self.expr(Expr::List(items.clone(), Container::Array), start, start);
                for (i, item) in items.into_iter().enumerate() {
                    self.context(item, Context::Element(id, i as u32));
                }
                id
            }
            "string" => {
                let sym = self.string(node);
                self.expr(Expr::Str(sym), start, start)
            }
            "template_string" => {
                for part in children(node)
                    .into_iter()
                    .filter(|c| c.kind() == "template_substitution")
                {
                    self.first(part, Role::Value);
                }
                self.expr(Expr::Prim(Prim::Str), start, start)
            }
            "number" => match self.text(node).parse::<u32>() {
                Ok(n) => self.expr(Expr::Int(n), start, start),
                Err(_) => self.expr(Expr::Prim(Prim::Num), start, start),
            },
            "regex" => self.expr(Expr::Prim(Prim::Regex), start, start),
            "true" | "false" => self.expr(Expr::Prim(Prim::Bool), start, start),
            "null" => self.expr(Expr::Prim(Prim::Null), start, start),
            "this" => self.expr(Expr::This, start, start),
            "super" => self.expr(Expr::Super, start, start),
            "await_expression" => {
                let inner = self.first(node, Role::Value);
                self.expr(Expr::Await(inner), start, start)
            }
            "yield_expression" => {
                let all = has_token(node, "*");
                for child in children(node) {
                    let value = self.value(child);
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
            "binary_expression" => {
                let (Some(left), Some(right)) = (
                    node.child_by_field_name("left"),
                    node.child_by_field_name("right"),
                ) else {
                    return self.expr(Expr::Prim(Prim::Bool), start, start);
                };
                let operator = node
                    .child_by_field_name("operator")
                    .map_or("", |o| self.text(o));
                let left_id = self.value(left);
                // `a instanceof A && a.m()`: the right side is only read when the left holds.
                let outer = self.scope;
                if matches!(operator, "&&" | "||") {
                    let guards = self.guards_of(left, operator == "&&", right.start_byte());
                    if !guards.is_empty() {
                        let scope = self.push_scope(ScopeKind::Block, self.def, right.start_byte());
                        self.file.scopes[scope as usize].guards = guards;
                    }
                }
                let right_id = self.value(right);
                self.scope = outer;
                match operator {
                    "||" | "??" => {
                        let id = self.expr(Expr::Any(vec![left_id, right_id]), start, start);
                        self.context(right_id, Context::Through(id));
                        self.context(left_id, Context::Through(id));
                        id
                    }
                    "&&" => {
                        let id = self.expr(Expr::Same(right_id), start, start);
                        self.context(right_id, Context::Through(id));
                        id
                    }
                    "+" | "-" | "*" | "/" | "%" | "**" | "|" | "&" | "^" | "<<" | ">>" | ">>>" => {
                        let operator = self.names.id(operator);
                        self.expr(Expr::Binary(operator, left_id, right_id), start, start)
                    }
                    _ => self.expr(Expr::Prim(Prim::Bool), start, start),
                }
            }
            "unary_expression" => {
                let operator = node
                    .child_by_field_name("operator")
                    .map_or("", |o| self.text(o));
                self.children_of(node);
                let prim = match operator {
                    "!" | "delete" => Prim::Bool,
                    "typeof" => Prim::Str,
                    "void" => Prim::Void,
                    _ => Prim::Num,
                };
                self.expr(Expr::Prim(prim), start, start)
            }
            "update_expression" => {
                self.children_of(node);
                self.expr(Expr::Prim(Prim::Num), start, start)
            }
            "ternary_expression" => {
                let test = node.child_by_field_name("condition");
                if let Some(test) = test {
                    self.value(test);
                }
                let mut sides = Vec::new();
                for (field, yes) in [("consequence", true), ("alternative", false)] {
                    if let Some(side) = node.child_by_field_name(field) {
                        let outer = self.scope;
                        if let Some(test) = test {
                            let guards = self.guards_of(test, yes, side.start_byte());
                            if !guards.is_empty() {
                                let scope =
                                    self.push_scope(ScopeKind::Block, self.def, side.start_byte());
                                self.file.scopes[scope as usize].guards = guards;
                            }
                        }
                        sides.push(self.value(side));
                        self.scope = outer;
                    }
                }
                let id = self.expr(Expr::Any(sides.clone()), start, start);
                for side in sides {
                    self.context(side, Context::Through(id));
                }
                id
            }
            "assignment_expression" => self.assignment(node),
            "augmented_assignment_expression" => {
                let left = node.child_by_field_name("left").map(|n| self.value(n));
                let right = node.child_by_field_name("right").map(|n| self.value(n));
                match (left, right) {
                    (Some(l), Some(r)) => self.expr(Expr::Any(vec![l, r]), start, start),
                    _ => self.expr(Expr::Unknown, start, start),
                }
            }
            "parenthesized_expression" => {
                let inner = self.first(node, role);
                let id = self.expr(Expr::Same(inner), start, start);
                self.context(inner, Context::Through(id));
                id
            }
            "sequence_expression" => {
                let ids: Vec<ExprId> = children(node).into_iter().map(|c| self.value(c)).collect();
                match ids.last() {
                    Some(last) => self.expr(Expr::Same(*last), start, start),
                    None => self.expr(Expr::Unknown, start, start),
                }
            }
            "non_null_expression" => {
                let inner = self.first(node, role);
                let id = self.expr(Expr::Same(inner), start, start);
                self.context(inner, Context::Through(id));
                id
            }
            "as_expression" | "satisfies_expression" | "type_assertion" => {
                let parts = children(node);
                let (mut value, mut ty) = (None, None);
                for part in &parts {
                    if node.kind() == "type_assertion" && part.kind() == "type_arguments" {
                        ty = part.named_child(0).map(|t| self.type_expr(t));
                    } else if value.is_none() {
                        value = Some(self.value(*part));
                    } else {
                        ty = Some(self.type_expr(*part));
                    }
                }
                let value = value.unwrap_or_else(|| self.expr(Expr::Unknown, start, start));
                match ty {
                    Some(ty) => {
                        self.context(value, Context::Typed(ty));
                        let kind = if node.kind() == "satisfies_expression" {
                            Expr::Same(value)
                        } else {
                            Expr::Cast(ty, value)
                        };
                        self.expr(kind, start, start)
                    }
                    None => self.expr(Expr::Same(value), start, start),
                }
            }
            "instantiation_expression" => {
                let inner = self.first(node, role);
                if let Some(args) = node.child_by_field_name("type_arguments") {
                    self.type_args(args);
                }
                self.expr(Expr::Same(inner), start, start)
            }
            "jsx_element" => {
                for child in children(node) {
                    match child.kind() {
                        "jsx_opening_element" => self.jsx(child),
                        "jsx_closing_element" => {
                            if let Some(name) = child.child_by_field_name("name") {
                                self.jsx_name(name);
                            }
                        }
                        "jsx_text" | "html_character_reference" => {}
                        _ => {
                            self.value(child);
                        }
                    }
                }
                self.expr(Expr::Unknown, start, start)
            }
            "jsx_self_closing_element" => {
                self.jsx(node);
                self.expr(Expr::Unknown, start, start)
            }
            "import" => {
                let sym = self.names.id("import");
                self.expr(Expr::Import(sym), start, start)
            }
            "spread_element" => {
                let inner = self.first(node, Role::Value);
                self.expr(Expr::Spread(inner), start, start)
            }
            "meta_property" | "comment" => self.expr(Expr::Unknown, start, start),
            _ => {
                self.children_of(node);
                self.expr(Expr::Unknown, start, start)
            }
        }
    }

    fn children_of(&mut self, node: Node) {
        for child in children(node) {
            self.value(child);
        }
    }

    fn jsx_name(&mut self, name: Node) {
        if name.kind() == "identifier" && self.text(name).starts_with(|c: char| c.is_lowercase()) {
            return;
        }
        self.value_as(name, Role::Jsx);
    }

    fn jsx(&mut self, node: Node) {
        let name = node.child_by_field_name("name");
        if let Some(name) = name {
            self.jsx_name(name);
        }
        for child in children(node) {
            if Some(child) == name {
                continue;
            }
            match child.kind() {
                "jsx_attribute" => {
                    for part in children(child) {
                        if part.kind() != "property_identifier"
                            && part.kind() != "jsx_namespace_name"
                        {
                            self.value(part);
                        }
                    }
                }
                "type_arguments" => {
                    self.type_args(child);
                }
                _ => {
                    self.value(child);
                }
            }
        }
    }

    fn type_args(&mut self, node: Node) -> Vec<TypeId> {
        children(node)
            .into_iter()
            .map(|t| self.type_expr(t))
            .collect()
    }

    fn call(&mut self, node: Node, new: bool) -> ExprId {
        let start = node.start_byte();
        let callee = node.child_by_field_name(if new { "constructor" } else { "function" });
        let Some(callee) = callee else {
            return self.expr(Expr::Unknown, start, start);
        };
        // `await f<T>(x)` is read as `(await f)<T>(x)`.
        let awaited = callee.kind() == "await_expression" && !new;
        let callee = match children(callee).first() {
            Some(inner) if awaited => *inner,
            _ => callee,
        };
        let function = self.value_as(callee, if new { Role::New } else { Role::Call });
        let types = node
            .child_by_field_name("type_arguments")
            .map(|t| self.type_args(t))
            .unwrap_or_default();
        let arguments = node.child_by_field_name("arguments");
        // `require("m")` and `import("m")`
        if let (Some(arguments), "identifier" | "import") = (arguments, callee.kind()) {
            if matches!(self.text(callee), "require" | "import") {
                if let Some(module) = arguments.named_child(0).filter(|a| a.kind() == "string") {
                    let sym = self.string(module);
                    let id = self.expr(Expr::Import(sym), start, start);
                    if callee.kind() == "import" {
                        let promise = self.names.id("import()");
                        return self.expr(Expr::Binary(promise, id, id), start, start);
                    }
                    return id;
                }
            }
        }
        let mut args = Vec::new();
        if let Some(arguments) = arguments {
            if arguments.kind() == "template_string" {
                self.value(arguments);
            } else {
                for one in children(arguments) {
                    let spread = one.kind() == "spread_element";
                    let value = if spread {
                        self.first(one, Role::Value)
                    } else {
                        self.value(one)
                    };
                    args.push(Arg {
                        name: None,
                        value,
                        spread,
                    });
                }
            }
        }
        let list: Vec<ExprId> = args.iter().map(|a| a.value).collect();
        let id = self.expr(Expr::Call(function, args, types, new), start, start);
        for (i, value) in list.into_iter().enumerate() {
            self.context(value, Context::Arg(id, i as u32));
        }
        if awaited {
            return self.expr(Expr::Await(id), start, start);
        }
        id
    }

    fn object(&mut self, node: Node) -> ExprId {
        let start = node.start_byte();
        // The id is needed for `this` in its methods, so it is made first and filled afterwards.
        let id = self.expr(Expr::Object(Vec::new()), start, start);
        let this = self.this;
        let mut props = Vec::new();
        for one in children(node) {
            match one.kind() {
                "pair" => {
                    let (Some(key), Some(value)) = (
                        one.child_by_field_name("key"),
                        one.child_by_field_name("value"),
                    ) else {
                        continue;
                    };
                    let name = self.key(key);
                    let first = self.file.defs.len();
                    if value.kind() != "arrow_function" {
                        self.this = This::Object(id);
                    }
                    let value = match name {
                        Some(_) => self.named_value(value, key),
                        None => self.value(value),
                    };
                    self.this = this;
                    if let Expr::Def(def) = self.file.exprs[value as usize].kind {
                        if def as usize == first && self.file.defs[first].kind == DefKind::Function
                        {
                            self.d(def).kind = DefKind::Method;
                            if !self.file.defs[first].is_arrow {
                                self.d(def).this = This::Object(id);
                            }
                        }
                    }
                    props.push(Prop {
                        name,
                        at: key.start_byte() as u32,
                        value,
                        spread: false,
                    });
                }
                "shorthand_property_identifier" => {
                    let sym = self.sym(one);
                    let value = self.expr(Expr::Name(sym), one.start_byte(), one.start_byte());
                    self.site(one.start_byte(), sym, Role::Value, What::Expr(value));
                    props.push(Prop {
                        name: Some(sym),
                        at: one.start_byte() as u32,
                        value,
                        spread: false,
                    });
                }
                "spread_element" => {
                    let value = self.first(one, Role::Value);
                    props.push(Prop {
                        name: None,
                        at: one.start_byte() as u32,
                        value,
                        spread: true,
                    });
                }
                "method_definition" => {
                    let Some(name) = one.child_by_field_name("name") else {
                        continue;
                    };
                    let key = self.key(name);
                    self.this = This::Object(id);
                    let def = self.function(one, DefKind::Method, Some(name));
                    self.this = this;
                    let accessor = if has_token(one, "get") {
                        Accessor::Get
                    } else if has_token(one, "set") {
                        Accessor::Set
                    } else {
                        Accessor::None
                    };
                    self.d(def).accessor = accessor;
                    let value = self.expr(Expr::Def(def), name.start_byte(), name.start_byte());
                    props.push(Prop {
                        name: key,
                        at: name.start_byte() as u32,
                        value,
                        spread: false,
                    });
                }
                _ => {}
            }
        }
        for prop in &props {
            if let Some(name) = prop.name {
                self.context(prop.value, Context::Prop(id, name));
            }
        }
        self.file.exprs[id as usize].kind = Expr::Object(props);
        id
    }

    fn assignment(&mut self, node: Node) -> ExprId {
        let start = node.start_byte();
        let (Some(left), Some(right)) = (
            node.child_by_field_name("left"),
            node.child_by_field_name("right"),
        ) else {
            return self.expr(Expr::Unknown, start, start);
        };
        if left.kind() == "member_expression" {
            let target = self.value(left);
            let this = self.this;
            // `F.prototype.m = function () {}`: `this` is an instance of F.
            let value = self.named_value(right, left);
            self.this = this;
            self.context(value, Context::Place(target));
            if let Expr::Member(object, name) = self.file.exprs[target as usize].kind {
                let at = self.file.exprs[target as usize].at;
                let (object, prototype) = match self.file.exprs[object as usize].kind {
                    Expr::Member(inner, p) if &*self.names.text(p) == "prototype" => (inner, true),
                    _ => (object, false),
                };
                if &*self.names.text(name) == "prototype" || prototype {
                    self.prototype_of(object, value);
                }
                let text = (
                    self.names.text(name),
                    self.file.exprs[object as usize]
                        .path
                        .map(|p| self.names.text(p)),
                );
                if &*text.0 == "exports" && text.1.as_deref() == Some("module") {
                    self.file.export_equals = Some(value);
                } else {
                    self.file.added.push(Added {
                        object,
                        prototype,
                        name,
                        at,
                        value,
                    });
                }
            }
            return self.expr(Expr::Same(value), start, start);
        }
        if left.kind() == "identifier" {
            self.value(left);
            let value = self.named_value(right, left);
            let sym = self.sym(left);
            // An assignment later than the declaration: one more value of the name.
            let mut scope = Some(self.scope);
            while let Some(at) = scope {
                if let Some(bindings) = self.file.scopes[at as usize].names.get(&sym) {
                    if let Some(Binding {
                        kind: Bind::Var(var),
                        ..
                    }) = bindings.first()
                    {
                        let ty = var.ty;
                        if let Some(ty) = ty {
                            self.context(value, Context::Typed(ty));
                        }
                        let var = Var {
                            ty,
                            value: Some(value),
                            from: From::Value,
                            path: Vec::new(),
                            constant: false,
                        };
                        self.bind(at, sym, Bind::Var(var), left.start_byte(), node.end_byte());
                    }
                    break;
                }
                scope = self.file.scopes[at as usize].parent;
            }
            return self.expr(Expr::Same(value), start, start);
        }
        if matches!(left.kind(), "object_pattern" | "array_pattern") {
            let value = self.value(right);
            return self.expr(Expr::Same(value), start, start);
        }
        self.value(left);
        let value = self.value(right);
        self.expr(Expr::Same(value), start, start)
    }

    /// Methods assigned to a prototype have the instance as `this`.
    fn prototype_of(&mut self, object: ExprId, value: ExprId) {
        let Expr::Name(name) = self.file.exprs[object as usize].kind else {
            return;
        };
        let mut scope = Some(self.scope);
        while let Some(at) = scope {
            if let Some(bindings) = self.file.scopes[at as usize].names.get(&name) {
                let class = bindings.iter().find_map(|b| match &b.kind {
                    Bind::Def(d) => Some(*d),
                    Bind::Var(Var { value: Some(v), .. }) => {
                        match self.file.exprs[*v as usize].kind {
                            Expr::Def(d) => Some(d),
                            _ => None,
                        }
                    }
                    _ => None,
                });
                if let Some(class) = class {
                    let defs: Vec<DefId> = match &self.file.exprs[value as usize].kind {
                        Expr::Def(d) => vec![*d],
                        Expr::Object(props) => props
                            .iter()
                            .filter_map(|p| match self.file.exprs[p.value as usize].kind {
                                Expr::Def(d) => Some(d),
                                _ => None,
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    for def in defs {
                        self.d(def).this = This::Def(class);
                        self.d(def).kind = DefKind::Method;
                    }
                }
                return;
            }
            scope = self.file.scopes[at as usize].parent;
        }
    }

    // ------------------------------------------------------------ guards

    /// What a condition says when it holds (`yes`) or fails. Reads the tree only; the expressions are lowered again
    /// without sites, so nothing is counted twice.
    fn guards_of(&mut self, node: Node, yes: bool, from: usize) -> Vec<Guard> {
        let sites = self.file.sites.len();
        let out = self.guard(node, yes, from as u32, 0);
        self.file.sites.truncate(sites);
        out
    }

    fn guard(&mut self, node: Node, yes: bool, from: u32, depth: u32) -> Vec<Guard> {
        if depth > 8 {
            return Vec::new();
        }
        match node.kind() {
            "parenthesized_expression" => match node.named_child(0) {
                Some(inner) => self.guard(inner, yes, from, depth + 1),
                None => Vec::new(),
            },
            "unary_expression"
                if node
                    .child_by_field_name("operator")
                    .is_some_and(|o| self.text(o) == "!") =>
            {
                match node.child_by_field_name("argument") {
                    Some(inner) => self.guard(inner, !yes, from, depth + 1),
                    None => Vec::new(),
                }
            }
            "call_expression" => {
                let defs = self.file.defs.len();
                let id = self.value(node);
                if self.file.defs.len() != defs {
                    return Vec::new();
                }
                let Expr::Call(_, args, _, _) = &self.file.exprs[id as usize].kind else {
                    return Vec::new();
                };
                args.iter()
                    .enumerate()
                    .filter_map(|(i, a)| {
                        let path = self.file.exprs[a.value as usize].path?;
                        Some(Guard {
                            path,
                            test: Test::Call(id, i as u32),
                            yes,
                            from,
                        })
                    })
                    .collect()
            }
            "binary_expression" => {
                let (Some(left), Some(right)) = (
                    node.child_by_field_name("left"),
                    node.child_by_field_name("right"),
                ) else {
                    return Vec::new();
                };
                let operator = node
                    .child_by_field_name("operator")
                    .map_or("", |o| self.text(o));
                match operator {
                    "&&" if yes => [
                        self.guard(left, yes, from, depth + 1),
                        self.guard(right, yes, from, depth + 1),
                    ]
                    .concat(),
                    "||" if !yes => [
                        self.guard(left, yes, from, depth + 1),
                        self.guard(right, yes, from, depth + 1),
                    ]
                    .concat(),
                    "instanceof" => {
                        let (value, class) = (self.value(left), self.value(right));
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
                    "in" if left.kind() == "string" => {
                        let (name, value) = (self.string(left), self.value(right));
                        match self.file.exprs[value as usize].path {
                            Some(path) => vec![Guard {
                                path,
                                test: Test::Has(name),
                                yes,
                                from,
                            }],
                            None => Vec::new(),
                        }
                    }
                    "===" | "==" | "!==" | "!=" => {
                        let yes = if operator.starts_with('!') { !yes } else { yes };
                        if left.kind() == "unary_expression" && right.kind() == "string" {
                            if let Some(inner) = left.child_by_field_name("argument") {
                                let (value, name) = (self.value(inner), self.string(right));
                                return match self.file.exprs[value as usize].path {
                                    Some(path) => vec![Guard {
                                        path,
                                        test: Test::TypeOf(name),
                                        yes,
                                        from,
                                    }],
                                    None => Vec::new(),
                                };
                            }
                        }
                        let (value, with) = (self.value(left), self.value(right));
                        self.equals(value, with, yes, from as usize)
                            .into_iter()
                            .collect()
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn equals(&mut self, value: ExprId, with: ExprId, yes: bool, from: usize) -> Option<Guard> {
        let Expr::Member(object, name) = self.file.exprs[value as usize].kind else {
            return None;
        };
        let path = self.file.exprs[object as usize].path?;
        matches!(
            self.file.exprs[with as usize].kind,
            Expr::Str(_) | Expr::Member(..) | Expr::Int(_)
        )
        .then_some(Guard {
            path,
            test: Test::Equals(name, with),
            yes,
            from: from as u32,
        })
    }

    // ------------------------------------------------------------ types

    fn type_expr(&mut self, node: Node) -> TypeId {
        if self.depth > MAX_DEPTH {
            return self.ty(TypeNode::Unknown, node.start_byte());
        }
        self.depth += 1;
        let id = self.type_inner(node);
        self.depth -= 1;
        id
    }

    fn type_first(&mut self, node: Node) -> TypeId {
        match node.named_child(0) {
            Some(inner) => self.type_expr(inner),
            None => self.ty(TypeNode::Unknown, node.start_byte()),
        }
    }

    fn type_ref(&mut self, node: Node, args: Vec<TypeId>) -> TypeId {
        let (name, module) = match node.kind() {
            "nested_type_identifier" | "nested_identifier" => (
                node.child_by_field_name("name")
                    .or_else(|| node.child_by_field_name("property"))
                    .unwrap_or(node),
                node.child_by_field_name("module")
                    .or_else(|| node.child_by_field_name("object")),
            ),
            "member_expression" => (
                node.child_by_field_name("property").unwrap_or(node),
                node.child_by_field_name("object"),
            ),
            _ => (node, None),
        };
        let qualifier = module.map(|m| self.type_ref(m, Vec::new()));
        let sym = self.sym(name);
        let id = self.ty(TypeNode::Ref(sym, qualifier, args), name.start_byte());
        self.site(name.start_byte(), sym, Role::Type, What::Type(id));
        id
    }

    fn type_inner(&mut self, node: Node) -> TypeId {
        let at = node.start_byte();
        match node.kind() {
            "type_annotation"
            | "parenthesized_type"
            | "readonly_type"
            | "opting_type_annotation"
            | "omitting_type_annotation"
            | "constraint"
            | "default_type"
            | "optional_type" => self.type_first(node),
            "type_identifier" | "nested_type_identifier" | "identifier" | "nested_identifier" => {
                self.type_ref(node, Vec::new())
            }
            "predefined_type" => {
                let kind = match self.text(node) {
                    "string" => TypeNode::Prim(Prim::Str),
                    "number" => TypeNode::Prim(Prim::Num),
                    "boolean" => TypeNode::Prim(Prim::Bool),
                    "void" | "undefined" => TypeNode::Prim(Prim::Void),
                    "symbol" => TypeNode::Prim(Prim::Symbol),
                    "bigint" => TypeNode::Prim(Prim::BigInt),
                    "never" => TypeNode::Prim(Prim::Never),
                    "object" => TypeNode::Prim(Prim::Object),
                    _ => TypeNode::Any,
                };
                self.ty(kind, at)
            }
            "generic_type" => {
                let args = node
                    .child_by_field_name("type_arguments")
                    .map(|a| self.type_args(a))
                    .unwrap_or_default();
                match node.child_by_field_name("name") {
                    Some(name) => self.type_ref(name, args),
                    None => self.ty(TypeNode::Unknown, at),
                }
            }
            "union_type" | "intersection_type" => {
                let parts: Vec<TypeId> = children(node)
                    .into_iter()
                    .map(|t| self.type_expr(t))
                    .collect();
                let kind = if node.kind() == "union_type" {
                    TypeNode::Union(parts)
                } else {
                    TypeNode::Inter(parts)
                };
                self.ty(kind, at)
            }
            "array_type" => {
                let inner = self.type_first(node);
                self.ty(TypeNode::Array(inner), at)
            }
            "tuple_type" => {
                let mut parts = Vec::new();
                for one in children(node) {
                    parts.push(match one.kind() {
                        "required_parameter" | "optional_parameter" => {
                            let rest = one
                                .child_by_field_name("pattern")
                                .is_some_and(|p| p.kind() == "rest_pattern");
                            let inner = match one.child_by_field_name("type") {
                                Some(t) => self.type_expr(t),
                                None => self.ty(TypeNode::Unknown, at),
                            };
                            if rest {
                                self.ty(TypeNode::Rest(inner), at)
                            } else {
                                inner
                            }
                        }
                        _ => self.type_expr(one),
                    });
                }
                self.ty(TypeNode::Tuple(parts), at)
            }
            "rest_type" => {
                let inner = self.type_first(node);
                self.ty(TypeNode::Rest(inner), at)
            }
            "literal_type" => {
                let kind = match node.named_child(0) {
                    Some(inner) if inner.kind() == "string" => TypeNode::Str(self.string(inner)),
                    Some(inner) if inner.kind() == "number" => match self.text(inner).parse() {
                        Ok(n) => TypeNode::Num(n),
                        Err(_) => TypeNode::Prim(Prim::Num),
                    },
                    Some(inner) if inner.kind() == "null" => TypeNode::Prim(Prim::Null),
                    Some(inner) if inner.kind() == "undefined" => TypeNode::Prim(Prim::Void),
                    Some(inner) if matches!(inner.kind(), "true" | "false") => {
                        TypeNode::Prim(Prim::Bool)
                    }
                    _ => TypeNode::Unknown,
                };
                self.ty(kind, at)
            }
            "template_literal_type" => {
                for part in children(node)
                    .into_iter()
                    .filter(|c| c.kind() == "template_type")
                {
                    self.type_first(part);
                }
                self.ty(TypeNode::Prim(Prim::Str), at)
            }
            "function_type" | "constructor_type" => {
                let this = self.this;
                let def = self.function(node, DefKind::Signature, None);
                self.this = this;
                if self.file.defs[def as usize].ret.is_none() {
                    let ret = node.child_by_field_name("type").map(|t| self.type_expr(t));
                    self.d(def).ret = ret;
                }
                if node.kind() == "constructor_type" {
                    let holder = self.new_def(DefKind::Interface, None, at, node);
                    self.d(holder).members.push(Member {
                        name: None,
                        at: at as u32,
                        kind: MemberKind::New(def),
                        is_static: false,
                    });
                    return self.ty(TypeNode::Def(holder), at);
                }
                self.ty(TypeNode::Def(def), at)
            }
            "object_type" => {
                let members = children(node);
                if let [only] = &members[..] {
                    if let Some(clause) = children(*only)
                        .into_iter()
                        .find(|c| c.kind() == "mapped_type_clause")
                    {
                        return self.mapped(*only, clause, at);
                    }
                }
                let def = self.new_def(DefKind::Interface, None, at, node);
                let (scope, outer, this) = (self.scope, self.def, self.this);
                self.enter(def, node, ScopeKind::Class);
                for member in members {
                    self.member(def, member, &[]);
                }
                self.this = this;
                self.leave(scope, outer);
                self.ty(TypeNode::Def(def), at)
            }
            "type_query" => {
                let mut target = node.named_child(0);
                if let Some(inner) = target.filter(|t| t.kind() == "instantiation_expression") {
                    if let Some(args) = inner.child_by_field_name("type_arguments") {
                        self.type_args(args);
                    }
                    target = inner.named_child(0);
                }
                match target {
                    Some(inner) => {
                        let value = self.value(inner);
                        self.ty(TypeNode::TypeOf(value), at)
                    }
                    None => self.ty(TypeNode::Unknown, at),
                }
            }
            "index_type_query" => {
                let inner = self.type_first(node);
                self.ty(TypeNode::KeyOf(inner), at)
            }
            "lookup_type" => {
                let parts: Vec<TypeId> = children(node)
                    .into_iter()
                    .map(|t| self.type_expr(t))
                    .collect();
                match parts[..] {
                    [object, index] => self.ty(TypeNode::Index(object, index), at),
                    _ => self.ty(TypeNode::Unknown, at),
                }
            }
            "conditional_type" => {
                let outer = self.scope;
                self.push_scope(ScopeKind::Block, self.def, at);
                let mut parts = Vec::new();
                for field in ["left", "right", "consequence", "alternative"] {
                    parts.push(match node.child_by_field_name(field) {
                        Some(t) => self.type_expr(t),
                        None => self.ty(TypeNode::Unknown, at),
                    });
                }
                self.scope = outer;
                self.ty(TypeNode::Cond(parts[0], parts[1], parts[2], parts[3]), at)
            }
            "infer_type" => {
                for bound in children(node).into_iter().skip(1) {
                    self.type_expr(bound);
                }
                match node.named_child(0) {
                    Some(name) => {
                        let sym = self.sym(name);
                        self.ty(TypeNode::Infer(sym), at)
                    }
                    None => self.ty(TypeNode::Unknown, at),
                }
            }
            "this_type" | "this" => self.ty(TypeNode::This, at),
            "type_predicate" | "type_predicate_annotation" | "asserts" | "asserts_annotation" => {
                if let (Some(name), Some(ty)) = (
                    node.child_by_field_name("name"),
                    node.child_by_field_name("type"),
                ) {
                    let sym = self.sym(name);
                    let ty = self.type_expr(ty);
                    return self.ty(TypeNode::Is(sym, ty), at);
                }
                match node.named_child(0) {
                    Some(inner) if inner.kind().starts_with("type_predicate") => {
                        self.type_expr(inner)
                    }
                    _ => self.ty(TypeNode::Prim(Prim::Bool), at),
                }
            }
            "call_expression" | "member_expression" => {
                if node.kind() == "member_expression" {
                    return self.type_ref(node, Vec::new());
                }
                self.value(node);
                self.ty(TypeNode::Unknown, at)
            }
            _ => {
                for child in children(node) {
                    self.type_expr(child);
                }
                self.ty(TypeNode::Unknown, at)
            }
        }
    }

    fn mapped(&mut self, holder: Node, clause: Node, at: usize) -> TypeId {
        let outer = self.scope;
        self.push_scope(ScopeKind::Block, self.def, at);
        let name = clause
            .child_by_field_name("name")
            .map_or(0, |n| self.sym(n));
        let source = match clause.child_by_field_name("type") {
            Some(t) => self.type_expr(t),
            None => self.ty(TypeNode::Unknown, at),
        };
        let renamed = clause
            .child_by_field_name("alias")
            .map(|t| self.type_expr(t));
        let value = match holder.child_by_field_name("type") {
            Some(t) => self.type_expr(t),
            None => self.ty(TypeNode::Any, at),
        };
        self.scope = outer;
        self.ty(TypeNode::Mapped(name, source, value, renamed), at)
    }
}

fn plain_param(name: Option<Sym>) -> Param {
    Param {
        name,
        ty: None,
        default: None,
        rest: false,
        kwargs: false,
        optional: false,
        keyword_only: false,
    }
}

/// Does this statement always leave the block it is in?
fn leaves(node: Node) -> bool {
    match node.kind() {
        "return_statement" | "throw_statement" | "continue_statement" | "break_statement" => true,
        "statement_block" => children(node).last().is_some_and(|n| leaves(*n)),
        _ => false,
    }
}
