//! One small tree for TypeScript, JavaScript and Python: scopes, definitions, expressions and type expressions of a file.
//! It holds what binding and receiver types need, and no more. Everything is an index into its file.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub type Sym = u32;
pub type ScopeId = u32;
pub type DefId = u32;
pub type ExprId = u32;
pub type TypeId = u32;
pub type FileId = u32;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Lang {
    Ts,
    Py,
}

#[derive(Default)]
pub struct Names {
    map: RefCell<HashMap<Rc<str>, Sym>>,
    list: RefCell<Vec<Rc<str>>>,
}

impl Names {
    pub fn id(&self, name: &str) -> Sym {
        if let Some(id) = self.map.borrow().get(name) {
            return *id;
        }
        let text: Rc<str> = name.into();
        let mut list = self.list.borrow_mut();
        let id = list.len() as Sym;
        list.push(text.clone());
        self.map.borrow_mut().insert(text, id);
        id
    }

    pub fn text(&self, id: Sym) -> Rc<str> {
        self.list.borrow()[id as usize].clone()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Prim {
    Str,
    Num,
    Bool,
    Null,
    Void,
    Object,
    Regex,
    BigInt,
    Symbol,
    Bytes,
    Never,
}

#[derive(Clone, Debug)]
pub enum Expr {
    Name(Sym),
    Member(ExprId, Sym),
    /// Callee, arguments, explicit type arguments, `new`.
    Call(ExprId, Vec<Arg>, Vec<TypeId>, bool),
    Index(ExprId, Vec<ExprId>),
    Str(Sym),
    Int(u32),
    Prim(Prim),
    /// A list whose length is known (array literal, tuple). The flag marks a Python list or set.
    List(Vec<ExprId>, Container),
    Object(Vec<Prop>),
    Dict(Vec<(ExprId, ExprId)>),
    Def(DefId),
    Await(ExprId),
    /// Any of these: `a ? b : c`, `a || b`.
    Any(Vec<ExprId>),
    Cast(TypeId, ExprId),
    /// `as const`, `satisfies T`, `x!`, and other wrappers that keep the type.
    Same(ExprId),
    Binary(Sym, ExprId, ExprId),
    Spread(ExprId),
    /// Comprehension: element, container.
    Comp(ExprId, Container),
    Super,
    This,
    Import(Sym),
    /// Python: a type written where a value stands, `F = Callable[[int], A]`.
    Written(TypeId),
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Container {
    Array,
    List,
    Set,
    Tuple,
    Generator,
    Dict,
}

#[derive(Clone, Copy, Debug)]
pub struct Arg {
    pub name: Option<Sym>,
    pub value: ExprId,
    pub spread: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Prop {
    pub name: Option<Sym>,
    pub at: u32,
    pub value: ExprId,
    pub spread: bool,
}

pub struct ExprNode {
    pub kind: Expr,
    /// Byte offset of the name for names and members, of the expression otherwise.
    pub at: u32,
    pub start: u32,
    pub scope: ScopeId,
    /// `a.b.c` as one symbol, when the expression is such a path.
    pub path: Option<Sym>,
    pub context: Context,
}

/// Where an expression's value goes, which gives functions and literals without annotations their types.
#[derive(Clone, Copy, Debug, Default)]
pub enum Context {
    #[default]
    None,
    Arg(ExprId, u32),
    Prop(ExprId, Sym),
    Element(ExprId, u32),
    Typed(TypeId),
    Return(DefId),
    Through(ExprId),
    /// Default or field value of a class member or an assignment to a typed place.
    Place(ExprId),
}

#[derive(Clone, Debug)]
pub enum TypeNode {
    /// `A.B<C>`: name, optional qualifier, arguments.
    Ref(Sym, Option<TypeId>, Vec<TypeId>),
    Union(Vec<TypeId>),
    Inter(Vec<TypeId>),
    Array(TypeId),
    Tuple(Vec<TypeId>),
    Rest(TypeId),
    Prim(Prim),
    Str(Sym),
    Num(u32),
    Def(DefId),
    TypeOf(ExprId),
    KeyOf(TypeId),
    Index(TypeId, TypeId),
    Cond(TypeId, TypeId, TypeId, TypeId),
    Infer(Sym),
    /// `{ [K in S]: T }`: parameter, source, template.
    Mapped(Sym, TypeId, TypeId, Option<TypeId>),
    /// `x is T`
    Is(Sym, TypeId),
    This,
    Any,
    Unknown,
}

pub struct TypeExpr {
    pub kind: TypeNode,
    pub at: u32,
    pub scope: ScopeId,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScopeKind {
    Module,
    Function,
    Class,
    Block,
}

pub struct Scope {
    pub parent: Option<ScopeId>,
    pub kind: ScopeKind,
    pub owner: Option<DefId>,
    pub names: HashMap<Sym, Vec<Binding>>,
    /// What this block's condition says about a name or path.
    pub guards: Vec<Guard>,
    pub start: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Guard {
    pub path: Sym,
    pub test: Test,
    pub yes: bool,
    /// The guard holds from here on.
    pub from: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum Test {
    /// `x instanceof C`, `isinstance(x, C)`
    Is(ExprId),
    /// `isFoo(x)`, a call whose declared type is `x is T`: the call and the place of the argument.
    Call(ExprId, u32),
    /// `x.kind === "a"`
    Equals(Sym, ExprId),
    /// `typeof x === "string"`
    TypeOf(Sym),
    /// `"a" in x`
    Has(Sym),
}

#[derive(Clone, Debug)]
pub struct Binding {
    pub kind: Bind,
    pub at: u32,
    /// Block the binding was written in, for Python and `let`.
    pub block: ScopeId,
    pub end: u32,
}

#[derive(Clone, Debug)]
pub enum Bind {
    Def(DefId),
    /// Module and the name in it; `None` binds the module itself.
    Import(Sym, Option<Sym>, bool),
    Var(Var),
    Param(DefId, u32),
    TypeParam(DefId, u32),
    /// Declared in another scope: `global`, `nonlocal`, `declare global`.
    Outer,
}

#[derive(Clone, Debug)]
pub struct Var {
    pub ty: Option<TypeId>,
    pub value: Option<ExprId>,
    pub from: From,
    pub path: Vec<Step>,
    pub constant: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum From {
    Value,
    /// `for (const x of v)`, `for x in v`
    Items,
    AsyncItems,
    Keys,
    Enter,
    AsyncEnter,
    /// `except E as x`
    Caught,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Key(Sym),
    At(u32),
    Rest,
    /// `...rest` of an object keeps the object's type.
    Remainder,
    /// `{ a = 1 }`: the default when the value has none.
    Default(ExprId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DefKind {
    Function,
    Method,
    Class,
    Interface,
    Alias,
    Enum,
    Namespace,
    /// Function type, or an anonymous call signature.
    Signature,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Accessor {
    None,
    Get,
    Set,
}

pub struct Param {
    pub name: Option<Sym>,
    pub ty: Option<TypeId>,
    pub default: Option<ExprId>,
    pub rest: bool,
    pub kwargs: bool,
    pub optional: bool,
    pub keyword_only: bool,
}

pub struct TypeParam {
    pub name: Sym,
    pub bound: Option<TypeId>,
    pub default: Option<TypeId>,
}

pub struct Def {
    pub kind: DefKind,
    pub name: Option<Sym>,
    pub name_at: u32,
    pub start: u32,
    pub end: u32,
    /// Enclosing definition.
    pub parent: Option<DefId>,
    /// Class, interface or object literal a method belongs to.
    pub this: This,
    pub outer: ScopeId,
    pub scope: ScopeId,
    pub params: Vec<Param>,
    pub type_params: Vec<TypeParam>,
    pub ret: Option<TypeId>,
    pub returns: Vec<ExprId>,
    pub yields: Vec<ExprId>,
    pub yields_from: Vec<ExprId>,
    pub is_async: bool,
    pub is_generator: bool,
    pub is_static: bool,
    pub is_class_method: bool,
    pub is_abstract: bool,
    pub has_body: bool,
    /// Arrow functions keep `this` of what encloses them.
    pub is_arrow: bool,
    pub accessor: Accessor,
    pub decorators: Vec<ExprId>,
    pub bases: Vec<Base>,
    pub members: Vec<Member>,
    /// Constructor parameters that declare fields are members too.
    pub alias: Option<TypeId>,
    /// Other declarations of the same name in the same place: overloads, merged interfaces.
    pub also: Vec<DefId>,
    pub context: Context,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum This {
    None,
    Def(DefId),
    Object(ExprId),
}

#[derive(Clone, Copy)]
pub struct Base {
    pub value: Option<ExprId>,
    pub ty: Option<TypeId>,
    pub args_from: Option<TypeId>,
    pub implements: bool,
    pub at: u32,
    pub name: Sym,
}

#[derive(Clone, Debug)]
pub struct Member {
    pub name: Option<Sym>,
    pub at: u32,
    pub kind: MemberKind,
    pub is_static: bool,
}

#[derive(Clone, Debug)]
pub enum MemberKind {
    Def(DefId),
    Field(Var),
    /// Index signature: key and value type.
    Index(TypeId, TypeId),
    /// Call and construct signatures.
    Call(DefId),
    New(DefId),
}

/// `exports.a = v`, `F.prototype.m = v`, `F.x = v`: a member that a statement adds.
pub struct Added {
    pub object: ExprId,
    pub prototype: bool,
    pub name: Sym,
    pub at: u32,
    pub value: ExprId,
}

#[derive(Clone, Debug)]
pub enum Export {
    Local(Sym),
    From(Sym, Sym),
    Namespace(Sym),
    Value(ExprId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Call,
    New,
    Decorator,
    Value,
    Type,
    Jsx,
    /// `export { a }`
    Export,
}

#[derive(Clone, Copy, Debug)]
pub enum What {
    Expr(ExprId),
    Type(TypeId),
}

#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub at: u32,
    pub name: Sym,
    pub role: Role,
    pub what: What,
    /// Innermost named function, method or class around the site.
    pub owner: Option<DefId>,
}

pub struct ImportSite {
    pub at: u32,
    pub name: Sym,
    pub local: Sym,
    pub module: Sym,
}

/// `declare module "x" { … }`, or `declare global { … }` without a module.
pub struct Block {
    pub module: Option<Sym>,
    pub scope: ScopeId,
    pub def: DefId,
}

pub struct File {
    pub path: Rc<str>,
    pub lang: Lang,
    /// A stub of a language's own library: known, but not part of the project.
    pub library: bool,
    pub is_js: bool,
    pub source: Rc<str>,
    pub lines: Vec<u32>,
    pub scopes: Vec<Scope>,
    pub defs: Vec<Def>,
    pub exprs: Vec<ExprNode>,
    pub types: Vec<TypeExpr>,
    pub sites: Vec<Site>,
    pub imports: Vec<ImportSite>,
    pub exports: HashMap<Sym, Vec<Export>>,
    pub stars: Vec<Sym>,
    pub export_equals: Option<ExprId>,
    pub added: Vec<Added>,
    pub ambient: Vec<Block>,
    pub has_errors: bool,
}

impl File {
    /// The function or class that an expression writes out, through casts and parentheses.
    pub fn literal(&self, mut expr: ExprId) -> Option<DefId> {
        loop {
            match self.exprs[expr as usize].kind {
                Expr::Def(def) => return Some(def),
                Expr::Cast(_, inner) | Expr::Same(inner) => expr = inner,
                _ => return None,
            }
        }
    }

    /// 1-based line and 0-based byte column.
    pub fn line_col(&self, at: u32) -> (u32, u32) {
        let line = self.lines.partition_point(|start| *start <= at);
        (line as u32, at - self.lines[line - 1])
    }

    pub fn line(&self, at: u32) -> u32 {
        self.line_col(at).0
    }
}

pub fn line_starts(source: &str) -> Vec<u32> {
    std::iter::once(0)
        .chain(
            source
                .bytes()
                .enumerate()
                .filter(|(_, b)| *b == b'\n')
                .map(|(i, _)| i as u32 + 1),
        )
        .collect()
}
