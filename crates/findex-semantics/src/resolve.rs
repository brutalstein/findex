//! From written names to links: what a call, a name, a base class or an import leads to.

use crate::infer::*;
use crate::ir::*;
use serde::Serialize;
use std::collections::HashSet;

/// Parts of an expression that are worked out one by one when the whole is too much at once.
const MAX_PARTS: usize = 24;
/// After this many tries in a row that did not help, a file's large questions are asked once only.
const MAX_FUTILE: u32 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    Call,
    Reference,
    Type,
    Base,
    Override,
    Import,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Bound to declarations of the project.
    Inferred,
    /// Bound to a variable, parameter or field that holds no single known function.
    Value,
    /// Leads outside the project: a package or the language's own library.
    External,
    /// Not known.
    Unresolved,
}

/// A declaration and where it stands.
#[derive(Clone, Debug, Serialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Place {
    pub path: String,
    pub name: String,
    pub kind: &'static str,
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Link {
    pub kind: LinkKind,
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub name: String,
    /// Innermost named definition around the place.
    pub from: Option<Place>,
    pub to: Vec<Place>,
    pub status: Status,
    /// `to` comes from a compiler's index that was imported for this source.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub compiled: bool,
    /// File of the variable the name leads to, when it leads to one.
    #[serde(skip)]
    pub variable: Option<FileId>,
}

struct Answer {
    targets: Vec<At>,
    status: Status,
    variable: Option<FileId>,
}

#[derive(Default)]
struct Found {
    targets: Vec<At>,
    covered: HashSet<At>,
    outside: bool,
    value: bool,
    variable: Option<FileId>,
}

impl Program {
    pub fn place(&self, at: At) -> Place {
        let file = &self.files[at.0 as usize];
        let def = &file.defs[at.1 as usize];
        let (line, column) = file.line_col(def.name_at);
        Place {
            path: file.path.to_string(),
            name: def
                .name
                .map(|n| self.names.text(n).to_string())
                .unwrap_or_default(),
            kind: match def.kind {
                DefKind::Function | DefKind::Signature => "function",
                DefKind::Method => "method",
                DefKind::Class => "class",
                DefKind::Interface => "interface",
                DefKind::Alias => "type",
                DefKind::Enum => "enum",
                DefKind::Namespace => "namespace",
            },
            line,
            column,
            end_line: file.line_col(def.end.saturating_sub(1).max(def.start)).0,
        }
    }

    /// Declarations behind a set of hits. A constant that holds a function stands for it; a parameter never does.
    fn targets(&mut self, hits: &[Hit], called: bool) -> Answer {
        let mut found = Found::default();
        self.follow(hits, called, 0, &mut found);
        found.targets.truncate(8);
        let status = if !found.targets.is_empty() {
            Status::Inferred
        } else if found.value {
            Status::Value
        } else if found.outside {
            Status::External
        } else {
            Status::Unresolved
        };
        Answer {
            targets: found.targets,
            status,
            variable: found.variable,
        }
    }

    pub(crate) fn leads_to(&mut self, hits: &[Hit]) -> Vec<At> {
        self.targets(hits, false).targets
    }

    fn follow(&mut self, hits: &[Hit], called: bool, depth: u32, found: &mut Found) {
        for hit in hits {
            let (file, value, fixed) = match &hit.slot {
                Slot::Def(at) if self.is_package_block(*at) => {
                    found.outside = true;
                    continue;
                }
                Slot::Def(at) => {
                    self.add_target(*at, found);
                    continue;
                }
                Slot::Outside | Slot::Type(Ty::Outside) => {
                    found.outside = true;
                    continue;
                }
                Slot::Module(file) | Slot::Var(file, ..) if self.is_lib(*file) => {
                    found.outside = true;
                    continue;
                }
                Slot::Type(Ty::Unknown) => continue,
                Slot::Var(file, var, at) => {
                    found.variable = found.variable.or(Some(*file));
                    let whole = var.path.is_empty() && var.from == From::Value;
                    // A variable that is assigned more than once stands for itself.
                    if !var.constant && hits.len() > 1 && !self.is_py(*file) {
                        found.value = true;
                        continue;
                    }
                    let fixed = if self.is_py(*file) {
                        let f = self.file(*file);
                        let alias = |v| !matches!(f.exprs[v as usize].kind, Expr::Call(..));
                        whole && hits.len() == 1 && var.ty.is_none() && var.value.is_some_and(alias)
                    } else {
                        var.from == From::Value && var.constant
                    };
                    // `const { a } = b`, `const a = b.c`: what the member or name leads to.
                    if fixed && depth < 4 && !self.is_py(*file) {
                        let source = self.source_of(*file, var);
                        if !source.is_empty() && !source.iter().any(|h| self.is_from_library(h)) {
                            let before = found.targets.len();
                            self.follow(&source, called, depth + 1, found);
                            if found.targets.len() > before {
                                continue;
                            }
                        }
                    }
                    // `Setting = Meta("Setting", (Setting,), {})`: rebuilt under its own name.
                    let mut fixed = fixed;
                    if self.is_py(*file) && whole && !fixed && hits.len() == 1 {
                        let ty = self.hit_type(hit);
                        let same = |d: At| {
                            let own = &self.files[*file as usize].source[*at as usize..];
                            let name = self.def(d).name.map(|n| self.text(n));
                            let rest = name.and_then(|n| own.strip_prefix(&*n));
                            let more = |c: char| c == '_' || c.is_alphanumeric();
                            rest.is_some_and(|r| !r.starts_with(more))
                        };
                        fixed = matches!(ty, Ty::Class(d, _) | Ty::Func(d, _) if same(d));
                    }
                    (*file, var.value.filter(|_| whole), fixed)
                }
                Slot::Value(file, value) => (*file, Some(*value), true),
                _ => {
                    found.value = true;
                    continue;
                }
            };
            if let Some(def) = value.and_then(|v| self.files[file as usize].literal(v)) {
                self.add_target((file, def), found);
                continue;
            }
            match self.hit_type(hit) {
                Ty::Func(at, _) | Ty::Class(at, _) if fixed && self.stands_for(at, called) => {
                    self.add_target(at, found);
                }
                Ty::Outside => found.outside = true,
                _ => found.value = true,
            }
        }
    }

    /// The declarations a constant takes its value from, when it only names them.
    fn source_of(&mut self, file: FileId, var: &Var) -> Vec<Hit> {
        let Some(value) = var.value else {
            return Vec::new();
        };
        match var.path[..] {
            [] => {
                let mut value = value;
                while let Expr::Cast(_, inner) | Expr::Same(inner) =
                    self.files[file as usize].exprs[value as usize].kind
                {
                    value = inner;
                }
                self.expr_hits(file, value)
            }
            [Step::Key(name)] => {
                let ty = self.expr_type(file, value);
                self.find(&ty, name)
            }
            _ => Vec::new(),
        }
    }

    /// Can a constant of this function type be answered with the function? One without a name only when it is called.
    fn stands_for(&self, at: At, called: bool) -> bool {
        let def = self.def(at);
        def.kind != DefKind::Signature && (def.name.is_some() || called && def.has_body)
    }

    fn add_target(&mut self, at: At, found: &mut Found) {
        if self.is_lib(at.0) {
            found.outside = true;
            return;
        }
        if found.covered.contains(&at) {
            return;
        }
        // Overloads are one function: the declaration with a body stands for them.
        let function = |k: DefKind| matches!(k, DefKind::Function | DefKind::Method);
        let mut chosen = at;
        if function(self.def(at).kind) {
            for other in self.def(at).also.clone() {
                let other = (at.0, other);
                let (a, b) = (self.def(other), self.def(chosen));
                if !function(a.kind) {
                    continue;
                }
                let better = a.has_body && !b.has_body
                    || self.is_py(at.0) && a.name_at > b.name_at && a.accessor == Accessor::None;
                found.covered.insert(other);
                if better {
                    chosen = other;
                }
            }
        }
        found.covered.insert(at);
        found.targets.push(chosen);
    }

    /// What one written name leads to. A question too large for its budget is asked again once its parts are known.
    fn answer(&mut self, file: FileId, site: &Site) -> Answer {
        let answer = self.attempt(file, site);
        let What::Expr(expr) = site.what else {
            return answer;
        };
        if !self.spent() || self.futile.get(&file).is_some_and(|n| *n >= MAX_FUTILE) {
            return answer;
        }
        let mut parts = Vec::new();
        self.parts(&self.file(file), expr, 0, &mut parts);
        if parts.len() < 2 {
            return answer;
        }
        for part in parts {
            self.begin();
            self.expr_type(file, part);
        }
        let again = self.attempt(file, site);
        // Untyped code of thousands of lines gains nothing from it.
        match self.spent() {
            true => *self.futile.entry(file).or_default() += 1,
            false => {
                self.futile.remove(&file);
            }
        }
        again
    }

    /// What an expression's type rests on, innermost first and itself last.
    fn parts(&self, f: &File, expr: ExprId, depth: usize, out: &mut Vec<ExprId>) {
        if out.len() >= MAX_PARTS || depth >= MAX_PARTS {
            return;
        }
        match &f.exprs[expr as usize].kind {
            Expr::Member(on, _) | Expr::Await(on) | Expr::Same(on) | Expr::Index(on, _) => {
                self.parts(f, *on, depth + 1, out);
            }
            Expr::Call(callee, args, ..) => {
                self.parts(f, *callee, depth + 1, out);
                for arg in args {
                    self.parts(f, arg.value, depth + 1, out);
                }
            }
            Expr::Name(name) => {
                let mut scope = Some(f.exprs[expr as usize].scope);
                while let Some(s) = scope.map(|s| &f.scopes[s as usize]) {
                    if let Some(bound) = s.names.get(name) {
                        for one in bound {
                            if let Bind::Var(Var { value: Some(v), .. }) = &one.kind {
                                if !out.contains(v) && *v != expr {
                                    self.parts(f, *v, depth + 1, out);
                                }
                            }
                        }
                        break;
                    }
                    scope = s.parent;
                }
            }
            _ => return,
        }
        if !out.contains(&expr) {
            out.push(expr);
        }
    }

    fn attempt(&mut self, file: FileId, site: &Site) -> Answer {
        self.begin();
        let hits = match site.what {
            What::Expr(expr) => self.expr_hits(file, expr),
            What::Type(ty) => self.type_hits(file, ty),
        };
        if hits.is_empty() {
            let mut status = Status::Unresolved;
            if let What::Expr(expr) = site.what {
                let f = self.file(file);
                if let Expr::Member(object, _) = f.exprs[expr as usize].kind {
                    // Primitives have no members of the project.
                    let ty = self.expr_type(file, object);
                    if matches!(ty, Ty::Prim(_) | Ty::Str(_) | Ty::Int(_)) {
                        status = Status::External;
                    }
                }
            }
            return Answer {
                targets: Vec::new(),
                status,
                variable: None,
            };
        }
        let called = matches!(site.role, Role::Call | Role::New | Role::Decorator);
        let mut answer = self.targets(&hits, called);
        if let (true, What::Expr(expr)) = (answer.targets.is_empty() && !called, site.what) {
            // `const A = …; type A = …`: one name for both.
            let f = self.file(file);
            let e = &f.exprs[expr as usize];
            if let (Expr::Name(name), Lang::Ts) = (&e.kind, f.lang) {
                let both = self.named(file, e.scope, *name, Space::Any, e.at, &mut HashSet::new());
                let types: Vec<Hit> = both
                    .into_iter()
                    .filter(|h| matches!(h.slot, Slot::Def(_)))
                    .collect();
                if !types.is_empty() {
                    answer = self.targets(&types, false);
                }
            }
        }
        answer
    }

    fn link(
        &self,
        kind: LinkKind,
        file: FileId,
        at: u32,
        name: Sym,
        from: Option<At>,
        answer: &Answer,
    ) -> Link {
        let f = &self.files[file as usize];
        let (line, column) = f.line_col(at);
        Link {
            kind,
            path: f.path.to_string(),
            line,
            column,
            name: self.names.text(name).to_string(),
            from: from.map(|d| self.place(d)),
            to: answer.targets.iter().map(|t| self.place(*t)).collect(),
            status: answer.status,
            compiled: false,
            variable: answer.variable,
        }
    }

    /// A compiler's answer, where one was imported, takes the place of an inferred one.
    fn confirm(&mut self, (mut link, mut to): (Link, Vec<At>)) -> (Link, Vec<At>) {
        if link.kind == LinkKind::Override {
            return (link, to);
        }
        let source = self.source.clone();
        let Some(places) = source.compiled(&link.path, link.line, link.column) else {
            return (link, to);
        };
        let found: Vec<At> = places
            .iter()
            .filter_map(|(path, line)| self.named_on(path, *line, &link.name))
            .collect();
        if !found.is_empty() {
            link.to = found.iter().map(|t| self.place(*t)).collect();
            link.status = Status::Inferred;
            link.compiled = true;
            to = found;
        }
        (link, to)
    }

    /// Every link of one file. `keep` decides from the written name which places are worth resolving.
    pub fn links(&mut self, path: &str, keep: &dyn Fn(&str) -> bool) -> Vec<Link> {
        let all = self.resolved(path, keep);
        all.into_iter().map(|(link, _)| link).collect()
    }

    /// What the given lines of several files (path, first and last line) use and replace, in order, until `steps` are
    /// spent on them. What is not reached is left out. Counting steps and not time gives the same answer on every machine.
    pub fn links_within(&mut self, places: &[(String, u32, u32)], steps: u64) -> Vec<Link> {
        self.patience = self.worked.saturating_add(steps);
        let mut out = Vec::new();
        for (path, first, last) in places {
            let all = self.linked(path, &|_| true, Some((*first, *last)));
            out.extend(all.into_iter().map(|(link, _)| link));
        }
        self.patience = u64::MAX;
        out
    }

    /// The same with the declarations themselves.
    pub(crate) fn resolved(
        &mut self,
        path: &str,
        keep: &dyn Fn(&str) -> bool,
    ) -> Vec<(Link, Vec<At>)> {
        self.linked(path, keep, None)
    }

    /// With `lines`, only the uses on them and the methods that start there: no imports and no bases.
    fn linked(
        &mut self,
        path: &str,
        keep: &dyn Fn(&str) -> bool,
        lines: Option<(u32, u32)>,
    ) -> Vec<(Link, Vec<At>)> {
        let Some(file) = self.load(path) else {
            return Vec::new();
        };
        let f = self.file(file);
        let mut out = Vec::new();
        for site in &f.sites {
            if !inside(lines, || f.line(site.at)) || !keep(&self.names.text(site.name)) {
                continue;
            }
            if self.worked >= self.patience {
                return out;
            }
            out.push(self.site_link(file, site));
        }
        for import in &f.imports {
            if lines.is_some() {
                break;
            }
            if !keep(&self.names.text(import.name)) && !keep(&self.names.text(import.local)) {
                continue;
            }
            self.begin();
            let hits = match self.module(file, import.module) {
                Slot::Module(target) => {
                    self.exported(target, import.name, Space::Any, &mut HashSet::new())
                }
                Slot::Folder(dir) => {
                    let dir = self.text(dir);
                    self.submodule(&dir, import.name)
                }
                Slot::Def(block) => {
                    let seen = &mut HashSet::new();
                    self.of_package(block, import.name, Space::Any, seen)
                }
                other => vec![self.plain(other)],
            };
            let answer = self.targets(&hits, false);
            let link = self.link(
                LinkKind::Import,
                file,
                import.at,
                if import.name == self.s.default {
                    import.local
                } else {
                    import.name
                },
                None,
                &answer,
            );
            out.push((link, answer.targets));
        }
        for id in 0..f.defs.len() as DefId {
            self.class_links((file, id), keep, lines, &mut out);
        }
        out.into_iter().map(|one| self.confirm(one)).collect()
    }

    /// What one written name leads to.
    fn site_link(&mut self, file: FileId, site: &Site) -> (Link, Vec<At>) {
        let answer = self.answer(file, site);
        let kind = match site.role {
            Role::Call | Role::New | Role::Decorator => LinkKind::Call,
            Role::Value | Role::Jsx => LinkKind::Reference,
            Role::Export => LinkKind::Import,
            Role::Type => LinkKind::Type,
        };
        let owner = site.owner.map(|d| (file, d));
        let link = self.link(kind, file, site.at, site.name, owner, &answer);
        (link, answer.targets)
    }

    /// The calls and values written inside a definition, without those of the methods and classes a class holds: creating
    /// an object runs its constructor and fields only. The flag tells whether all of them were looked at.
    pub(crate) fn uses_inside(&mut self, at: At) -> (Vec<(Link, Vec<At>)>, bool) {
        let f = self.file(at.0);
        let def = &f.defs[at.1 as usize];
        let spans: Vec<(u32, u32)> = def
            .also
            .iter()
            .chain([&at.1])
            .map(|d| (f.defs[*d as usize].start, f.defs[*d as usize].end))
            .collect();
        let class = def.kind == DefKind::Class;
        let holds = |d: &&Def| {
            class && d.parent == Some(at.1) && !d.name.is_some_and(|n| constructs(&self.text(n)))
        };
        let apart: Vec<(u32, u32)> = f
            .defs
            .iter()
            .filter(holds)
            .map(|d| (d.start, d.end))
            .collect();
        let within = |all: &[(u32, u32)], at: u32| all.iter().any(|(a, b)| *a <= at && at < *b);
        let mut out = Vec::new();
        for site in &f.sites {
            let asked = !matches!(site.role, Role::Type | Role::Export);
            if !asked || !within(&spans, site.at) || within(&apart, site.at) {
                continue;
            }
            if self.worked >= self.patience {
                return (out, false);
            }
            let found = self.site_link(at.0, site);
            out.push(self.confirm(found));
        }
        (out, true)
    }

    /// The bases a class names.
    pub(crate) fn bases_of(&mut self, class: At) -> Vec<(Link, Vec<At>)> {
        let mut out = Vec::new();
        self.base_links(class, &|_| true, &mut out);
        out.into_iter().map(|one| self.confirm(one)).collect()
    }

    fn base_links(
        &mut self,
        class: At,
        keep: &dyn Fn(&str) -> bool,
        out: &mut Vec<(Link, Vec<At>)>,
    ) {
        let f = self.file(class.0);
        for base in &f.defs[class.1 as usize].bases {
            if !keep(&self.names.text(base.name)) {
                continue;
            }
            self.begin();
            let hits = match (base.value, base.ty) {
                (Some(value), _) => self.expr_hits(class.0, value),
                (None, Some(ty)) => self.type_hits(class.0, ty),
                _ => Vec::new(),
            };
            let answer = self.targets(&hits, false);
            let kind = LinkKind::Base;
            let link = self.link(kind, class.0, base.at, base.name, Some(class), &answer);
            out.push((link, answer.targets));
        }
    }

    /// Bases of a class, and the methods of theirs that its own replace.
    fn class_links(
        &mut self,
        class: At,
        keep: &dyn Fn(&str) -> bool,
        lines: Option<(u32, u32)>,
        out: &mut Vec<(Link, Vec<At>)>,
    ) {
        let f = self.file(class.0);
        let def = &f.defs[class.1 as usize];
        if !matches!(def.kind, DefKind::Class | DefKind::Interface) || def.bases.is_empty() {
            return;
        }
        if lines.is_none() {
            self.base_links(class, keep, out);
        }
        for member in &def.members {
            let Some(name) = member.name else { continue };
            let method = match &member.kind {
                MemberKind::Def(d) => *d,
                MemberKind::Field(Var { value: Some(v), .. }) => match f.exprs[*v as usize].kind {
                    Expr::Def(d) => d,
                    _ => continue,
                },
                _ => continue,
            };
            let at = f.defs[method as usize].name_at;
            if !inside(lines, || f.line(at)) || self.worked >= self.patience {
                continue;
            }
            let text = self.names.text(name);
            if !keep(&text) || &*text == "constructor" || member.is_static && f.lang == Lang::Ts {
                continue;
            }
            self.begin();
            let targets = self.overridden(class, name);
            if targets.is_empty() {
                continue;
            }
            let answer = Answer {
                targets,
                status: Status::Inferred,
                variable: None,
            };
            let link = self.link(
                LinkKind::Override,
                class.0,
                at,
                name,
                Some((class.0, method)),
                &answer,
            );
            out.push((link, answer.targets));
        }
    }

    /// Nearest declarations of a method in each base and implemented interface.
    pub fn overridden(&mut self, class: At, name: Sym) -> Vec<At> {
        let mut out = Vec::new();
        for base in self.base_types(class, true) {
            for hit in self.find(&base, name) {
                if let Slot::Def(at) = hit.slot {
                    if !self.is_lib(at.0) {
                        out.push(at);
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        self.sort_by_place(&mut out);
        out
    }
}

impl Program {
    /// For measurements: the steps of inference taken since the start.
    pub fn spent_so_far(&self) -> u64 {
        self.worked
    }

    /// For diagnosis: what is known about the names written on a line.
    pub fn probe(&mut self, path: &str, line: u32) -> String {
        let Some(file) = self.load(path) else {
            return "no such file".to_owned();
        };
        let f = self.file(file);
        let mut out = String::new();
        for site in f.sites.iter().filter(|s| f.line(s.at) == line) {
            self.begin();
            out += &format!("{:?} {}", site.role, self.text(site.name));
            match site.what {
                What::Expr(expr) => {
                    let mut at = expr;
                    loop {
                        let ty = self.expr_type(file, at);
                        out += &format!("\n    {:?} : {}", kind_of(&f, at), self.show(&ty, 0));
                        match f.exprs[at as usize].kind {
                            Expr::Member(o, _)
                            | Expr::Call(o, ..)
                            | Expr::Index(o, _)
                            | Expr::Await(o)
                            | Expr::Same(o) => at = o,
                            _ => break,
                        }
                    }
                }
                What::Type(ty) => {
                    let ty = self.node_type(file, ty);
                    out += &format!(" : {}", self.show(&ty, 0));
                }
            }
            out += &format!("   [{} steps]\n", self.steps);
        }
        out
    }

    pub(crate) fn show(&self, ty: &Ty, depth: u32) -> String {
        if depth > 3 {
            return "…".to_owned();
        }
        let named = |at: &At| {
            if at.0 >= OUTSIDE - 1 {
                return "?".to_owned();
            }
            let name = self
                .def(*at)
                .name
                .map_or("<anonymous>".into(), |n| self.text(n));
            let f = &self.files[at.0 as usize];
            format!(
                "{name}@{}:{}",
                f.path.rsplit('/').next().unwrap_or_default(),
                f.line(self.def(*at).start)
            )
        };
        let env = |e: &Env| {
            if e.is_empty() {
                return String::new();
            }
            let parts: Vec<String> = e
                .iter()
                .take(5)
                .map(|(_, t)| self.show(t, depth + 1))
                .collect();
            format!("<{}>", parts.join(", "))
        };
        let list = |all: &[Ty], by: &str| {
            all.iter()
                .take(5)
                .map(|t| self.show(t, depth + 1))
                .collect::<Vec<_>>()
                .join(by)
        };
        match ty {
            Ty::Str(s) => format!("{:?}", self.text(*s)),
            Ty::Inst(at, e) => named(at) + &env(e),
            Ty::Class(at, e) => format!("class {}{}", named(at), env(e)),
            Ty::Func(at, e) => format!("fn {}{}", named(at), env(e)),
            Ty::Module(f) => format!("module {}", self.files[*f as usize].path),
            Ty::Obj(f, x, _) => format!(
                "{{object {}:{}}}",
                self.files[*f as usize].path,
                self.files[*f as usize].line(self.files[*f as usize].exprs[*x as usize].start)
            ),
            Ty::Union(all) => format!("({})", list(all, " | ")),
            Ty::Inter(all) => format!("({})", list(all, " & ")),
            Ty::Tuple(all) => format!("[{}]", list(all, ", ")),
            Ty::Rest(t) => format!("...{}", self.show(t, depth + 1)),
            Ty::Param((at, i)) if at.1 & TYPE_VAR == 0 => format!("param {}#{i}", named(at)),
            Ty::This(at) => format!("this {}", named(at)),
            Ty::Lazy(f, t, _) => format!(
                "lazy {}:{}",
                self.files[*f as usize].path,
                self.files[*f as usize].line(self.files[*f as usize].types[*t as usize].at)
            ),
            other => format!("{other:?}"),
        }
    }
}

fn kind_of(f: &File, expr: ExprId) -> &'static str {
    match f.exprs[expr as usize].kind {
        Expr::Name(_) => "name",
        Expr::Member(..) => "member",
        Expr::Call(..) => "call",
        Expr::Index(..) => "index",
        Expr::Await(_) => "await",
        _ => "other",
    }
}

/// Is this the name of what runs when an object is created?
pub(crate) fn constructs(name: &str) -> bool {
    matches!(name, "constructor" | "__init__" | "__new__")
}

fn inside(lines: Option<(u32, u32)>, line: impl Fn() -> u32) -> bool {
    lines.is_none_or(|(first, last)| (first..=last).contains(&line()))
}
