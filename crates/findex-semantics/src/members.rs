//! Classes, what they inherit, and which declaration a member access reaches.

use crate::infer::*;
use crate::ir::*;
use std::collections::HashSet;
use std::rc::Rc;

impl Program {
    pub(crate) fn base_types(&mut self, at: At, implements: bool) -> Vec<Ty> {
        let f = self.file(at.0);
        let mut out = Vec::new();
        let mut defs = vec![at.1];
        defs.extend(f.defs[at.1 as usize].also.iter().copied());
        for def in defs {
            for base in &f.defs[def as usize].bases {
                if base.implements && !implements {
                    continue;
                }
                let ty = match (base.value, base.ty) {
                    (_, Some(ty)) => self.node_type(at.0, ty),
                    (Some(value), None) => {
                        let class = self.expr_type(at.0, value);
                        let mut args = Vec::new();
                        if let Some(TypeNode::Tuple(all) | TypeNode::Ref(_, _, all)) =
                            base.args_from.map(|a| &f.types[a as usize].kind)
                        {
                            for arg in all {
                                args.push(self.node_type(at.0, *arg));
                            }
                        }
                        self.made_by(&class, args)
                    }
                    _ => Ty::Unknown,
                };
                out.push(ty);
            }
        }
        out
    }

    pub(crate) fn linear_of(&mut self, at: At) -> Vec<(At, Env)> {
        let f = self.file(at.0);
        let def = &f.defs[at.1 as usize];
        let python = f.lang == Lang::Py;
        let outside = ((OUTSIDE, 0), self.empty.clone());
        let mut lists: Vec<Vec<(At, Env)>> = Vec::new();
        let mut direct = Vec::new();
        for (index, base) in self.base_types(at, false).into_iter().enumerate() {
            let parts: Vec<Ty> = match &base {
                Ty::Inter(all) => all.to_vec(),
                other => vec![other.clone()],
            };
            for part in parts {
                match part {
                    Ty::Inst(base, env) if base != at => {
                        let line = self.linear(base);
                        let mut list = Vec::with_capacity(line.len());
                        for (d, e) in line.iter() {
                            let e = if *d == base {
                                env.clone()
                            } else {
                                self.merge(e, &env, false, 0)
                            };
                            list.push((*d, e));
                        }
                        direct.push((base, env));
                        lists.push(list);
                    }
                    Ty::Inst(..) => {}
                    _ => {
                        // These say how a class is used and give it no members.
                        let name = def.bases.get(index).map(|b| self.text(b.name));
                        let marker = python
                            && matches!(
                                name.as_deref(),
                                Some("Generic" | "Protocol" | "ABC" | "NamedTuple" | "TypedDict")
                            );
                        if !marker {
                            lists.push(vec![outside.clone()]);
                        }
                    }
                }
            }
        }
        let mut out = vec![(at, self.empty.clone())];
        if !python {
            // Interfaces merged with this class, or its other declarations.
            for other in &def.also {
                if f.defs[*other as usize].kind != DefKind::Alias {
                    out.push(((at.0, *other), self.same_params(at, (at.0, *other))));
                }
            }
        }
        out.extend(self.declared_elsewhere(at));
        lists.push(direct);
        // The merge of C3: the first head that no other list still has further on.
        loop {
            lists.retain(|l| !l.is_empty());
            let good = lists.iter().map(|l| &l[0]).find(|(d, _)| {
                d.0 == OUTSIDE || !lists.iter().any(|l| l[1..].iter().any(|(o, _)| o == d))
            });
            let Some(next) = good.or(lists.first().map(|l| &l[0])).cloned() else {
                break;
            };
            for list in &mut lists {
                if list.first().is_some_and(|(d, _)| *d == next.0) {
                    list.remove(0);
                }
            }
            out.push(next);
            if out.len() > 200 {
                break;
            }
        }
        if python && !f.library {
            if let Some(object) = self.library_def(self.builtins, "object") {
                out.push((object, self.empty.clone()));
            }
        }
        out
    }

    /// Members named `name` that a class, or one it inherits from, declares.
    fn class_members(
        &mut self,
        at: At,
        env: &Env,
        name: Sym,
        on_class: bool,
        skip: usize,
    ) -> Vec<Hit> {
        let line = self.linear(at);
        let mut empty_so_far: Vec<Hit> = Vec::new();
        for (place, (class, own)) in line.iter().skip(skip).enumerate() {
            if class.0 == OUTSIDE {
                return vec![self.plain(Slot::Outside)];
            }
            let f = self.file(class.0);
            let def = &f.defs[class.1 as usize];
            let python = f.lang == Lang::Py;
            let mut found: Vec<Hit> = Vec::new();
            let (mut declared, mut only_none) = (false, true);
            let mut merged: Option<Env> = None;
            for member in def.members.iter().filter(|m| m.name == Some(name)) {
                let instance_field =
                    !member.is_static && matches!(member.kind, MemberKind::Field(_));
                let hidden = if python {
                    on_class && instance_field
                } else {
                    member.is_static != on_class && def.kind != DefKind::Enum
                };
                if hidden {
                    continue;
                }
                let env = match &merged {
                    Some(env) => env.clone(),
                    None => {
                        let env = self.merge(own, env, true, 0);
                        merged = Some(env.clone());
                        env
                    }
                };
                match &member.kind {
                    MemberKind::Def(d) => {
                        // Python: a later `def` of a name replaces an earlier one, unless they are overloads or a
                        // property and its setter.
                        if python
                            && !found.is_empty()
                            && f.defs[*d as usize].accessor == Accessor::None
                        {
                            let overloads = f.defs[*d as usize]
                                .also
                                .iter()
                                .any(|o| self.is_overload(&f, *o));
                            if !overloads {
                                found.clear();
                            }
                        }
                        only_none = false;
                        found.push(Hit {
                            slot: Slot::Def((class.0, *d)),
                            env,
                        });
                    }
                    MemberKind::Field(var) => {
                        // What a class declares counts before what its methods assign.
                        let typed = var.ty.is_some();
                        let method = |h: &Hit| matches!(h.slot, Slot::Def(_));
                        if python && instance_field && found.iter().any(method) {
                            continue;
                        }
                        if declared && !typed {
                            continue;
                        }
                        if typed && !declared && python {
                            found.retain(|h| matches!(h.slot, Slot::Def(_)));
                        }
                        declared |= typed;
                        only_none &= var.value.is_some_and(|v| {
                            matches!(f.exprs[v as usize].kind, Expr::Prim(Prim::Null))
                        });
                        if def.kind == DefKind::Enum || python && on_class && self.is_enum(at) {
                            let inst = Ty::Inst(at, self.empty.clone());
                            found.push(self.plain(Slot::Type(inst)));
                            continue;
                        }
                        // A field that holds a function or class of its own is that function.
                        let own_def = var.value.and_then(|v| match f.exprs[v as usize].kind {
                            Expr::Def(d)
                                if var.path.is_empty() && f.defs[d as usize].name.is_some() =>
                            {
                                Some(d)
                            }
                            _ => None,
                        });
                        let slot = match own_def {
                            Some(d) => Slot::Def((class.0, d)),
                            None => {
                                let mut var = var.clone();
                                // Another method may meet whatever the declaration allows, not only what this one assigns.
                                let stated = var.ty.filter(|_| python);
                                if let Some(Ty::Inst(..)) =
                                    stated.map(|t| self.node_type(class.0, t))
                                {
                                    var.value = None;
                                }
                                Slot::Var(class.0, var, member.at)
                            }
                        };
                        found.push(Hit { slot, env });
                    }
                    _ => {}
                }
            }
            if !found.is_empty() {
                // Python: what a base declares counts before what this one only assigns.
                let assigned = |h: &Hit| matches!(&h.slot, Slot::Var(_, v, _) if v.ty.is_none());
                if python && !declared && !f.library && found.iter().all(assigned) {
                    let above = place + skip + 1;
                    if let Some(better) = self.declared_above(at, env, name, on_class, above) {
                        return better;
                    }
                }
                // Python: `x = None` in one class and a value in one it inherits from: keep looking for the value.
                if python && only_none && !declared {
                    if empty_so_far.is_empty() {
                        empty_so_far = found;
                    }
                    continue;
                }
                return found;
            }
            if def.kind == DefKind::Function || def.kind == DefKind::Class && f.is_js {
                let more = self.added_members(&f, *class, name, !on_class);
                if !more.is_empty() {
                    return more;
                }
            }
            if def.kind == DefKind::Namespace && on_class {
                let scope = def.scope;
                let more = self.bound(
                    class.0,
                    scope,
                    name,
                    Space::Any,
                    (u32::MAX, scope),
                    &mut HashSet::new(),
                );
                if !more.is_empty() {
                    return more;
                }
            }
        }
        empty_so_far
    }

    /// A method, property or annotated field of that name further up, if the classes between are known.
    fn declared_above(
        &mut self,
        at: At,
        env: &Env,
        name: Sym,
        on_class: bool,
        skip: usize,
    ) -> Option<Vec<Hit>> {
        let line = self.linear(at);
        let named = |p: &Self, class: At| {
            class.0 != OUTSIDE && p.def(class).members.iter().any(|m| m.name == Some(name))
        };
        let next = line[skip.min(line.len())..]
            .iter()
            .take_while(|(c, _)| c.0 != OUTSIDE && !self.is_lib(c.0))
            .position(|(c, _)| named(self, *c))?;
        let found = self.class_members(at, env, name, on_class, skip + next);
        let declared = |h: &Hit| match &h.slot {
            Slot::Def(_) => true,
            Slot::Var(_, v, _) => v.ty.is_some(),
            _ => false,
        };
        (!found.is_empty() && found.iter().all(declared)).then_some(found)
    }

    pub(crate) fn is_overload(&self, f: &File, def: DefId) -> bool {
        let def = &f.defs[def as usize];
        !def.has_body
            || def
                .decorators
                .iter()
                .any(|d| self.last_name(f, *d).as_deref() == Some("overload"))
    }

    pub(crate) fn is_enum(&mut self, at: At) -> bool {
        self.linear(at)
            .iter()
            .any(|(d, _)| d.0 != OUTSIDE && self.is_library(*d, "Enum"))
    }

    /// `F.prototype.m = …`, `F.m = …` and, in JavaScript, `this.x = …` inside `F`.
    fn added_members(&mut self, f: &Rc<File>, at: At, name: Sym, instance: bool) -> Vec<Hit> {
        let own = match self.def(at).kind {
            DefKind::Class => Ty::Class(at, self.empty.clone()),
            _ => Ty::Func(at, self.empty.clone()),
        };
        let mut out = Vec::new();
        for added in &f.added {
            let object = &f.exprs[added.object as usize];
            let whole = instance && added.name == self.s.prototype && !added.prototype;
            if added.name != name && !whole {
                continue;
            }
            match object.kind {
                Expr::Name(_) if whole => {
                    // `F.prototype = { m() {} }`
                    if self.expr_type(at.0, added.object) == own {
                        let ty = self.expr_type(at.0, added.value);
                        let found = self.find(&ty, name);
                        out.extend(found.into_iter().filter(|h| !self.is_from_library(h)));
                    }
                }
                Expr::Name(_) if added.prototype == instance => {
                    if self.expr_type(at.0, added.object) == own {
                        out.push(self.plain(value_slot(f, at.0, added.value)));
                    }
                }
                Expr::This
                    if instance
                        && f.is_js
                        && !whole
                        && self.this_type(f, at.0, object.scope)
                            == Ty::Inst(at, self.empty.clone()) =>
                {
                    out.push(self.plain(value_slot(f, at.0, added.value)));
                }
                _ => {}
            }
        }
        out.truncate(4);
        out
    }

    /// All declarations a member access can reach, given the type of the object.
    pub(crate) fn find(&mut self, ty: &Ty, name: Sym) -> Vec<Hit> {
        if !self.step(1) {
            return Vec::new();
        }
        match ty {
            Ty::Unknown => Vec::new(),
            Ty::Outside => vec![self.plain(Slot::Outside)],
            Ty::Inst(at, env) => {
                let receiver = self.with(env, vec![(RECEIVER, ty.clone())]);
                let found = self.class_members(*at, &receiver, name, false, 0);
                if !found.is_empty() || self.is_py(at.0) {
                    return found;
                }
                let signature = self.index_signature(ty);
                if signature != Ty::Unknown {
                    return vec![self.plain(Slot::Type(signature))];
                }
                self.library_member(Lang::Ts, "Object", name)
            }
            Ty::Class(at, _) if self.is_package_block(*at) => {
                self.of_package(*at, name, Space::Any, &mut HashSet::new())
            }
            Ty::Class(at, env) => {
                let python = self.is_py(at.0);
                if name == self.s.prototype && !python {
                    return vec![self.plain(Slot::Type(Ty::Inst(*at, env.clone())))];
                }
                let receiver = self.with(env, vec![(RECEIVER, ty.clone())]);
                let found = self.class_members(*at, &receiver, name, true, 0);
                if !found.is_empty() {
                    return found;
                }
                if python {
                    self.library_member(Lang::Py, "type", name)
                } else {
                    self.function_member(ty, name)
                }
            }
            Ty::Super(at) => {
                let env = Rc::new(vec![(RECEIVER, Ty::This(*at))]);
                self.class_members(*at, &env, name, false, 1)
            }
            Ty::Func(at, env) => {
                let f = self.file(at.0);
                if f.lang == Lang::Py {
                    return self.library_member(Lang::Py, "_Function", name);
                }
                let found = self.added_members(&f, *at, name, false);
                if !found.is_empty() {
                    return found;
                }
                if name == self.s.prototype {
                    return vec![self.plain(Slot::Type(Ty::Inst(*at, env.clone())))];
                }
                // A namespace merged with the function.
                for other in &f.defs[at.1 as usize].also {
                    if f.defs[*other as usize].kind == DefKind::Namespace {
                        let found = self.class_members((at.0, *other), env, name, true, 0);
                        if !found.is_empty() {
                            return found;
                        }
                    }
                }
                self.function_member(ty, name)
            }
            Ty::Module(file) => self.exported(*file, name, Space::Any, &mut HashSet::new()),
            Ty::Folder(dir) => {
                let dir = self.text(*dir);
                self.submodule(&dir, name)
            }
            Ty::Obj(file, expr, env) => self.object_member(ty, *file, *expr, env, name),
            Ty::Union(all) => {
                let mut out: Vec<Hit> = Vec::new();
                for one in all.iter() {
                    if !matches!(one, Ty::Prim(Prim::Null | Prim::Void | Prim::Never)) {
                        out.extend(self.find(one, name));
                    }
                }
                if out.iter().any(|h| !matches!(h.slot, Slot::Outside)) {
                    out.retain(|h| !matches!(h.slot, Slot::Outside));
                }
                out.truncate(MAX_UNION);
                out
            }
            Ty::Inter(all) => {
                let (mut outside, mut general) = (false, Vec::new());
                for one in all.iter() {
                    let found = self.find(one, name);
                    match found.first() {
                        None => {}
                        Some(Hit {
                            slot: Slot::Outside,
                            ..
                        }) => outside = true,
                        Some(hit) if self.is_from_library(hit) => general = found,
                        _ => return found,
                    }
                }
                if general.is_empty() && outside {
                    return vec![self.plain(Slot::Outside)];
                }
                general
            }
            Ty::Tuple(all) => {
                let inner = self.items(ty, false);
                let python = all.iter().any(|t| match t {
                    Ty::Inst(at, _) | Ty::Class(at, _) | Ty::Func(at, _) => self.is_py(at.0),
                    _ => false,
                });
                let whole = if python {
                    self.library_inst(Lang::Py, "tuple", vec![inner])
                } else {
                    self.list_of(Lang::Ts, inner)
                };
                self.find(&whole, name)
            }
            Ty::Str(_) | Ty::Prim(_) | Ty::Int(_) => {
                // One set of primitives serves both languages, so both libraries are asked.
                let (script, python) = match ty {
                    Ty::Str(_) | Ty::Prim(Prim::Str) => ("String", "str"),
                    Ty::Int(_) | Ty::Prim(Prim::Num) => ("Number", "int"),
                    Ty::Prim(Prim::Bool) => ("Boolean", "bool"),
                    Ty::Prim(Prim::Regex) => ("RegExp", "object"),
                    Ty::Prim(Prim::Bytes) => ("Object", "bytes"),
                    Ty::Prim(Prim::Symbol) => ("Symbol", "object"),
                    Ty::Prim(Prim::BigInt) => ("BigInt", "int"),
                    Ty::Prim(Prim::Object) => ("Object", "object"),
                    _ => return Vec::new(),
                };
                let found = self.library_member(Lang::Ts, script, name);
                if found.is_empty() {
                    self.library_member(Lang::Py, python, name)
                } else {
                    found
                }
            }
            Ty::Param(key) => match self.bound_of(*key) {
                Some(bound) if bound != *ty => self.find(&bound, name),
                _ => Vec::new(),
            },
            Ty::This(at) => {
                let env = Rc::new(vec![(RECEIVER, ty.clone())]);
                let found = self.class_members(*at, &env, name, false, 0);
                if found.is_empty() {
                    let inst = Ty::Inst(*at, self.empty.clone());
                    return self.find(&inst, name);
                }
                found
            }
            Ty::ThisClass(at) => {
                let env = Rc::new(vec![(RECEIVER, Ty::This(*at))]);
                self.class_members(*at, &env, name, true, 0)
            }
            Ty::Lazy(file, node, env) => {
                let f = self.file(*file);
                if let TypeNode::Mapped(key, _, value, _) = &f.types[*node as usize].kind {
                    let key = ((*file, TYPE_VAR | *key), 2);
                    let own = self.with(env, vec![(key, Ty::Str(name))]);
                    let ty = self.forced(*file, *value, &own);
                    return if ty == Ty::Unknown {
                        Vec::new()
                    } else {
                        vec![self.plain(Slot::Type(ty))]
                    };
                }
                match self.forced(*file, *node, env) {
                    Ty::Lazy(..) => Vec::new(),
                    other => self.find(&other, name),
                }
            }
            Ty::Rest(inner) => self.find(inner, name),
        }
    }

    fn object_member(
        &mut self,
        ty: &Ty,
        file: FileId,
        expr: ExprId,
        env: &Env,
        name: Sym,
    ) -> Vec<Hit> {
        let f = self.file(file);
        let Expr::Object(props) = &f.exprs[expr as usize].kind else {
            return Vec::new();
        };
        for prop in props.iter().rev() {
            if prop.spread {
                let inner = self.expr_type(file, prop.value);
                let inner = self.subst(&inner, env, 0);
                let found = self.find(&inner, name);
                if found
                    .iter()
                    .any(|h| !matches!(h.slot, Slot::Outside) && !self.is_from_library(h))
                {
                    return found;
                }
            } else if prop.name == Some(name) {
                let env = self.with(env, vec![(RECEIVER, ty.clone())]);
                return vec![Hit {
                    slot: value_slot(&f, file, prop.value),
                    env,
                }];
            }
        }
        // `api.extra = function () {}` after the literal.
        for added in f.added.iter().filter(|a| a.name == name && !a.prototype) {
            if matches!(f.exprs[added.object as usize].kind, Expr::Name(_))
                && self.expr_type(file, added.object) == *ty
            {
                return vec![self.plain(value_slot(&f, file, added.value))];
            }
        }
        if props.iter().any(|p| p.spread) {
            return Vec::new();
        }
        self.library_member(Lang::Ts, "Object", name)
    }

    /// A member of the library class that all functions share. `bind` gives back what it is called on.
    fn function_member(&mut self, ty: &Ty, name: Sym) -> Vec<Hit> {
        let mut found = self.library_member(Lang::Ts, "Function", name);
        for hit in &mut found {
            hit.env = Rc::new(vec![(RECEIVER, ty.clone())]);
        }
        found
    }

    fn library_member(&mut self, lang: Lang, class: &str, name: Sym) -> Vec<Hit> {
        let file = if lang == Lang::Py {
            self.builtins
        } else {
            self.script
        };
        match self.library_def(file, class) {
            Some(at) => {
                let env = self.empty.clone();
                self.class_members(at, &env, name, false, 0)
            }
            None => Vec::new(),
        }
    }

    /// Members looked up on instances of a class, for constructors.
    pub(crate) fn declared(&mut self, at: At, env: &Env, name: Sym) -> Option<(At, Env)> {
        self.class_members(at, env, name, false, 0)
            .into_iter()
            .find_map(|h| match h.slot {
                Slot::Def(found) => Some((found, h.env)),
                _ => None,
            })
    }

    /// `T extends B`, `TypeVar("T", bound=B)`
    pub(crate) fn bound_of(&mut self, key: Key) -> Option<Ty> {
        let ((file, def), index) = key;
        if file >= OUTSIDE - 1 || index >= IMPLICIT {
            return None;
        }
        if def & TYPE_VAR == 0 {
            let bound = self
                .def((file, def))
                .type_params
                .get(index as usize)?
                .bound?;
            return Some(self.node_type(file, bound));
        }
        if !self.is_py(file) {
            return None;
        }
        let f = self.file(file);
        let at = def & !TYPE_VAR;
        let value = f.scopes[0]
            .names
            .values()
            .flatten()
            .find_map(|b| match &b.kind {
                Bind::Var(var) if b.at == at => var.value,
                _ => None,
            })?;
        let Expr::Call(_, args, _, _) = &f.exprs[value as usize].kind else {
            return None;
        };
        let bound = args
            .iter()
            .find(|a| a.name.is_some_and(|n| &*self.text(n) == "bound"))?;
        Some(self.value_as_type(file, bound.value))
    }

    // ------------------------------------------------------------ containers

    /// What a loop over a value gives.
    pub(crate) fn items(&mut self, ty: &Ty, is_async: bool) -> Ty {
        match ty {
            Ty::Outside => Ty::Outside,
            Ty::Tuple(all) => {
                let mut parts = Vec::new();
                for one in all.iter() {
                    parts.push(match one {
                        Ty::Rest(inner) => self.items(inner, false),
                        other => other.clone(),
                    });
                }
                union_of(parts)
            }
            Ty::Union(all) => {
                let parts = all.iter().map(|t| self.items(t, is_async)).collect();
                union_of(parts)
            }
            Ty::Str(_) | Ty::Prim(Prim::Str) => Ty::Prim(Prim::Str),
            Ty::Class(at, env) if self.is_enum(*at) => Ty::Inst(*at, env.clone()),
            Ty::Inst(at, _) | Ty::This(at) if self.is_py(at.0) => {
                let names = if is_async {
                    ["__aiter__", "__anext__"]
                } else {
                    ["__iter__", "__next__"]
                };
                let [start, next] = names.map(|n| self.names.id(n));
                let iterator = self.called_member(ty, start);
                if iterator == Ty::Unknown {
                    // The old protocol: `__getitem__` with numbers.
                    return self.called_member(ty, self.s.index);
                }
                if let Some(first) = self.library_argument(&iterator, "Iterator") {
                    return first;
                }
                let found = self.called_member(&iterator, next);
                if is_async {
                    self.awaited(&found, 0)
                } else {
                    found
                }
            }
            Ty::Inst(..) | Ty::This(_) | Ty::Param(_) | Ty::Inter(_) | Ty::Lazy(..) => {
                if is_async {
                    let iterator = self.called_member(ty, self.s.async_iterator);
                    if iterator != Ty::Unknown {
                        return self.next_value(&iterator, true);
                    }
                }
                let iterator = self.called_member(ty, self.s.iterator);
                let found = self.next_value(&iterator, false);
                if found == Ty::Unknown {
                    return self.index_signature(ty);
                }
                if is_async {
                    self.awaited(&found, 0)
                } else {
                    found
                }
            }
            _ => Ty::Unknown,
        }
    }

    /// First type argument of a library class that a type is or extends.
    pub(crate) fn library_argument(&mut self, ty: &Ty, name: &str) -> Option<Ty> {
        let Ty::Inst(at, env) = ty else { return None };
        for (class, own) in self.linear(*at).iter() {
            if class.0 != OUTSIDE && self.is_library(*class, name) {
                let own = if class == at {
                    env.clone()
                } else {
                    self.merge(own, env, false, 0)
                };
                let key = self.own_params(*class).first().copied()?;
                return own.iter().find(|(k, _)| *k == key).map(|(_, t)| t.clone());
            }
        }
        None
    }

    fn next_value(&mut self, iterator: &Ty, is_async: bool) -> Ty {
        if matches!(iterator, Ty::Outside | Ty::Unknown) {
            return iterator.clone();
        }
        for name in ["Iterator", "AsyncIterator"] {
            if let Some(found) = self.library_argument(iterator, name) {
                return found;
            }
        }
        let next = self.called_member(iterator, self.names.id("next"));
        let next = if is_async {
            self.awaited(&next, 0)
        } else {
            next
        };
        self.member_type(&next, self.names.id("value"))
    }

    pub(crate) fn element(&mut self, ty: &Ty, index: u32) -> Ty {
        match ty {
            Ty::Tuple(all) => {
                for (place, one) in all.iter().enumerate() {
                    if let Ty::Rest(inner) = one {
                        return self.items(inner, false);
                    }
                    if place as u32 == index {
                        return one.clone();
                    }
                }
                if index == u32::MAX {
                    union_of(all.to_vec())
                } else {
                    Ty::Unknown
                }
            }
            Ty::Union(all) => {
                let parts = all.iter().map(|t| self.element(t, index)).collect();
                union_of(parts)
            }
            Ty::Inst(at, _) if self.is_py(at.0) && !self.is_lib(at.0) => {
                // `NamedTuple`: the fields in order.
                let def = self.def(*at);
                if def
                    .bases
                    .iter()
                    .any(|b| &*self.text(b.name) == "NamedTuple")
                {
                    let name = def
                        .members
                        .iter()
                        .filter(|m| matches!(&m.kind, MemberKind::Field(v) if v.ty.is_some()))
                        .filter_map(|m| m.name)
                        .nth(index as usize);
                    if let Some(name) = name {
                        return self.member_type(ty, name);
                    }
                }
                self.items(ty, false)
            }
            _ => self.items(ty, false),
        }
    }

    pub(crate) fn awaited(&mut self, ty: &Ty, depth: u32) -> Ty {
        if depth > 4 {
            return ty.clone();
        }
        match ty {
            Ty::Union(all) => {
                let parts = all.iter().map(|t| self.awaited(t, depth + 1)).collect();
                union_of(parts)
            }
            Ty::Inst(at, _) => {
                if let Some(inner) = self.library_argument(ty, "PromiseLike") {
                    return self.awaited(&inner, depth + 1);
                }
                if let Some(inner) = self.library_argument(ty, "Awaitable") {
                    return inner;
                }
                if !self.is_py(at.0) {
                    return ty.clone();
                }
                match self.called_member(ty, self.names.id("__await__")) {
                    Ty::Inst(d, env) if self.is_library(d, "Generator") => {
                        env.get(2).map_or(Ty::Unknown, |(_, t)| t.clone())
                    }
                    _ => Ty::Unknown,
                }
            }
            _ => ty.clone(),
        }
    }
}
