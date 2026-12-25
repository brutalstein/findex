//! What written types mean.

use crate::infer::*;
use crate::ir::*;
use std::collections::HashSet;
use std::rc::Rc;

const MAX_UNROLLED: usize = 3;

impl Program<'_> {
    pub(crate) fn node_type(&mut self, file: FileId, node: TypeId) -> Ty {
        self.ask(Ask::Type(file, node), |p| {
            let empty = p.empty.clone();
            p.node_with(file, node, &empty)
        })
    }

    pub(crate) fn forced(&mut self, file: FileId, node: TypeId, env: &Env) -> Ty {
        if !self.step(4) {
            return Ty::Unknown;
        }
        // A type that is defined by itself is unrolled a few times and then given up.
        let again = self.forcing.iter().filter(|f| **f == (file, node));
        if again.count() >= MAX_UNROLLED {
            self.low = 0;
            return Ty::Unknown;
        }
        self.forcing.push((file, node));
        let found = self.node_with(file, node, env);
        self.forcing.pop();
        found
    }

    /// A type expression where some parameters are known.
    pub(crate) fn node_in(&mut self, file: FileId, node: TypeId, env: &Env) -> Ty {
        let ty = self.node_type(file, node);
        self.subst(&ty, env, 0)
    }

    fn node_with(&mut self, file: FileId, node: TypeId, env: &Env) -> Ty {
        let f = self.file(file);
        let lazy = || Ty::Lazy(file, node, env.clone());
        let waits = |ty: &Ty| match ty {
            Ty::Param(_) | Ty::Lazy(..) => true,
            Ty::Tuple(all) => matches!(all[..], [Ty::Param(_) | Ty::Lazy(..)]),
            _ => false,
        };
        match &f.types[node as usize].kind {
            TypeNode::Ref(name, _, args) => {
                let args: Vec<Ty> = args.iter().map(|a| self.node_in(file, *a, env)).collect();
                self.named_type(file, node, *name, args, env)
            }
            TypeNode::Union(all) => {
                let parts = all.iter().map(|t| self.node_in(file, *t, env)).collect();
                union_of(parts)
            }
            TypeNode::Inter(all) => {
                let parts = all.iter().map(|t| self.node_in(file, *t, env)).collect();
                inter_of(parts)
            }
            TypeNode::Array(inner) => {
                let inner = self.node_in(file, *inner, env);
                self.list_of(f.lang, inner)
            }
            TypeNode::Tuple(all) => {
                let parts = all.iter().map(|t| self.node_in(file, *t, env)).collect();
                Ty::Tuple(Rc::new(parts))
            }
            TypeNode::Rest(inner) => Ty::Rest(Rc::new(self.node_in(file, *inner, env))),
            TypeNode::Prim(prim) => Ty::Prim(*prim),
            TypeNode::Str(text) => Ty::Str(*text),
            TypeNode::Num(n) => Ty::Int(*n),
            TypeNode::Def(def) => {
                if f.defs[*def as usize].kind == DefKind::Signature {
                    Ty::Func((file, *def), env.clone())
                } else {
                    Ty::Inst((file, *def), env.clone())
                }
            }
            TypeNode::TypeOf(value) => {
                let ty = self.expr_type(file, *value);
                self.subst(&ty, env, 0)
            }
            TypeNode::KeyOf(inner) => {
                let inner = self.node_in(file, *inner, env);
                if waits(&inner) {
                    return lazy();
                }
                let keys = self.keys(&inner);
                if keys.is_empty() {
                    Ty::Prim(Prim::Str)
                } else {
                    union_of(keys.into_iter().map(Ty::Str).collect())
                }
            }
            TypeNode::Index(object, index) => {
                let object = self.node_in(file, *object, env);
                let index = self.node_in(file, *index, env);
                if waits(&object) || waits(&index) {
                    return lazy();
                }
                self.indexed(&object, &index)
            }
            TypeNode::Cond(check, extends, yes, no) => {
                let check = self.node_in(file, *check, env);
                if waits(&check) || matches!(check, Ty::This(_)) {
                    return lazy();
                }
                let wanted = self.node_in(file, *extends, env);
                // `number extends Ms["length"]` is decided once Ms is known, or asked for all the same.
                if waits(&wanted) && self.forcing.last() != Some(&(file, node)) {
                    return lazy();
                }
                let parts: Vec<Ty> = match &check {
                    Ty::Union(all) => all.to_vec(),
                    other => vec![other.clone()],
                };
                let mut found = Vec::new();
                for part in parts {
                    let mut bindings = Vec::new();
                    self.unify(&wanted, &part, &mut bindings, 0);
                    let fits = self.fits(&wanted, &part);
                    if fits != Some(false) {
                        // `infer X` that nothing decides is not known.
                        let mut open = Vec::new();
                        collect_params(&wanted, &mut open, 0);
                        for key in open {
                            let infer = key.1 == 1 && key.0 .1 & TYPE_VAR != 0;
                            if infer && !bindings.iter().any(|(k, _)| *k == key) {
                                bindings.push((key, Ty::Unknown));
                            }
                        }
                        let inner = self.with(env, bindings);
                        found.push(self.node_in(file, *yes, &inner));
                    }
                    if fits != Some(true) {
                        found.push(self.node_in(file, *no, env));
                    }
                }
                union_of(found)
            }
            TypeNode::Infer(name) => Ty::Param(((file, TYPE_VAR | *name), 1)),
            TypeNode::Mapped(name, source, value, _) => {
                // `{ [K in keyof T]: T[K] }` keeps the members of T.
                let same = (
                    &f.types[*source as usize].kind,
                    &f.types[*value as usize].kind,
                );
                if let (TypeNode::KeyOf(of), TypeNode::Index(object, _)) = same {
                    let of = self.node_in(file, *of, env);
                    if of == self.node_in(file, *object, env) {
                        return of;
                    }
                }
                let source = self.node_in(file, *source, env);
                let key = ((file, TYPE_VAR | *name), 2);
                if waits(&source) {
                    return lazy();
                }
                Ty::Lazy(file, node, self.with(env, vec![(key, source)]))
            }
            TypeNode::Is(..) => Ty::Prim(Prim::Bool),
            TypeNode::This => {
                if let Some((_, receiver)) = env.iter().find(|(k, _)| *k == RECEIVER) {
                    return receiver.clone();
                }
                match class_around(&f, f.types[node as usize].scope) {
                    Some(class) => Ty::This((file, class)),
                    None => Ty::Unknown,
                }
            }
            TypeNode::Any | TypeNode::Unknown => Ty::Unknown,
        }
    }

    /// `T[K]`
    pub(crate) fn indexed(&mut self, object: &Ty, index: &Ty) -> Ty {
        match index {
            Ty::Str(name) if matches!(object, Ty::Tuple(_)) && &*self.text(*name) == "length" => {
                match object {
                    Ty::Tuple(all) if !all.iter().any(|t| matches!(t, Ty::Rest(_))) => {
                        Ty::Int(all.len() as u32)
                    }
                    _ => Ty::Prim(Prim::Num),
                }
            }
            Ty::Str(name) => self.member_type(object, *name),
            Ty::Int(n) => self.element(object, *n),
            Ty::Union(all) => {
                let parts = all.iter().map(|i| self.indexed(object, i)).collect();
                union_of(parts)
            }
            Ty::Prim(Prim::Num) => self.items(object, false),
            _ => self.index_signature(object),
        }
    }

    pub(crate) fn index_signature(&mut self, object: &Ty) -> Ty {
        match object {
            Ty::Inst(at, env) => {
                for (class, own) in self.linear(*at).iter() {
                    if class.0 == OUTSIDE {
                        return Ty::Unknown;
                    }
                    let f = self.file(class.0);
                    for member in &f.defs[class.1 as usize].members {
                        if let MemberKind::Index(_, value) = member.kind {
                            let ty = self.node_in(class.0, value, own);
                            return self.subst(&ty, env, 0);
                        }
                    }
                }
                Ty::Unknown
            }
            Ty::Lazy(file, node, env) => {
                let f = self.file(*file);
                let TypeNode::Mapped(name, _, value, _) = &f.types[*node as usize].kind else {
                    return Ty::Unknown;
                };
                // Any key gives the same type unless the template reads the key.
                let key = ((*file, TYPE_VAR | *name), 2);
                let env: Vec<_> = env.iter().filter(|(k, _)| *k != key).cloned().collect();
                self.node_in(*file, *value, &Rc::new(env))
            }
            Ty::Union(all) | Ty::Inter(all) => {
                let parts = all.iter().map(|t| self.index_signature(t)).collect();
                union_of(parts)
            }
            Ty::Obj(file, expr, env) => {
                let f = self.file(*file);
                let Expr::Object(props) = &f.exprs[*expr as usize].kind else {
                    return Ty::Unknown;
                };
                if props.len() > 12 {
                    return Ty::Unknown;
                }
                let parts = props
                    .iter()
                    .map(|p| self.expr_type(*file, p.value))
                    .collect();
                let ty = union_of(parts);
                self.subst(&ty, env, 0)
            }
            Ty::Outside => Ty::Outside,
            _ => Ty::Unknown,
        }
    }

    fn keys(&mut self, ty: &Ty) -> Vec<Sym> {
        let mut out = Vec::new();
        match ty {
            Ty::Inst(at, _) => {
                for (class, _) in self.linear(*at).iter().filter(|(d, _)| d.0 != OUTSIDE) {
                    out.extend(self.def(*class).members.iter().filter_map(|m| m.name));
                }
            }
            Ty::Obj(file, expr, _) => {
                if let Expr::Object(props) = &self.files[*file as usize].exprs[*expr as usize].kind
                {
                    out.extend(props.iter().filter_map(|p| p.name));
                }
            }
            Ty::Inter(all) => {
                for one in all.iter() {
                    out.extend(self.keys(one));
                }
            }
            _ => {}
        }
        out.truncate(64);
        out
    }

    /// A named type with its arguments.
    fn named_type(
        &mut self,
        file: FileId,
        node: TypeId,
        name: Sym,
        args: Vec<Ty>,
        env: &Env,
    ) -> Ty {
        let hits = self.type_hits(file, node);
        let f = self.file(file);
        let text = self.text(name);
        let own = hits.iter().any(|h| match &h.slot {
            Slot::Outside => false,
            Slot::Module(at) => !self.is_lib(*at),
            _ => !self.from_library(h),
        });
        if !own {
            if let Some(ty) = self.special_type(f.lang, &text, &args, (file, node), env) {
                return ty;
            }
        }
        if hits.is_empty() {
            if f.library && text.starts_with('_') {
                return Ty::Param(((OUTSIDE - 1, name), 0));
            }
            // `infer X` and the key of a mapped type are names of their expression only.
            for place in [1, 2] {
                let key = ((file, TYPE_VAR | name), place);
                if let Some((_, found)) = env.iter().find(|(k, _)| *k == key) {
                    return found.clone();
                }
            }
            return inferred_name(&f, file, node, name);
        }
        let mut parts: Vec<Ty> = Vec::new();
        for hit in &hits {
            let ty = match &hit.slot {
                Slot::Def(at) => {
                    let def = self.def(*at);
                    match def.kind {
                        DefKind::Alias => {
                            let Some(body) = def.alias else { continue };
                            let own = self.arguments(*at, args.clone());
                            self.node_in(at.0, body, &own)
                        }
                        DefKind::Class | DefKind::Interface | DefKind::Enum => {
                            // Merged declarations are one type.
                            let merged = parts
                                .iter()
                                .any(|p| matches!(p, Ty::Inst(d, _) if d.0 == at.0 && def.also.contains(&d.1)));
                            if merged {
                                continue;
                            }
                            let own = self.arguments(*at, args.clone());
                            Ty::Inst(*at, own)
                        }
                        DefKind::Namespace => continue,
                        _ => Ty::Unknown,
                    }
                }
                Slot::TypeParam(at, index) => Ty::Param((*at, *index)),
                Slot::Var(at, var, pos) => {
                    if self.is_type_var(*at, var) {
                        Ty::Param(((*at, TYPE_VAR | *pos), 0))
                    } else if let Some(value) = var.value {
                        let ty = self.value_as_type(*at, value);
                        // `Alias = Dict[K, V]` used as `Alias[int, str]`
                        let mut keys = Vec::new();
                        collect_params(&ty, &mut keys, 0);
                        let given: Vec<(Key, Ty)> =
                            keys.into_iter().zip(args.iter().cloned()).collect();
                        self.subst(&ty, &Rc::new(given), 0)
                    } else {
                        Ty::Unknown
                    }
                }
                Slot::Value(at, value) => match self.expr_type(*at, *value) {
                    Ty::Class(d, _) => {
                        let own = self.arguments(d, args.clone());
                        Ty::Inst(d, own)
                    }
                    Ty::Outside => Ty::Outside,
                    _ => Ty::Unknown,
                },
                Slot::Outside => Ty::Outside,
                _ => Ty::Unknown,
            };
            let ty = self.subst(&ty, env, 0);
            parts.push(ty);
        }
        union_of(parts)
    }

    /// Where a type's name leads.
    pub(crate) fn type_hits(&mut self, file: FileId, node: TypeId) -> Vec<Hit> {
        let f = self.file(file);
        let t = &f.types[node as usize];
        let TypeNode::Ref(name, qualifier, _) = &t.kind else {
            return Vec::new();
        };
        let Some(qualifier) = qualifier else {
            return self.named(file, t.scope, *name, Space::Type, t.at, &mut HashSet::new());
        };
        let TypeNode::Ref(outer, inner, _) = &f.types[*qualifier as usize].kind else {
            return Vec::new();
        };
        let holders = if inner.is_some() {
            self.type_hits(file, *qualifier)
        } else {
            self.named(file, t.scope, *outer, Space::Any, t.at, &mut HashSet::new())
        };
        let mut out = Vec::new();
        for holder in holders {
            match &holder.slot {
                Slot::Module(target) => {
                    out.extend(self.exported(*target, *name, Space::Type, &mut HashSet::new()))
                }
                Slot::Folder(dir) => {
                    let dir = self.text(*dir);
                    out.extend(self.submodule(&dir, *name));
                }
                Slot::Def(at) if self.is_package_block(*at) => {
                    let seen = &mut HashSet::new();
                    out.extend(self.from_package(*at, *name, Space::Type, seen));
                }
                Slot::Def(at) => match self.def(*at).kind {
                    DefKind::Namespace => {
                        let scope = self.def(*at).scope;
                        out.extend(self.bound(
                            at.0,
                            scope,
                            *name,
                            Space::Type,
                            (u32::MAX, scope),
                            &mut HashSet::new(),
                        ));
                    }
                    DefKind::Enum => out.push(self.plain(Slot::Def(*at))),
                    _ => {
                        let ty = Ty::Class(*at, self.empty.clone());
                        let found = self.find(&ty, *name);
                        out.extend(found.into_iter().filter(|h| matches!(h.slot, Slot::Def(_))));
                    }
                },
                Slot::Outside => out.push(holder.clone()),
                Slot::Value(..) | Slot::Var(..) => {
                    let ty = self.hit_type(&holder);
                    out.extend(self.find(&ty, *name));
                }
                _ => {}
            }
        }
        out
    }

    /// Types of the languages' own libraries that are more than a class.
    fn special_type(
        &mut self,
        lang: Lang,
        name: &str,
        args: &[Ty],
        (file, node): (FileId, TypeId),
        env: &Env,
    ) -> Option<Ty> {
        let first = args.first().cloned().unwrap_or(Ty::Unknown);
        if lang == Lang::Py {
            return Some(match name {
                "Optional" => union_of(vec![first, Ty::Prim(Prim::Null)]),
                "Union" => union_of(args.to_vec()),
                "ClassVar" | "Final" | "Required" | "NotRequired" | "ReadOnly" | "Annotated"
                | "Unpack" | "InitVar" => first,
                "Any" => Ty::Unknown,
                "Type" | "type" => class_of(&first),
                "Tuple" | "tuple" if !args.is_empty() => {
                    let f = self.file(file);
                    let any_length = match &f.types[node as usize].kind {
                        TypeNode::Ref(_, _, a) => {
                            a.len() == 2 && matches!(f.types[a[1] as usize].kind, TypeNode::Any)
                        }
                        _ => false,
                    };
                    if any_length {
                        self.library_inst(lang, "tuple", vec![first])
                    } else {
                        Ty::Tuple(Rc::new(args.to_vec()))
                    }
                }
                "Self" => match env.iter().find(|(k, _)| *k == RECEIVER) {
                    Some((_, Ty::Class(at, own))) => Ty::Inst(*at, own.clone()),
                    Some((_, receiver)) => receiver.clone(),
                    None => {
                        let f = self.file(file);
                        match class_around(&f, f.types[node as usize].scope) {
                            Some(class) => Ty::This((file, class)),
                            None => Ty::Unknown,
                        }
                    }
                },
                _ => return None,
            });
        }
        let waits = matches!(first, Ty::Param(_) | Ty::Lazy(..));
        Some(match name {
            "Partial" | "Required" | "Readonly" | "NonNullable" | "Omit" | "Pick" | "NoInfer" => {
                first
            }
            "Extract" | "Exclude" => match args {
                [Ty::Union(all), to] => {
                    let wanted = name == "Extract";
                    let kept = all
                        .iter()
                        .filter(|t| self.fits(to, t).unwrap_or(wanted) == wanted)
                        .cloned()
                        .collect();
                    union_of(kept)
                }
                _ => first,
            },
            "ReturnType" | "InstanceType" | "Parameters" | "ConstructorParameters" | "Awaited"
                if waits =>
            {
                Ty::Lazy(file, node, env.clone())
            }
            "Awaited" => self.awaited(&first, 0),
            "ReturnType" => self.result_of(&first),
            "InstanceType" => self.made_by(&first, Vec::new()),
            "Parameters" => match first {
                Ty::Func(at, own) => {
                    let mut parts = Vec::new();
                    for i in 0..self.def(at).params.len() as u32 {
                        let ty = self.param_type(at, i);
                        parts.push(self.subst(&ty, &own, 0));
                    }
                    Ty::Tuple(Rc::new(parts))
                }
                _ => Ty::Unknown,
            },
            "Record" => {
                // One index signature for every key.
                let value = args.get(1).cloned().unwrap_or(Ty::Unknown);
                self.library_inst(lang, "ArrayLike", vec![value])
            }
            "Uppercase" | "Lowercase" | "Capitalize" | "Uncapitalize" => Ty::Prim(Prim::Str),
            _ => return None,
        })
    }

    /// Python: an expression used as a type, `Alias = Union[A, "B"]`.
    pub(crate) fn value_as_type(&mut self, file: FileId, value: ExprId) -> Ty {
        self.ask(Ask::Alias(file, value), |p| {
            p.value_as_type_raw(file, value)
        })
    }

    fn value_as_type_raw(&mut self, file: FileId, value: ExprId) -> Ty {
        let f = self.file(file);
        let e = &f.exprs[value as usize];
        match &e.kind {
            Expr::Binary(_, a, b) => {
                let parts = vec![self.value_as_type(file, *a), self.value_as_type(file, *b)];
                union_of(parts)
            }
            Expr::Prim(Prim::Null) => Ty::Prim(Prim::Null),
            Expr::Written(ty) => self.node_type(file, *ty),
            Expr::Str(text) => {
                let hits = self.named(
                    file,
                    e.scope,
                    *text,
                    Space::Type,
                    u32::MAX,
                    &mut HashSet::new(),
                );
                match self.hits_type(&hits) {
                    Ty::Class(at, env) => Ty::Inst(at, env),
                    _ => Ty::Unknown,
                }
            }
            Expr::Index(object, args) => {
                let mut list = args.clone();
                if let [only] = args[..] {
                    if let Expr::List(items, Container::Tuple) = &f.exprs[only as usize].kind {
                        list = items.clone();
                    }
                }
                let given: Vec<Ty> = list.iter().map(|a| self.value_as_type(file, *a)).collect();
                let first = given.first().cloned().unwrap_or(Ty::Unknown);
                match self.last_name(&f, *object).as_deref() {
                    Some("Union") => union_of(given),
                    Some("Optional") => union_of(vec![first, Ty::Prim(Prim::Null)]),
                    Some("Tuple" | "tuple") => Ty::Tuple(Rc::new(given)),
                    Some("Type" | "type") => class_of(&first),
                    Some("Callable" | "Literal") | None => Ty::Unknown,
                    Some("Annotated" | "ClassVar" | "Final") => first,
                    _ => match self.value_as_type(file, *object) {
                        Ty::Inst(at, _) => {
                            let env = self.arguments(at, given);
                            Ty::Inst(at, env)
                        }
                        other => other,
                    },
                }
            }
            Expr::Name(_) | Expr::Member(..) => {
                // The name may be a variable that holds a type itself.
                let hits = self.expr_hits(file, value);
                let mut parts = Vec::new();
                for hit in &hits {
                    parts.push(match &hit.slot {
                        Slot::Var(at, var, pos) if self.is_type_var(*at, var) => {
                            Ty::Param(((*at, TYPE_VAR | *pos), 0))
                        }
                        Slot::Var(at, Var { value: Some(v), .. }, _)
                            if (*at, *v) != (file, value) =>
                        {
                            self.value_as_type(*at, *v)
                        }
                        Slot::Outside => Ty::Outside,
                        Slot::Def(at) if self.def(*at).kind == DefKind::Alias => {
                            match self.def(*at).alias {
                                Some(body) => self.node_type(at.0, body),
                                None => Ty::Unknown,
                            }
                        }
                        _ => match self.hit_type(hit) {
                            Ty::Class(at, env) => Ty::Inst(at, env),
                            _ => Ty::Unknown,
                        },
                    });
                }
                union_of(parts)
            }
            Expr::Call(callee, args, ..) => {
                match (self.last_name(&f, *callee).as_deref(), args.get(1)) {
                    (Some("NewType"), Some(of)) => self.value_as_type(file, of.value),
                    _ => Ty::Unknown,
                }
            }
            _ => Ty::Unknown,
        }
    }
}

/// `type[A]` from `A`.
fn class_of(ty: &Ty) -> Ty {
    match ty {
        Ty::Inst(at, env) => Ty::Class(*at, env.clone()),
        Ty::This(at) => Ty::ThisClass(*at),
        Ty::Union(all) => union_of(all.iter().map(class_of).collect()),
        Ty::Outside => Ty::Outside,
        _ => Ty::Unknown,
    }
}

pub(crate) fn class_around(f: &File, mut scope: ScopeId) -> Option<DefId> {
    loop {
        let s = &f.scopes[scope as usize];
        if s.kind == ScopeKind::Class {
            return s.owner;
        }
        scope = s.parent?;
    }
}

/// Is there an `infer name` or a `[name in …]` in this file that the name can mean?
fn inferred_name(f: &File, file: FileId, node: TypeId, name: Sym) -> Ty {
    let mut around = HashSet::new();
    let mut scope = Some(f.types[node as usize].scope);
    while let Some(s) = scope {
        around.insert(s);
        scope = f.scopes[s as usize].parent;
    }
    for t in &f.types {
        match &t.kind {
            TypeNode::Infer(n) if *n == name && t.scope != 0 && around.contains(&t.scope) => {
                return Ty::Param(((file, TYPE_VAR | name), 1));
            }
            TypeNode::Mapped(n, ..) if *n == name => {
                return Ty::Param(((file, TYPE_VAR | name), 2));
            }
            _ => {}
        }
    }
    Ty::Unknown
}
