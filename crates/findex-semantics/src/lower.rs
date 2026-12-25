//! Shared parts of turning a syntax tree into the tree of `ir`.

use crate::ir::*;
use std::collections::HashMap;
use std::rc::Rc;
use tree_sitter::Node;

/// Nesting deeper than this is not read; generated code can nest without bound.
pub const MAX_DEPTH: u32 = 400;

pub struct Lower<'a> {
    pub names: &'a Names,
    pub source: &'a str,
    pub file: File,
    pub scope: ScopeId,
    /// Enclosing function, class or namespace.
    pub def: Option<DefId>,
    /// Innermost enclosing definition with a name.
    pub owner: Option<DefId>,
    pub this: This,
    pub depth: u32,
}

impl<'a> Lower<'a> {
    pub fn new(names: &'a Names, path: &str, source: &'a str, lang: Lang, library: bool) -> Self {
        let module = Scope {
            parent: None,
            kind: ScopeKind::Module,
            owner: None,
            names: HashMap::new(),
            guards: Vec::new(),
            start: 0,
        };
        Lower {
            names,
            source,
            file: File {
                path: path.into(),
                lang,
                library,
                is_js: [".js", ".jsx", ".mjs", ".cjs"]
                    .iter()
                    .any(|e| path.ends_with(e)),
                source: Rc::from(source),
                lines: line_starts(source),
                scopes: vec![module],
                defs: Vec::new(),
                exprs: Vec::new(),
                types: Vec::new(),
                sites: Vec::new(),
                imports: Vec::new(),
                ambient: Vec::new(),
                exports: HashMap::new(),
                stars: Vec::new(),
                export_equals: None,
                added: Vec::new(),
                has_errors: false,
            },
            scope: 0,
            def: None,
            owner: None,
            this: This::None,
            depth: 0,
        }
    }

    pub fn text(&self, node: Node) -> &'a str {
        &self.source[node.byte_range()]
    }

    pub fn sym(&self, node: Node) -> Sym {
        self.names.id(self.text(node))
    }

    pub fn push_scope(&mut self, kind: ScopeKind, owner: Option<DefId>, start: usize) -> ScopeId {
        self.file.scopes.push(Scope {
            parent: Some(self.scope),
            kind,
            owner,
            names: HashMap::new(),
            guards: Vec::new(),
            start: start as u32,
        });
        self.scope = self.file.scopes.len() as ScopeId - 1;
        self.scope
    }

    pub fn expr(&mut self, kind: Expr, at: usize, start: usize) -> ExprId {
        let path = match &kind {
            Expr::Name(name) => Some(*name),
            Expr::This => Some(self.names.id("this")),
            Expr::Member(object, name) => self.file.exprs[*object as usize].path.map(|base| {
                let joined = format!("{}.{}", self.names.text(base), self.names.text(*name));
                self.names.id(&joined)
            }),
            _ => None,
        };
        self.file.exprs.push(ExprNode {
            kind,
            at: at as u32,
            start: start as u32,
            scope: self.scope,
            path,
            context: Context::None,
        });
        self.file.exprs.len() as ExprId - 1
    }

    pub fn ty(&mut self, kind: TypeNode, at: usize) -> TypeId {
        self.file.types.push(TypeExpr {
            kind,
            at: at as u32,
            scope: self.scope,
        });
        self.file.types.len() as TypeId - 1
    }

    pub fn context(&mut self, expr: ExprId, context: Context) {
        self.file.exprs[expr as usize].context = context;
        if let Expr::Def(def) = self.file.exprs[expr as usize].kind {
            self.file.defs[def as usize].context = context;
        }
    }

    pub fn site(&mut self, at: usize, name: Sym, role: Role, what: What) {
        self.file.sites.push(Site {
            at: at as u32,
            name,
            role,
            what,
            owner: self.owner,
        });
    }

    pub fn new_def(
        &mut self,
        kind: DefKind,
        name: Option<Sym>,
        name_at: usize,
        node: Node,
    ) -> DefId {
        self.file.defs.push(Def {
            kind,
            name,
            name_at: name_at as u32,
            start: node.start_byte() as u32,
            end: node.end_byte() as u32,
            parent: self.def,
            this: self.this,
            outer: self.scope,
            scope: self.scope,
            params: Vec::new(),
            type_params: Vec::new(),
            ret: None,
            returns: Vec::new(),
            yields: Vec::new(),
            yields_from: Vec::new(),
            is_async: false,
            is_generator: false,
            is_static: false,
            is_class_method: false,
            is_abstract: false,
            has_body: false,
            is_arrow: false,
            accessor: Accessor::None,
            decorators: Vec::new(),
            bases: Vec::new(),
            members: Vec::new(),
            alias: None,
            also: Vec::new(),
            context: Context::None,
        });
        self.file.defs.len() as DefId - 1
    }

    pub fn d(&mut self, def: DefId) -> &mut Def {
        &mut self.file.defs[def as usize]
    }

    pub fn bind(&mut self, scope: ScopeId, name: Sym, kind: Bind, at: usize, end: usize) {
        let block = self.scope;
        self.file.scopes[scope as usize]
            .names
            .entry(name)
            .or_default()
            .push(Binding {
                kind,
                at: at as u32,
                block,
                end: end as u32,
            });
    }

    /// Innermost scope that is not a block: where Python and `var` put names.
    pub fn function_scope(&self) -> ScopeId {
        let mut at = self.scope;
        while self.file.scopes[at as usize].kind == ScopeKind::Block {
            match self.file.scopes[at as usize].parent {
                Some(parent) => at = parent,
                None => break,
            }
        }
        at
    }

    /// Joins declarations of one name: overloads, an interface beside a class, a namespace beside a function.
    pub fn join_overloads(&mut self) {
        let mut groups: Vec<Vec<DefId>> = Vec::new();
        for scope in &self.file.scopes {
            for bindings in scope.names.values() {
                let defs: Vec<DefId> = bindings
                    .iter()
                    .filter_map(|b| match b.kind {
                        Bind::Def(d) => Some(d),
                        _ => None,
                    })
                    .collect();
                if defs.len() > 1 {
                    groups.push(defs);
                }
            }
        }
        for def in &self.file.defs {
            let mut named: HashMap<(Sym, bool), Vec<DefId>> = HashMap::new();
            for member in &def.members {
                if let (Some(name), MemberKind::Def(d)) = (member.name, &member.kind) {
                    named.entry((name, member.is_static)).or_default().push(*d);
                }
            }
            groups.extend(named.into_values().filter(|g| g.len() > 1));
        }
        groups.sort();
        for group in groups {
            for one in &group {
                self.file.defs[*one as usize].also =
                    group.iter().copied().filter(|d| d != one).collect();
            }
        }
    }
}

/// Parts of a node without the comments that can stand anywhere, even in a field's place.
pub trait Parts<'t> {
    fn part(&self, field: &str) -> Option<Node<'t>>;
    fn inner(&self, index: usize) -> Option<Node<'t>>;
}

impl<'t> Parts<'t> for Node<'t> {
    fn part(&self, field: &str) -> Option<Node<'t>> {
        let first = self.child_by_field_name(field)?;
        if !first.is_extra() {
            return Some(first);
        }
        let mut cursor = self.walk();
        let found = self
            .children_by_field_name(field, &mut cursor)
            .find(|n| !n.is_extra());
        found
    }

    fn inner(&self, index: usize) -> Option<Node<'t>> {
        let mut cursor = self.walk();
        let found = self
            .named_children(&mut cursor)
            .filter(|n| !n.is_extra())
            .nth(index);
        found
    }
}

pub fn children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| !n.is_extra())
        .collect()
}

pub fn has_token(node: Node, token: &str) -> bool {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).any(|c| c.kind() == token);
    found
}

/// Lowering recurses with the syntax tree, so a file nested deeper than this is not read.
const MAX_NESTING: usize = 2_000;

pub(crate) fn is_shallow(tree: &tree_sitter::Tree) -> bool {
    let mut cursor = tree.walk();
    let mut depth = 0;
    loop {
        if cursor.goto_first_child() {
            depth += 1;
            if depth > MAX_NESTING {
                return false;
            }
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return true;
            }
            depth -= 1;
        }
    }
}
