//! Binds names and works out types, on demand and within a budget.
//!
//! Every answer comes from declarations and expressions that were read; a name alone never makes a link. Types are
//! computed once per expression without knowing type arguments (`Param` stands for them) and specialised afterwards.

use crate::ir::*;
use crate::project::{Module, Project, Source};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// A definition of a file.
pub type At = (FileId, DefId);
/// A type parameter: its definition and place. Python's `TypeVar`s use the file and position of the variable.
pub type Key = (At, u32);
pub type Env = Rc<Vec<(Key, Ty)>>;

/// Parameters without a written type stand for themselves from this place on.
pub(crate) const IMPLICIT: u32 = 1000;
pub(crate) const RECEIVER: Key = ((u32::MAX, u32::MAX), u32::MAX);
pub(crate) const TYPE_VAR: u32 = 0x8000_0000;
/// Marks a base class from outside the project.
pub(crate) const OUTSIDE: u32 = u32::MAX;
/// Deepest chain of questions one answer may need.
const MAX_ACTIVE: usize = 160;
/// Questions one site may ask before it is given up as unknown.
const MAX_STEPS: u32 = 60_000;
pub(crate) const MAX_UNION: usize = 24;
/// Parts of a type, counted as a tree. Shared parts make larger ones explode when they are compared or specialised.
const MAX_WEIGHT: u32 = 2_000;

// `Eq` lets shared parts be compared by address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ty {
    /// Nothing is known: a missing relationship stays missing.
    Unknown,
    /// Comes from a package outside the project.
    Outside,
    Prim(Prim),
    Str(Sym),
    Int(u32),
    Inst(At, Env),
    /// The class itself, or a namespace or enum as a value.
    Class(At, Env),
    Func(At, Env),
    Module(FileId),
    Folder(Sym),
    Obj(FileId, ExprId, Env),
    Union(Rc<Vec<Ty>>),
    Inter(Rc<Vec<Ty>>),
    Tuple(Rc<Vec<Ty>>),
    Rest(Rc<Ty>),
    Param(Key),
    /// `this` or `self` of a class, until the receiver is known.
    This(At),
    ThisClass(At),
    /// What `super` reads: the bases of a class.
    Super(At),
    /// A type expression that needs type arguments first.
    Lazy(FileId, TypeId, Env),
}

#[derive(Clone, Debug)]
pub enum Slot {
    Def(At),
    Var(FileId, Var, u32),
    Param(At, u32),
    TypeParam(At, u32),
    Value(FileId, ExprId),
    Module(FileId),
    Folder(Sym),
    Outside,
    Type(Ty),
}

/// A declaration that a name or member leads to, and what is known of the type parameters around it.
#[derive(Clone, Debug)]
pub struct Hit {
    pub slot: Slot,
    pub env: Env,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Space {
    Value,
    Type,
    Any,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Ask {
    Expr(FileId, ExprId),
    Raw(FileId, ExprId),
    Type(FileId, TypeId),
    Param(At, u32),
    Return(At),
    Context(FileId, ExprId),
    Linear(At),
    Alias(FileId, ExprId),
}

pub(crate) type Seen = HashSet<(FileId, Sym)>;
pub(crate) type Line = Rc<Vec<(At, Env)>>;

/// Parts of the analysis left out, to measure what each is worth. The product never does.
#[derive(Clone, Copy, Debug, Default)]
pub struct Without {
    /// Only imports, scopes, `this` and classes named outright; nothing that needs the type of a value.
    pub types: bool,
    /// The declarations of the languages' own libraries.
    pub library: bool,
    /// Conditions such as `instanceof` and `isinstance`.
    pub narrowing: bool,
}

pub struct Program {
    pub(crate) without: Without,
    pub source: Rc<dyn Source>,
    pub project: Project,
    pub names: Names,
    pub files: Vec<Rc<File>>,
    by_path: HashMap<String, Option<FileId>>,
    /// Lowered files of earlier sources, by path, with the version they were read at.
    kept: HashMap<String, (String, Option<Rc<File>>)>,
    /// Python's library modules by name.
    library: HashMap<String, FileId>,
    pub(crate) builtins: FileId,
    pub(crate) script: FileId,
    memo: HashMap<Ask, Ty>,
    linear: HashMap<At, Line>,
    pub(crate) active: HashMap<Ask, usize>,
    pub(crate) low: usize,
    pub(crate) steps: u32,
    /// Steps of all finished questions, and where `links_within` stops asking.
    pub(crate) worked: u64,
    pub(crate) patience: u64,
    /// Conditional and mapped types being worked out.
    pub(crate) forcing: Vec<(FileId, TypeId)>,
    /// Sites whose budget ran out.
    pub exhausted: u32,
    /// Tries in a row, by file, that did not help a question whose budget ran out.
    pub(crate) futile: HashMap<FileId, u32>,
    pub(crate) empty: Env,
    pub(crate) ambient: crate::ambient::Ambient,
    pub(crate) s: Common,
}

pub(crate) struct Common {
    pub default: Sym,
    pub prototype: Sym,
    pub iterator: Sym,
    pub async_iterator: Sym,
    pub index: Sym,
    pub call: Sym,
    pub this: Sym,
}

pub(crate) fn union_of(parts: Vec<Ty>) -> Ty {
    let mut out: Vec<Ty> = Vec::new();
    let mut outside = false;
    for part in parts {
        match part {
            Ty::Union(inner) => {
                for one in inner.iter() {
                    if !out.contains(one) {
                        out.push(one.clone());
                    }
                }
            }
            Ty::Unknown => {}
            Ty::Outside => outside = true,
            other => {
                if !out.contains(&other) {
                    out.push(other);
                }
            }
        }
    }
    out.truncate(MAX_UNION);
    if outside
        && out
            .iter()
            .all(|t| matches!(t, Ty::Prim(Prim::Null | Prim::Void)))
    {
        return Ty::Outside;
    }
    match out.len() {
        0 => Ty::Unknown,
        1 => out.remove(0),
        _ => Ty::Union(Rc::new(out)),
    }
}

/// `A & B & C` as one list, however it is nested.
pub(crate) fn inter_of(parts: Vec<Ty>) -> Ty {
    let mut out: Vec<Ty> = Vec::with_capacity(parts.len());
    for part in parts {
        match part {
            Ty::Inter(inner) => out.extend(inner.iter().cloned()),
            other => out.push(other),
        }
    }
    // `K & string` where K is one word stays that word.
    if let Some(word) = out.iter().find(|t| matches!(t, Ty::Str(_) | Ty::Int(_))) {
        return word.clone();
    }
    Ty::Inter(Rc::new(out))
}

/// Counts the parts of a type until `left` runs out.
fn weigh(ty: &Ty, left: &mut u32) {
    if *left == 0 {
        return;
    }
    *left -= 1;
    match ty {
        Ty::Inst(_, env)
        | Ty::Class(_, env)
        | Ty::Func(_, env)
        | Ty::Obj(_, _, env)
        | Ty::Lazy(_, _, env) => {
            env.iter().for_each(|(_, t)| weigh(t, left));
        }
        Ty::Union(all) | Ty::Inter(all) | Ty::Tuple(all) => all.iter().for_each(|t| weigh(t, left)),
        Ty::Rest(inner) => weigh(inner, left),
        _ => {}
    }
}

/// Can type arguments still change this type?
pub(crate) fn open(ty: &Ty, depth: u32) -> bool {
    if depth > 6 {
        return true;
    }
    match ty {
        Ty::Param(_)
        | Ty::This(_)
        | Ty::ThisClass(_)
        | Ty::Lazy(..)
        | Ty::Func(..)
        | Ty::Obj(..) => true,
        Ty::Inst(_, env) | Ty::Class(_, env) => env.iter().any(|(_, t)| open(t, depth + 1)),
        Ty::Union(all) | Ty::Inter(all) | Ty::Tuple(all) => all.iter().any(|t| open(t, depth + 1)),
        Ty::Rest(inner) => open(inner, depth + 1),
        _ => false,
    }
}

pub(crate) fn collect_params(ty: &Ty, out: &mut Vec<Key>, depth: u32) {
    if depth > 5 {
        return;
    }
    match ty {
        Ty::Param(key) => {
            if !out.contains(key) {
                out.push(*key);
            }
        }
        Ty::Inst(_, env) | Ty::Class(_, env) => {
            for (_, ty) in env.iter() {
                collect_params(ty, out, depth + 1);
            }
        }
        Ty::Union(all) | Ty::Inter(all) | Ty::Tuple(all) => {
            for ty in all.iter() {
                collect_params(ty, out, depth + 1);
            }
        }
        Ty::Rest(inner) => collect_params(inner, out, depth + 1),
        _ => {}
    }
}

impl Program {
    pub fn new(source: Rc<dyn Source>) -> Self {
        Self::reduced(source, Without::default())
    }

    pub fn reduced(source: Rc<dyn Source>, without: Without) -> Self {
        let names = Names::default();
        let s = Common {
            default: names.id("default"),
            prototype: names.id("prototype"),
            iterator: names.id("[Symbol.iterator]"),
            async_iterator: names.id("[Symbol.asyncIterator]"),
            index: names.id("__getitem__"),
            call: names.id("__call__"),
            this: names.id("this"),
        };
        let mut program = Program {
            project: Project::new(&*source),
            source,
            names,
            files: Vec::new(),
            by_path: HashMap::new(),
            kept: HashMap::new(),
            library: HashMap::new(),
            without,
            builtins: 0,
            script: 0,
            memo: HashMap::new(),
            linear: HashMap::new(),
            active: HashMap::new(),
            low: usize::MAX,
            steps: 0,
            worked: 0,
            patience: u64::MAX,
            forcing: Vec::new(),
            exhausted: 0,
            futile: HashMap::new(),
            empty: Rc::new(Vec::new()),
            ambient: Default::default(),
            s,
        };
        let text = |all: &'static str| if without.library { "" } else { all };
        program.script = program.add_library(
            "<library>/script.d.ts",
            text(include_str!("library/script.d.ts")),
        );
        program.builtins = program.add_library(
            "<library>/builtins.pyi",
            text(include_str!("library/builtins.pyi")),
        );
        for part in text(include_str!("library/modules.pyi"))
            .split("#: ")
            .skip(1)
        {
            let (head, body) = part.split_once('\n').unwrap_or((part, ""));
            let first = head.split_whitespace().next().unwrap_or("module");
            let id = program.add_library(&format!("<library>/{first}.pyi"), body);
            for name in head.split_whitespace() {
                program.library.insert(name.to_owned(), id);
            }
        }
        program
    }

    fn add_library(&mut self, path: &str, text: &str) -> FileId {
        let made = if path.ends_with(".pyi") {
            crate::python::lower(&self.names, path, text, true)
        } else {
            crate::typescript::lower(&self.names, path, text, true)
        };
        if let Some(file) = made {
            self.files.push(Rc::new(file));
        }
        self.files.len().saturating_sub(1) as FileId
    }

    /// A program for a changed project. Files whose version is the same are not read again; every answer is.
    pub fn renew(mut self, source: Rc<dyn Source>) -> Self {
        let own = self
            .library
            .values()
            .copied()
            .max()
            .unwrap_or(self.builtins) as usize
            + 1;
        for (path, id) in std::mem::take(&mut self.by_path) {
            // What could not be read before may be readable now.
            let file = id.map(|id| self.files[id as usize].clone());
            if let (Some(version), Some(_)) = (self.source.version(&path), &file) {
                self.kept.insert(path, (version, file));
            }
        }
        self.kept
            .retain(|path, (version, _)| source.version(path).as_ref() == Some(version));
        self.files.truncate(own);
        self.project = Project::new(&*source);
        self.source = source;
        self.ambient = Default::default();
        self.forget();
        self
    }

    /// Bytes of source held in lowered form.
    pub fn held(&self) -> usize {
        let kept = self.kept.values().filter_map(|(_, f)| f.as_ref());
        self.files.iter().chain(kept).map(|f| f.source.len()).sum()
    }

    /// Reads and lowers a file of the project once.
    pub fn load(&mut self, path: &str) -> Option<FileId> {
        if let Some(found) = self.by_path.get(path) {
            return *found;
        }
        let version = self.source.version(path);
        let known = self.kept.remove(path);
        let made = match known.filter(|(old, _)| version.as_ref() == Some(old)) {
            Some((_, file)) => file,
            None => self.source.read(path).and_then(|text| {
                let lowered = if path.ends_with(".py") || path.ends_with(".pyi") {
                    crate::python::lower(&self.names, path, &text, false)
                } else {
                    crate::typescript::lower(&self.names, path, &text, false)
                };
                lowered.map(Rc::new)
            }),
        };
        let id = made.map(|file| {
            self.files.push(file);
            self.files.len() as FileId - 1
        });
        self.by_path.insert(path.to_owned(), id);
        if id.is_some_and(|id| !self.is_py(id)) {
            self.scan_ambient();
        }
        id
    }

    /// Drops answers that were given before all declarations were known.
    pub(crate) fn forget(&mut self) {
        self.futile.clear();
        self.memo.clear();
        self.linear.clear();
        self.steps = 0;
    }

    pub fn file(&self, id: FileId) -> Rc<File> {
        self.files[id as usize].clone()
    }

    pub fn def(&self, at: At) -> &Def {
        &self.files[at.0 as usize].defs[at.1 as usize]
    }

    pub(crate) fn text(&self, sym: Sym) -> Rc<str> {
        self.names.text(sym)
    }

    pub(crate) fn is_py(&self, file: FileId) -> bool {
        self.files[file as usize].lang == Lang::Py
    }

    pub(crate) fn is_lib(&self, file: FileId) -> bool {
        file < OUTSIDE - 1 && self.files[file as usize].library
    }

    /// Starts a new question with a fresh budget.
    pub fn begin(&mut self) {
        if self.steps >= MAX_STEPS {
            self.exhausted += 1;
        }
        self.worked += u64::from(self.steps);
        self.steps = 0;
        self.active.clear();
        self.forcing.clear();
        self.low = usize::MAX;
    }

    /// The last question ran out of budget.
    pub(crate) fn spent(&self) -> bool {
        self.steps >= MAX_STEPS
    }

    /// Counts work; `false` once the budget is gone.
    pub(crate) fn step(&mut self, cost: u32) -> bool {
        self.steps = self.steps.saturating_add(cost);
        if self.steps >= MAX_STEPS || self.active.len() >= MAX_ACTIVE {
            self.low = 0;
            return false;
        }
        true
    }

    /// Answers once per question. A question that needs its own answer gets `Unknown`, and what rests on that is not kept.
    pub(crate) fn ask(&mut self, key: Ask, work: impl FnOnce(&mut Self) -> Ty) -> Ty {
        if let Some(found) = self.memo.get(&key) {
            return found.clone();
        }
        if let Some(depth) = self.active.get(&key) {
            self.low = self.low.min(*depth);
            return Ty::Unknown;
        }
        let depth = self.active.len();
        if !self.step(1) {
            return Ty::Unknown;
        }
        self.active.insert(key, depth);
        let before = std::mem::replace(&mut self.low, usize::MAX);
        let found = work(self);
        self.active.remove(&key);
        if self.low >= depth && self.steps < MAX_STEPS {
            self.memo.insert(key, found.clone());
            self.low = before;
        } else {
            self.low = self.low.min(before);
        }
        found
    }

    /// A class and all it inherits from, in the order members are looked up. `OUTSIDE` marks a base that is not known.
    pub fn linear(&mut self, at: At) -> Line {
        if let Some(found) = self.linear.get(&at) {
            return found.clone();
        }
        let key = Ask::Linear(at);
        if self.active.contains_key(&key) || self.active.len() >= MAX_ACTIVE {
            self.low = 0;
            return Rc::new(vec![(at, self.empty.clone())]);
        }
        let depth = self.active.len();
        self.active.insert(key, depth);
        let before = std::mem::replace(&mut self.low, usize::MAX);
        let found = Rc::new(self.linear_of(at));
        self.active.remove(&key);
        if self.low >= depth {
            self.linear.insert(at, found.clone());
            self.low = before;
        } else {
            self.low = self.low.min(before);
        }
        found
    }

    // ------------------------------------------------------------ modules

    pub fn module(&mut self, file: FileId, name: Sym) -> Slot {
        let (path, text) = (self.files[file as usize].path.clone(), self.text(name));
        if self.is_lib(file) {
            return match self.library.get(&*text) {
                Some(found) => Slot::Module(*found),
                None if &*text == "builtins" => Slot::Module(self.builtins),
                None => Slot::Outside,
            };
        }
        let f = &self.files[file as usize];
        let required = f.is_js
            && f.exports.is_empty()
            && !path.ends_with(".mjs")
            && f.source.contains("require(");
        match self.project.resolve(&path, &text, required) {
            Module::File(found) => self.load(&found).map_or(Slot::Outside, Slot::Module),
            Module::Folder(dir) => Slot::Folder(self.names.id(&dir)),
            Module::External => match self.library.get(&*text) {
                Some(found) if self.is_py(file) => Slot::Module(*found),
                _ => self.package_block(name).map_or(Slot::Outside, Slot::Def),
            },
            Module::Missing => Slot::Type(Ty::Unknown),
        }
    }

    pub(crate) fn plain(&self, slot: Slot) -> Hit {
        Hit {
            slot,
            env: self.empty.clone(),
        }
    }

    /// Does `from file import *` bring the name along? A list in `__all__` decides, otherwise a leading underscore.
    fn hands_out(&self, file: FileId, name: Sym) -> bool {
        let f = &self.files[file as usize];
        if f.lang != Lang::Py || f.library {
            return true;
        }
        let listed = f.scopes[0].names.get(&self.names.id("__all__"));
        let Some(listed) = listed else {
            return !self.text(name).starts_with('_');
        };
        // `__all__ += more` and the like: the list is not all there is.
        let [Binding {
            kind: Bind::Var(Var {
                value: Some(all), ..
            }),
            ..
        }] = &listed[..]
        else {
            return true;
        };
        let Expr::List(items, _) = &f.exprs[*all as usize].kind else {
            return true;
        };
        let is = |e: &ExprId| match f.exprs[*e as usize].kind {
            Expr::Str(text) => Some(text == name),
            _ => None,
        };
        let found: Vec<Option<bool>> = items.iter().map(is).collect();
        found.contains(&Some(true))
            || found.contains(&None)
            || f.source.matches("__all__").count() > 1
    }

    fn through_stars(
        &mut self,
        file: FileId,
        name: Sym,
        space: Space,
        seen: &mut Seen,
    ) -> Vec<Hit> {
        let f = self.file(file);
        let mut outside = false;
        for star in f.stars.iter().rev() {
            match self.module(file, *star) {
                Slot::Module(target) if self.hands_out(target, name) => {
                    let found = self.exported(target, name, space, seen);
                    if !found.is_empty() {
                        return found;
                    }
                }
                Slot::Outside | Slot::Def(_) => outside = true,
                _ => {}
            }
        }
        if outside {
            vec![self.plain(Slot::Outside)]
        } else {
            Vec::new()
        }
    }

    /// What a module offers under a name.
    pub(crate) fn exported(
        &mut self,
        file: FileId,
        name: Sym,
        space: Space,
        seen: &mut Seen,
    ) -> Vec<Hit> {
        if !seen.insert((file, name)) || seen.len() > 400 {
            return Vec::new();
        }
        let f = self.file(file);
        if f.lang == Lang::Py {
            if f.scopes[0].names.contains_key(&name) {
                let found = self.bound(file, 0, name, space, (u32::MAX, 0), seen);
                if !found.is_empty() {
                    return found;
                }
            }
            if !f.library {
                let dir = f
                    .path
                    .strip_suffix("__init__.py")
                    .or_else(|| f.path.strip_suffix("__init__.pyi"));
                if let Some(dir) = dir {
                    let found = self.submodule(dir.trim_end_matches('/'), name);
                    if !found.is_empty() {
                        return found;
                    }
                }
            }
            let found = self.through_stars(file, name, space, seen);
            if found.is_empty() {
                // A stub that leaves the name out: the module beside it.
                if let Some(real) = f.path.strip_suffix('i').filter(|p| self.project.has(p)) {
                    if let Some(real) = self.load(real) {
                        return self.exported(real, name, space, seen);
                    }
                }
            }
            return found;
        }
        let mut found = Vec::new();
        for export in f.exports.get(&name).cloned().unwrap_or_default() {
            match export {
                Export::Local(local) => {
                    found.extend(self.bound(file, 0, local, space, (u32::MAX, 0), seen))
                }
                Export::From(module, from) => match self.module(file, module) {
                    Slot::Module(target) => found.extend(self.exported(target, from, space, seen)),
                    Slot::Def(block) => found.extend(self.of_package(block, from, space, seen)),
                    other => found.push(self.plain(other)),
                },
                Export::Namespace(module) => {
                    let slot = self.module(file, module);
                    found.push(self.plain(slot));
                }
                Export::Value(value) => {
                    let e = &f.exprs[value as usize];
                    let named = match e.kind {
                        Expr::Name(local) => self.named(file, e.scope, local, space, e.at, seen),
                        Expr::Def(def) => vec![self.plain(Slot::Def((file, def)))],
                        _ => Vec::new(),
                    };
                    if named.is_empty() {
                        found.push(self.plain(Slot::Value(file, value)));
                    } else {
                        found.extend(named);
                    }
                }
            }
        }
        if !found.is_empty() {
            return found;
        }
        if let Some(value) = f.export_equals {
            if name == self.s.default {
                return vec![self.plain(Slot::Value(file, value))];
            }
            let ty = self.expr_type(file, value);
            let members = self.find(&ty, name);
            if members.iter().any(|h| !self.is_from_library(h)) {
                return members;
            }
        }
        // `exports.a = v`, `module.exports.a = v`
        for added in f.added.iter().rev() {
            if added.name != name || added.prototype {
                continue;
            }
            let path = f.exprs[added.object as usize].path.map(|p| self.text(p));
            if matches!(path.as_deref(), Some("exports" | "module.exports")) {
                return vec![self.plain(value_slot(&f, file, added.value))];
            }
        }
        let found = self.added_export(file, name, space, seen);
        if !found.is_empty() {
            return found;
        }
        if name != self.s.default {
            return self.through_stars(file, name, space, seen);
        }
        if f.is_js && f.exports.is_empty() {
            return vec![self.plain(Slot::Module(file))];
        }
        Vec::new()
    }

    pub(crate) fn is_from_library(&self, hit: &Hit) -> bool {
        match &hit.slot {
            Slot::Def(at) => self.is_lib(at.0),
            Slot::Var(file, ..) => self.is_lib(*file),
            _ => false,
        }
    }

    pub(crate) fn submodule(&mut self, dir: &str, name: Sym) -> Vec<Hit> {
        let base = format!("{dir}/{}", self.text(name));
        match self.project.python_at(base.trim_start_matches('/')) {
            Some(Module::File(path)) => match self.load(&path) {
                Some(id) => vec![self.plain(Slot::Module(id))],
                None => Vec::new(),
            },
            Some(Module::Folder(dir)) => {
                let dir = self.names.id(&dir);
                vec![self.plain(Slot::Folder(dir))]
            }
            _ => Vec::new(),
        }
    }

    // ------------------------------------------------------------ names

    /// A name as code at `at` in `scope` reads it.
    pub(crate) fn named(
        &mut self,
        file: FileId,
        scope: ScopeId,
        name: Sym,
        space: Space,
        at: u32,
        seen: &mut Seen,
    ) -> Vec<Hit> {
        let f = self.file(file);
        let python = f.lang == Lang::Py;
        let mut here = Some(scope);
        let mut own_function = true;
        let mut later = Vec::new();
        while let Some(s) = here {
            let one = &f.scopes[s as usize];
            // A class body's names are not seen from its methods.
            let hidden = python && one.kind == ScopeKind::Class && !own_function;
            if !hidden && one.names.contains_key(&name) {
                // A name read inside another function sees what the variable ends up as.
                let when = if python && !own_function {
                    u32::MAX
                } else {
                    at
                };
                let found = self.bound(file, s, name, space, (when, scope), seen);
                // In a class or module, a name read before it is bound comes from further out.
                let early = python
                    && matches!(one.kind, ScopeKind::Class | ScopeKind::Module)
                    && one.names[&name].iter().all(|b| b.end > when);
                if early {
                    later = found;
                } else if !found.is_empty() {
                    return found;
                }
            }
            if one.kind != ScopeKind::Block {
                own_function = false;
            }
            here = one.parent;
        }
        if python {
            let found = self.through_stars(file, name, space, seen);
            if !found.is_empty() {
                return found;
            }
        }
        if !python && !f.library {
            let found = self.global(file, name, space, seen);
            if !found.is_empty() {
                return found;
            }
        }
        let library = if python { self.builtins } else { self.script };
        if file != library
            && self.files[library as usize].scopes[0]
                .names
                .contains_key(&name)
        {
            return self.bound(library, 0, name, space, (u32::MAX, 0), seen);
        }
        later
    }

    /// Bindings of a name in one scope that can hold at a place, with imports followed.
    pub(crate) fn bound(
        &mut self,
        file: FileId,
        scope: ScopeId,
        name: Sym,
        space: Space,
        (at, from): (u32, ScopeId),
        seen: &mut Seen,
    ) -> Vec<Hit> {
        let f = self.file(file);
        let Some(all) = f.scopes[scope as usize].names.get(&name) else {
            return Vec::new();
        };
        let python = f.lang == Lang::Py;
        let picked: Vec<&Binding> = if python {
            reaching(&f, all, at, from)
        } else {
            all.iter().collect()
        };
        let mut out = Vec::new();
        for binding in picked {
            let slot = match &binding.kind {
                Bind::Def(def) => {
                    use DefKind::*;
                    let kind = f.defs[*def as usize].kind;
                    let fits = python
                        || match space {
                            Space::Any => true,
                            Space::Value => !matches!(kind, Interface | Alias),
                            Space::Type => {
                                matches!(kind, Class | Interface | Alias | Enum | Namespace)
                            }
                        };
                    if !fits {
                        continue;
                    }
                    Slot::Def((file, *def))
                }
                Bind::Import(module, None, whole) => {
                    if python && !whole {
                        // `import a.b` binds `a`.
                        let text = self.text(*module);
                        let first = self.names.id(text.split('.').next().unwrap_or_default());
                        self.module(file, first)
                    } else {
                        match self.module(file, *module) {
                            Slot::Module(target) if *whole => {
                                match self.files[target as usize].export_equals {
                                    Some(value) => Slot::Value(target, value),
                                    None => Slot::Module(target),
                                }
                            }
                            slot => slot,
                        }
                    }
                }
                Bind::Import(module, Some(name), _) => {
                    match self.module(file, *module) {
                        Slot::Module(target) => {
                            let mut found = self.exported(target, *name, space, seen);
                            if found.is_empty() && python && target == file {
                                let dir = crate::project::dir_of(&f.path).to_owned();
                                found = self.submodule(&dir, *name);
                            }
                            out.extend(found);
                        }
                        Slot::Folder(dir) => {
                            let dir = self.text(dir);
                            out.extend(self.submodule(&dir, *name));
                        }
                        Slot::Def(block) => {
                            out.extend(self.of_package(block, *name, space, seen));
                        }
                        other => out.push(self.plain(other)),
                    }
                    continue;
                }
                Bind::Var(var) if python || space != Space::Type => {
                    Slot::Var(file, var.clone(), binding.at)
                }
                Bind::Param(def, index) if python || space != Space::Type => {
                    Slot::Param((file, *def), *index)
                }
                Bind::TypeParam(def, index) if python || space != Space::Value => {
                    Slot::TypeParam((file, *def), *index)
                }
                _ => continue,
            };
            out.push(self.plain(slot));
        }
        out
    }

    /// The type a set of declarations gives. Overloads count once.
    pub(crate) fn hits_type(&mut self, hits: &[Hit]) -> Ty {
        let mut parts = Vec::new();
        let mut covered: HashSet<At> = HashSet::new();
        for hit in hits.iter().take(MAX_UNION) {
            if let Slot::Def(at) = hit.slot {
                if covered.contains(&at) {
                    continue;
                }
                covered.extend(self.def(at).also.iter().map(|d| (at.0, *d)));
            }
            parts.push(self.hit_type(hit));
        }
        union_of(parts)
    }

    pub(crate) fn hit_type(&mut self, hit: &Hit) -> Ty {
        let ty = match &hit.slot {
            Slot::Def(at) => self.def_type(*at),
            Slot::Var(file, var, at) => {
                if self.is_type_var(*file, var) {
                    return Ty::Param(((*file, TYPE_VAR | *at), 0));
                }
                self.var_type(*file, var)
            }
            Slot::Param(at, index) => self.param_type(*at, *index),
            Slot::TypeParam(at, index) => Ty::Param((*at, *index)),
            Slot::Value(file, value) => self.expr_type(*file, *value),
            Slot::Module(file) => Ty::Module(*file),
            Slot::Folder(dir) => Ty::Folder(*dir),
            Slot::Outside => Ty::Outside,
            Slot::Type(ty) => ty.clone(),
        };
        self.subst(&ty, &hit.env, 0)
    }

    pub(crate) fn member_type(&mut self, ty: &Ty, name: Sym) -> Ty {
        let hits = self.find(ty, name);
        self.hits_type(&hits)
    }

    pub(crate) fn last_name(&self, f: &File, expr: ExprId) -> Option<Rc<str>> {
        match f.exprs[expr as usize].kind {
            Expr::Name(name) | Expr::Member(_, name) => Some(self.text(name)),
            _ => None,
        }
    }

    pub(crate) fn is_type_var(&self, file: FileId, var: &Var) -> bool {
        let f = &self.files[file as usize];
        if f.lang != Lang::Py {
            return false;
        }
        let Some(Expr::Call(callee, ..)) = var.value.map(|v| &f.exprs[v as usize].kind) else {
            return false;
        };
        matches!(
            self.last_name(f, *callee).as_deref(),
            Some("TypeVar" | "ParamSpec" | "TypeVarTuple")
        )
    }

    /// The type of a definition's name used as a value.
    fn def_type(&mut self, at: At) -> Ty {
        let def = self.def(at);
        match def.kind {
            DefKind::Function | DefKind::Method | DefKind::Signature => {
                if def.accessor != Accessor::None {
                    let getter = std::iter::once(at.1)
                        .chain(def.also.iter().copied())
                        .find(|d| self.def((at.0, *d)).accessor == Accessor::Get);
                    return match getter {
                        Some(getter) => self.return_type((at.0, getter)),
                        None => Ty::Unknown,
                    };
                }
                self.decorated(at)
            }
            _ => Ty::Class(at, self.empty.clone()),
        }
    }

    /// A decorator with a declared result replaces the function; one without is taken to keep it.
    fn decorated(&mut self, at: At) -> Ty {
        let mut ty = Ty::Func(at, self.empty.clone());
        let f = self.file(at.0);
        if f.lang != Lang::Py {
            return ty;
        }
        for decorator in f.defs[at.1 as usize].decorators.iter().rev() {
            let with = self.expr_type(at.0, *decorator);
            let next = match &with {
                Ty::Func(d, env) => {
                    let unwritten =
                        self.def(*d).ret.is_none() && self.def(*d).kind != DefKind::Signature;
                    if self.is_lib(d.0) || unwritten {
                        continue;
                    }
                    let ret = self.return_type(*d);
                    let first = self.param_type(*d, 0);
                    let first = self.subst(&first, env, 0);
                    let mut bindings = Vec::new();
                    self.unify(&first, &ty, &mut bindings, 0);
                    let ret = self.subst(&ret, env, 0);
                    self.subst(&ret, &Rc::new(bindings), 0)
                }
                Ty::Class(d, _) if !self.is_lib(d.0) => Ty::Inst(*d, self.empty.clone()),
                Ty::Inst(d, _) if !self.is_lib(d.0) => self.called_member(&with, self.s.call),
                _ => continue,
            };
            if !matches!(next, Ty::Unknown | Ty::Outside | Ty::Param(_)) {
                ty = next;
            }
        }
        ty
    }

    fn var_type(&mut self, file: FileId, var: &Var) -> Ty {
        let lang = self.files[file as usize].lang;
        let mut ty = match (var.ty, var.value) {
            (Some(ty), Some(value)) if lang == Lang::Py => {
                // Python reads a declared variable as what was last assigned, when that is more exact.
                let declared = self.node_type(file, ty);
                let given = self.expr_type(file, value);
                let sharper = match (&given, &declared) {
                    (Ty::Inst(d, _), Ty::Inst(b, _)) => !self.is_lib(d.0) && d != b,
                    _ => declared == Ty::Unknown,
                };
                if sharper {
                    given
                } else {
                    declared
                }
            }
            (Some(ty), _) => self.node_type(file, ty),
            (None, Some(value)) => self.expr_type(file, value),
            (None, None) => Ty::Unknown,
        };
        ty = match var.from {
            From::Value => ty,
            From::Items => self.items(&ty, false),
            From::AsyncItems => self.items(&ty, true),
            From::Keys => Ty::Prim(Prim::Str),
            From::Enter => self.called_member(&ty, self.names.id("__enter__")),
            From::AsyncEnter => {
                let entered = self.called_member(&ty, self.names.id("__aenter__"));
                self.awaited(&entered, 0)
            }
            From::Caught => self.instance_of(&ty),
        };
        for step in &var.path {
            ty = match step {
                Step::Key(name) => self.member_type(&ty, *name),
                Step::At(index) => self.element(&ty, *index),
                Step::Rest => {
                    let inner = self.items(&ty, false);
                    self.list_of(lang, inner)
                }
                Step::Remainder => ty,
                Step::Default(value) => {
                    let given = self.expr_type(file, *value);
                    if matches!(ty, Ty::Unknown | Ty::Outside) {
                        given
                    } else {
                        union_of(vec![ty, given])
                    }
                }
            };
        }
        ty
    }

    /// `except E as x`, `isinstance(x, (A, B))`: instances of the classes named.
    pub(crate) fn instance_of(&mut self, ty: &Ty) -> Ty {
        match ty {
            Ty::Class(at, env) => Ty::Inst(*at, env.clone()),
            Ty::ThisClass(at) => Ty::This(*at),
            Ty::Tuple(all) | Ty::Union(all) => {
                let parts = all.iter().map(|t| self.instance_of(t)).collect();
                union_of(parts)
            }
            Ty::Outside => Ty::Outside,
            Ty::Func(at, env) if self.files[at.0 as usize].is_js => Ty::Inst(*at, env.clone()),
            Ty::Inst(..) => self.made_by(ty, Vec::new()),
            _ => Ty::Unknown,
        }
    }

    // ------------------------------------------------------------ library types

    pub(crate) fn library_def(&self, file: FileId, name: &str) -> Option<At> {
        let id = self.names.id(name);
        let f = &self.files[file as usize];
        f.scopes[0]
            .names
            .get(&id)?
            .iter()
            .find_map(|b| match b.kind {
                Bind::Def(d) if f.defs[d as usize].kind != DefKind::Function => Some((file, d)),
                _ => None,
            })
    }

    pub(crate) fn library_inst(&mut self, lang: Lang, name: &str, args: Vec<Ty>) -> Ty {
        let file = if lang == Lang::Py {
            self.builtins
        } else {
            self.script
        };
        match self.library_def(file, name) {
            Some(at) => {
                let env = self.arguments(at, args);
                Ty::Inst(at, env)
            }
            None => Ty::Outside,
        }
    }

    pub(crate) fn list_of(&mut self, lang: Lang, inner: Ty) -> Ty {
        self.library_inst(
            lang,
            if lang == Lang::Py { "list" } else { "Array" },
            vec![inner],
        )
    }

    pub(crate) fn is_library(&self, at: At, name: &str) -> bool {
        self.is_lib(at.0) && self.def(at).name.is_some_and(|n| &*self.text(n) == name)
    }

    /// The parameters of a generic definition, in order.
    pub(crate) fn own_params(&mut self, at: At) -> Vec<Key> {
        let def = self.def(at);
        if !def.type_params.is_empty() {
            return (0..def.type_params.len() as u32).map(|i| (at, i)).collect();
        }
        let f = self.file(at.0);
        let def = &f.defs[at.1 as usize];
        if f.lang != Lang::Py || def.kind != DefKind::Class {
            return Vec::new();
        }
        let (mut out, mut generic): (Vec<Key>, Option<Vec<Key>>) = (Vec::new(), None);
        for base in &def.bases {
            let Some(args) = base.args_from else { continue };
            let TypeNode::Ref(name, _, args) = &f.types[args as usize].kind else {
                continue;
            };
            let mut own = Vec::new();
            for arg in args {
                let ty = self.node_type(at.0, *arg);
                collect_params(&ty, &mut own, 0);
            }
            if matches!(&*self.text(*name), "Generic" | "Protocol") {
                generic = Some(own.clone());
            }
            for key in own {
                if !out.contains(&key) {
                    out.push(key);
                }
            }
        }
        generic.unwrap_or(out)
    }

    /// Type arguments by parameter, with declared defaults for those not given.
    pub(crate) fn arguments(&mut self, at: At, args: Vec<Ty>) -> Env {
        let mut env: Vec<(Key, Ty)> = Vec::new();
        for (i, key) in self.own_params(at).into_iter().enumerate() {
            if let Some(given) = args.get(i) {
                env.push((key, given.clone()));
            } else if key.0 == at {
                let default = self
                    .def(at)
                    .type_params
                    .get(key.1 as usize)
                    .and_then(|p| p.default);
                if let Some(default) = default {
                    let ty = self.node_type(at.0, default);
                    let ty = self.subst(&ty, &Rc::new(env.clone()), 0);
                    env.push((key, ty));
                }
            }
        }
        if env.is_empty() {
            self.empty.clone()
        } else {
            Rc::new(env)
        }
    }

    // ------------------------------------------------------------ substitution

    pub(crate) fn merge(&mut self, own: &Env, with: &Env, all: bool, depth: u32) -> Env {
        if with.is_empty() {
            return own.clone();
        }
        let mut out: Vec<(Key, Ty)> = Vec::with_capacity(own.len());
        for (key, ty) in own.iter() {
            let ty = self.subst(ty, with, depth + 1);
            out.push((*key, ty));
        }
        if all {
            for (key, ty) in with.iter() {
                if out.len() < 32 && !out.iter().any(|(k, _)| k == key) {
                    out.push((*key, ty.clone()));
                }
            }
        }
        Rc::new(out)
    }

    pub(crate) fn with(&self, env: &Env, more: Vec<(Key, Ty)>) -> Env {
        if more.is_empty() {
            return env.clone();
        }
        let mut out = more;
        for (key, ty) in env.iter() {
            if !out.iter().any(|(k, _)| k == key) {
                out.push((*key, ty.clone()));
            }
        }
        Rc::new(out)
    }

    /// Puts type arguments in place of parameters.
    pub(crate) fn subst(&mut self, ty: &Ty, env: &Env, depth: u32) -> Ty {
        if env.is_empty() {
            return ty.clone();
        }
        let found = self.subst_parts(ty, env, depth);
        if matches!(
            found,
            Ty::Unknown | Ty::Outside | Ty::Prim(_) | Ty::Param(_)
        ) {
            return found;
        }
        let mut left = MAX_WEIGHT;
        weigh(&found, &mut left);
        self.steps = self.steps.saturating_add((MAX_WEIGHT - left) / 16);
        if left > 0 {
            return found;
        }
        self.shed(&found, MAX_WEIGHT)
    }

    /// A type too large to carry: what it is stays, what it was made with goes.
    fn shed(&self, ty: &Ty, room: u32) -> Ty {
        let mut left = room;
        weigh(ty, &mut left);
        if left > 0 {
            return ty.clone();
        }
        let empty = self.empty.clone();
        let each = |all: &Rc<Vec<Ty>>| {
            let room = room / (all.len() as u32 + 1);
            Rc::new(all.iter().map(|t| self.shed(t, room)).collect())
        };
        match ty {
            Ty::Inst(at, _) => Ty::Inst(*at, empty),
            Ty::Class(at, _) => Ty::Class(*at, empty),
            Ty::Func(at, _) => Ty::Func(*at, empty),
            Ty::Obj(file, expr, _) => Ty::Obj(*file, *expr, empty),
            Ty::Union(all) => Ty::Union(each(all)),
            Ty::Inter(all) => Ty::Inter(each(all)),
            Ty::Tuple(all) => Ty::Tuple(each(all)),
            _ => Ty::Unknown,
        }
    }

    fn subst_parts(&mut self, ty: &Ty, env: &Env, depth: u32) -> Ty {
        self.steps = self.steps.saturating_add(1);
        if depth > 7 || self.steps >= MAX_STEPS {
            if self.steps >= MAX_STEPS {
                self.low = 0;
            }
            return if open(ty, 0) { Ty::Unknown } else { ty.clone() };
        }
        let get = |key: Key| env.iter().find(|(k, _)| *k == key).map(|(_, t)| t.clone());
        match ty {
            Ty::Param(key) => get(*key).unwrap_or_else(|| ty.clone()),
            // On the class itself, `Self` is still an instance.
            Ty::This(_) => match get(RECEIVER) {
                Some(Ty::Class(d, e)) => Ty::Inst(d, e),
                Some(Ty::ThisClass(d)) => Ty::This(d),
                Some(other) => other,
                None => ty.clone(),
            },
            Ty::ThisClass(at) => match get(RECEIVER) {
                Some(Ty::Inst(d, e) | Ty::Class(d, e)) => Ty::Class(d, e),
                _ => Ty::ThisClass(*at),
            },
            Ty::Inst(at, own) => {
                let def = self.def(*at);
                let inner = def.name.is_none() || def.parent.is_some();
                if own.is_empty() && !inner {
                    return ty.clone();
                }
                Ty::Inst(*at, self.merge(own, env, inner, depth))
            }
            Ty::Class(at, own) => {
                let inner = self.def(*at).parent.is_some();
                if own.is_empty() && !inner {
                    return ty.clone();
                }
                Ty::Class(*at, self.merge(own, env, inner, depth))
            }
            Ty::Func(at, own) => Ty::Func(*at, self.merge(own, env, true, depth)),
            Ty::Obj(file, expr, own) => Ty::Obj(*file, *expr, self.merge(own, env, true, depth)),
            Ty::Lazy(file, node, own) => {
                let env = self.merge(own, env, true, depth);
                self.forced(*file, *node, &env)
            }
            Ty::Union(all) => {
                let parts = all.iter().map(|t| self.subst(t, env, depth + 1)).collect();
                union_of(parts)
            }
            Ty::Inter(all) => {
                let parts = all.iter().map(|t| self.subst(t, env, depth + 1)).collect();
                inter_of(parts)
            }
            Ty::Tuple(all) => {
                let mut parts = Vec::new();
                for one in all.iter() {
                    match self.subst(one, env, depth + 1) {
                        Ty::Rest(inner) => match &*inner {
                            Ty::Tuple(more) => parts.extend(more.iter().cloned()),
                            _ => parts.push(Ty::Rest(inner)),
                        },
                        other => parts.push(other),
                    }
                }
                Ty::Tuple(Rc::new(parts))
            }
            Ty::Rest(inner) => Ty::Rest(Rc::new(self.subst(inner, env, depth + 1))),
            _ => ty.clone(),
        }
    }
}

/// Python: which assignments can still hold at `at`? The last one that always runs before it, and those after that one.
fn reaching<'b>(f: &File, all: &'b [Binding], at: u32, from: ScopeId) -> Vec<&'b Binding> {
    let inside = |block: ScopeId, mut scope: ScopeId| loop {
        if scope == block {
            return true;
        }
        match f.scopes[scope as usize].parent {
            Some(parent) => scope = parent,
            None => return false,
        }
    };
    let before: Vec<&Binding> = all
        .iter()
        .filter(|b| b.end <= at || matches!(b.kind, Bind::Param(..)))
        .collect();
    if before.is_empty() {
        return all.iter().collect();
    }
    let mut out: Vec<&Binding> = Vec::new();
    for binding in before.into_iter().rev() {
        out.push(binding);
        let certain = if at == u32::MAX {
            f.scopes[binding.block as usize].kind != ScopeKind::Block
        } else {
            inside(binding.block, from)
        };
        if certain {
            break;
        }
    }
    out.reverse();
    out
}

pub(crate) fn value_slot(f: &File, file: FileId, value: ExprId) -> Slot {
    match f.exprs[value as usize].kind {
        Expr::Def(d) => Slot::Def((file, d)),
        _ => Slot::Value(file, value),
    }
}
