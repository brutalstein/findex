//! Functions: parameters, results, overloads and type arguments.

use crate::infer::*;
use crate::ir::*;
use std::rc::Rc;

/// A call's arguments, in the file that writes them.
#[derive(Clone, Copy)]
pub(crate) struct Given<'a> {
    pub file: FileId,
    pub args: &'a [Arg],
    pub types: &'a [Ty],
    pub new: bool,
    /// The argument whose own expected type is asked for.
    pub skip: Option<u32>,
}

const NOTHING: Given<'static> = Given {
    file: 0,
    args: &[],
    types: &[],
    new: false,
    skip: None,
};

impl Program {
    pub(crate) fn called_member(&mut self, ty: &Ty, name: Sym) -> Ty {
        let hits = self.find(ty, name);
        if hits.is_empty() {
            return Ty::Unknown;
        }
        let member = self.hits_type(&hits);
        self.result_of(&member)
    }

    /// The result of calling a value without looking at arguments.
    pub(crate) fn result_of(&mut self, ty: &Ty) -> Ty {
        self.applied(ty, NOTHING, 0)
    }

    /// An instance of a class value.
    pub(crate) fn made_by(&mut self, class: &Ty, args: Vec<Ty>) -> Ty {
        match class {
            Ty::Class(at, env) => {
                if args.is_empty() {
                    return Ty::Inst(*at, env.clone());
                }
                let own = self.arguments(*at, args);
                Ty::Inst(*at, own)
            }
            Ty::Outside => Ty::Outside,
            Ty::Func(at, env) if self.files[at.0 as usize].is_js => Ty::Inst(*at, env.clone()),
            Ty::Inst(at, env) => {
                // An interface with a construct signature.
                for (d, own) in self.linear(*at).iter() {
                    if d.0 == OUTSIDE {
                        return Ty::Outside;
                    }
                    let f = self.file(d.0);
                    for member in &f.defs[d.1 as usize].members {
                        if let MemberKind::New(signature) = member.kind {
                            let own = self.merge(own, env, true, 0);
                            let ret = self.return_type((d.0, signature));
                            let given = self.arguments((d.0, signature), args);
                            let ret = self.subst(&ret, &given, 0);
                            return self.subst(&ret, &own, 0);
                        }
                    }
                }
                Ty::Unknown
            }
            Ty::Union(all) | Ty::Inter(all) => {
                let parts = all.iter().map(|t| self.made_by(t, args.clone())).collect();
                union_of(parts)
            }
            Ty::ThisClass(at) => Ty::This(*at),
            Ty::Param(key) => match self.bound_of(*key) {
                Some(bound) if bound != *class => self.made_by(&bound, args),
                _ => Ty::Unknown,
            },
            _ => Ty::Unknown,
        }
    }

    // ------------------------------------------------------------ parameters

    pub(crate) fn param_type(&mut self, at: At, index: u32) -> Ty {
        self.ask(Ask::Param(at, index), |p| p.param_of(at, index))
    }

    fn param_of(&mut self, at: At, index: u32) -> Ty {
        let f = self.file(at.0);
        let def = &f.defs[at.1 as usize];
        let Some(param) = def.params.get(index as usize) else {
            return Ty::Unknown;
        };
        let python = f.lang == Lang::Py;
        if let Some(ty) = param.ty {
            let ty = self.node_type(at.0, ty);
            if python && param.rest {
                return self.library_inst(Lang::Py, "tuple", vec![ty]);
            }
            if python && param.kwargs {
                return self.library_inst(Lang::Py, "dict", vec![Ty::Prim(Prim::Str), ty]);
            }
            return ty;
        }
        if let (true, 0, This::Def(class), false) = (python, index, def.this, def.is_static) {
            let metaclass = f.defs[class as usize]
                .bases
                .iter()
                .any(|b| matches!(&*self.text(b.name), "type" | "ABCMeta" | "EnumMeta"));
            return if def.is_class_method && !metaclass {
                Ty::ThisClass((at.0, class))
            } else {
                Ty::This((at.0, class))
            };
        }
        if !matches!(def.context, Context::None) {
            let expected = self.expected(at.0, def.context);
            if let Some(found) = self.expected_param(&expected, index, param.rest) {
                if found != Ty::Unknown {
                    return found;
                }
            }
        }
        if python {
            if param.rest || param.kwargs {
                return Ty::Unknown;
            }
            if let Some(found) = self.inherited_param(&f, at, param) {
                return found;
            }
        }
        if let Some(default) = param.default {
            match self.expr_type(at.0, default) {
                Ty::Unknown | Ty::Prim(Prim::Null | Prim::Void) => {}
                Ty::Str(_) => return Ty::Prim(Prim::Str),
                Ty::Int(_) => return Ty::Prim(Prim::Num),
                other => return other,
            }
        }
        Ty::Param((at, IMPLICIT + index))
    }

    /// A Python method takes its parameters' types from the one it overrides.
    fn inherited_param(&mut self, f: &File, at: At, param: &Param) -> Option<Ty> {
        let def = &f.defs[at.1 as usize];
        let (This::Def(class), Some(name), Some(own)) = (def.this, def.name, param.name) else {
            return None;
        };
        for (base, env) in self.linear((at.0, class)).iter().skip(1) {
            if base.0 == OUTSIDE {
                return None;
            }
            let b = self.file(base.0);
            let method = b.defs[base.1 as usize]
                .members
                .iter()
                .find_map(|m| match m.kind {
                    MemberKind::Def(d) if m.name == Some(name) => Some(d),
                    _ => None,
                });
            if let Some(method) = method {
                let params = &b.defs[method as usize].params;
                let place = params
                    .iter()
                    .position(|p| p.name == Some(own) && p.ty.is_some())?;
                let ty = self.param_type((base.0, method), place as u32);
                return Some(self.subst(&ty, env, 0));
            }
        }
        None
    }

    fn expected_param(&mut self, expected: &Ty, index: u32, rest: bool) -> Option<Ty> {
        match expected {
            Ty::Func(at, env) => {
                let params = &self.def(*at).params;
                let mut place = index as usize;
                if place >= params.len() {
                    if !params.last().is_some_and(|p| p.rest) {
                        return None;
                    }
                    place = params.len() - 1;
                }
                let spread = params[place].rest;
                if params[place].ty.is_none() && matches!(self.def(*at).context, Context::None)
                    || rest && !spread
                {
                    return None;
                }
                let ty = self.param_type(*at, place as u32);
                let ty = self.subst(&ty, env, 0);
                let ty = if spread && !rest {
                    self.element(&ty, index - place as u32)
                } else {
                    ty
                };
                Some(match ty {
                    // A type parameter that nothing decided says nothing.
                    Ty::Param(((_, def), i)) if i >= IMPLICIT || def & TYPE_VAR != 0 => Ty::Unknown,
                    other => other,
                })
            }
            Ty::Union(all) => {
                let parts: Vec<Ty> = all
                    .iter()
                    .filter_map(|t| self.expected_param(t, index, rest))
                    .collect();
                (!parts.is_empty()).then(|| union_of(parts))
            }
            Ty::Inter(all) => all.iter().find_map(|t| self.expected_param(t, index, rest)),
            Ty::Inst(..) => {
                let (signature, env) = self.signature(expected, NOTHING)?;
                self.expected_param(&Ty::Func(signature, env), index, rest)
            }
            Ty::Lazy(file, node, env) => match self.forced(*file, *node, env) {
                Ty::Lazy(..) => None,
                other => self.expected_param(&other, index, rest),
            },
            Ty::Outside => Some(Ty::Outside),
            Ty::Param(key) => match self.bound_of(*key)? {
                Ty::Param(_) => None,
                bound => self.expected_param(&bound, index, rest),
            },
            _ => None,
        }
    }

    /// The type an expression's surroundings expect of it.
    pub(crate) fn expected(&mut self, file: FileId, context: Context) -> Ty {
        let of = |p: &mut Self, e: ExprId| {
            let inner = p.files[file as usize].exprs[e as usize].context;
            if matches!(inner, Context::None) {
                return Ty::Unknown;
            }
            p.ask(Ask::Context(file, e), |p| p.expected(file, inner))
        };
        match context {
            Context::None => Ty::Unknown,
            Context::Typed(ty) => self.node_type(file, ty),
            Context::Through(e) => of(self, e),
            Context::Prop(object, name) => match of(self, object) {
                outer @ (Ty::Unknown | Ty::Outside) => outer,
                outer => self.member_type(&outer, name),
            },
            Context::Element(list, index) => match of(self, list) {
                outer @ (Ty::Unknown | Ty::Outside) => outer,
                outer => self.element(&outer, index),
            },
            Context::Return(def) => {
                let d = self.def((file, def));
                let (is_async, context) = (d.is_async, d.context);
                let ty = match d.ret {
                    Some(ret) => self.node_type(file, ret),
                    None => match self.expected(file, context) {
                        expected @ (Ty::Func(..) | Ty::Inst(..) | Ty::Union(_)) => {
                            self.result_of(&expected)
                        }
                        _ => Ty::Unknown,
                    },
                };
                if is_async {
                    self.awaited(&ty, 0)
                } else {
                    ty
                }
            }
            Context::Place(target) => {
                let mut parts = Vec::new();
                for hit in self.expr_hits(file, target) {
                    if let Slot::Var(at, Var { ty: Some(ty), .. }, _) = hit.slot {
                        parts.push(self.node_in(at, ty, &hit.env));
                    }
                }
                union_of(parts)
            }
            Context::Arg(call, index) => {
                let f = self.file(file);
                let Expr::Call(callee, args, types, new) = &f.exprs[call as usize].kind else {
                    return Ty::Unknown;
                };
                let function = self.expr_type(file, *callee);
                let types: Vec<Ty> = types.iter().map(|t| self.node_type(file, *t)).collect();
                let given = Given {
                    file,
                    args,
                    types: &types,
                    new: *new,
                    skip: Some(index),
                };
                self.expected_arg(&function, given, index, call)
            }
        }
    }

    fn expected_arg(&mut self, function: &Ty, given: Given, index: u32, call: ExprId) -> Ty {
        match function {
            Ty::Outside => return Ty::Outside,
            Ty::Union(all) | Ty::Inter(all) => {
                let parts = all
                    .iter()
                    .map(|t| self.expected_arg(t, given, index, call))
                    .collect();
                return union_of(parts);
            }
            _ => {}
        }
        let Some((at, env)) = self.signature(function, given) else {
            return Ty::Unknown;
        };
        let Some((place, rest)) = self.filled(at, given.args, index as usize) else {
            return Ty::Unknown;
        };
        let mut bindings = self.inferred(at, &env, given);
        // `const a: A<B> = make(x => …)`: what the result has to be decides parameters that no argument does.
        let own = self.def(at).type_params.len() as u32;
        if (0..own).any(|i| !bindings.iter().any(|(k, _)| *k == (at, i))) {
            let wanted = self.expected(given.file, Context::Through(call));
            if !matches!(wanted, Ty::Unknown | Ty::Outside) {
                let ret = self.return_type(at);
                let ret = self.subst(&ret, &env, 0);
                let mut more = Vec::new();
                self.unify(&ret, &wanted, &mut more, 0);
                more.retain(|(k, t)| k.0 == at && !matches!(t, Ty::Param(_)));
                bindings = self.with(&Rc::new(more), bindings.to_vec());
            }
        }
        let ty = self.param_type(at, place);
        let ty = self.subst(&ty, &env, 0);
        let ty = self.subst(&ty, &bindings, 0);
        if rest && !self.is_py(at.0) {
            self.element(&ty, index - place)
        } else {
            ty
        }
    }

    /// Which parameter an argument fills, and whether that parameter takes all the rest.
    fn filled(&self, at: At, args: &[Arg], index: usize) -> Option<(u32, bool)> {
        let params = &self.def(at).params;
        if let Some(name) = args.get(index).and_then(|a| a.name) {
            return params
                .iter()
                .position(|p| p.name == Some(name))
                .map(|i| (i as u32, false));
        }
        let before = args[..index.min(args.len())]
            .iter()
            .filter(|a| a.name.is_none())
            .count();
        let place = before + usize::from(self.takes_self(at));
        match params.get(place) {
            Some(p) if !p.keyword_only && !p.kwargs => Some((place as u32, p.rest)),
            _ => params
                .iter()
                .position(|p| p.rest)
                .filter(|r| *r <= place)
                .map(|r| (r as u32, true)),
        }
    }

    /// Python methods take their object first; calls do not write it.
    fn takes_self(&self, at: At) -> bool {
        let def = self.def(at);
        self.is_py(at.0)
            && matches!(def.this, This::Def(_))
            && !def.is_static
            && def.kind == DefKind::Method
    }

    // ------------------------------------------------------------ signatures

    /// The signature of a callable value that fits the arguments best.
    pub(crate) fn signature(&mut self, function: &Ty, given: Given) -> Option<(At, Env)> {
        match function {
            Ty::Func(at, env) => Some((self.overload(*at, given), env.clone())),
            Ty::Class(at, env) => {
                let name = if self.is_py(at.0) {
                    "__init__"
                } else {
                    "constructor"
                };
                let (made, env) = self.declared(*at, env, self.names.id(name))?;
                Some((self.overload(made, given), env))
            }
            Ty::Inst(at, env) if self.is_py(at.0) => {
                let env = self.with(env, vec![(RECEIVER, function.clone())]);
                let (call, env) = self.declared(*at, &env, self.s.call)?;
                Some((self.overload(call, given), env))
            }
            Ty::Inst(at, env) => {
                for (d, own) in self.linear(*at).iter() {
                    if d.0 == OUTSIDE {
                        return None;
                    }
                    let f = self.file(d.0);
                    let found: Vec<At> = f.defs[d.1 as usize]
                        .members
                        .iter()
                        .filter_map(|m| match m.kind {
                            MemberKind::Call(s) if !given.new => Some((d.0, s)),
                            MemberKind::New(s) if given.new => Some((d.0, s)),
                            _ => None,
                        })
                        .collect();
                    if !found.is_empty() {
                        let own = self.merge(own, env, true, 0);
                        return Some((self.best(&found, given), own));
                    }
                }
                None
            }
            Ty::Param(key) => match self.bound_of(*key)? {
                Ty::Param(_) => None,
                bound => self.signature(&bound, given),
            },
            Ty::Lazy(f, node, env) => match self.forced(*f, *node, env) {
                Ty::Lazy(..) => None,
                other => self.signature(&other, given),
            },
            Ty::Inter(all) | Ty::Union(all) => all.iter().find_map(|t| self.signature(t, given)),
            Ty::ThisClass(at) => {
                let class = Ty::Class(*at, self.empty.clone());
                self.signature(&class, given)
            }
            _ => None,
        }
    }

    fn overload(&mut self, at: At, given: Given) -> At {
        if self.def(at).also.is_empty() {
            return at;
        }
        let f = self.file(at.0);
        let function = |d: &DefId| {
            matches!(
                f.defs[*d as usize].kind,
                DefKind::Function | DefKind::Method | DefKind::Signature
            )
        };
        let mut all: Vec<DefId> = f.defs[at.1 as usize]
            .also
            .iter()
            .copied()
            .chain([at.1])
            .filter(function)
            .collect();
        all.sort_unstable();
        let python = f.lang == Lang::Py;
        let signatures: Vec<At> = all
            .iter()
            .filter(|d| {
                if python {
                    self.is_overload(&f, **d)
                } else {
                    !f.defs[**d as usize].has_body
                }
            })
            .map(|d| (at.0, *d))
            .collect();
        if signatures.is_empty() {
            return at;
        }
        self.best(&signatures, given)
    }

    fn best(&mut self, all: &[At], given: Given) -> At {
        if all.len() == 1 {
            return all[0];
        }
        let count = given.args.len();
        let spread = given.args.iter().any(|a| a.spread);
        let mut fallback: Option<(usize, At)> = None;
        for one in all {
            let own = usize::from(self.takes_self(*one));
            let params = &self.def(*one).params;
            let least = params[own.min(params.len())..]
                .iter()
                .filter(|p| !p.optional && !p.rest && !p.kwargs)
                .count();
            let endless = params.iter().any(|p| p.rest || p.kwargs);
            if !spread && (count < least || !endless && count > params.len().saturating_sub(own)) {
                continue;
            }
            let wrong = self.misfits(*one, given);
            if wrong == 0 {
                return *one;
            }
            if fallback.is_none_or(|(least, _)| wrong < least) {
                fallback = Some((wrong, *one));
            }
        }
        fallback.map_or(all[0], |(_, one)| one)
    }

    /// How many arguments a signature does not take.
    fn misfits(&mut self, at: At, given: Given) -> usize {
        let mut wrong = 0;
        // `def f(*, cls): …` needs `cls=` written out.
        if !given.args.iter().any(|a| a.spread) {
            let missing = |p: &&Param| {
                p.keyword_only
                    && !(p.optional || p.rest || p.kwargs)
                    && !given.args.iter().any(|a| a.name == p.name)
            };
            wrong += self.def(at).params.iter().filter(missing).count();
        }
        let count = given.args.iter().filter(|a| a.name.is_none()).count() as u32;
        for (i, arg) in given.args.iter().enumerate() {
            let Some((place, rest)) = self.filled(at, given.args, i) else {
                if arg.name.is_some() && !self.def(at).params.iter().any(|p| p.kwargs) {
                    wrong += 1;
                }
                continue;
            };
            let mut wanted = self.param_type(at, place);
            if rest {
                // `...handlers: [A, B]` takes exactly two.
                let Ty::Tuple(parts) = &wanted else { continue };
                if !parts.iter().any(|p| matches!(p, Ty::Rest(_)))
                    && count != place + parts.len() as u32
                {
                    return given.args.len() + 1;
                }
                wanted = self.element(&wanted, i as u32 - place);
            }
            if let Some(def) = self.files[given.file as usize].literal(arg.value) {
                let written = Ty::Func((given.file, def), self.empty.clone());
                let options = matches!(wanted, Ty::Inst(..))
                    && self.def((given.file, def)).kind != DefKind::Class
                    && self.fits(&wanted, &written) == Some(false);
                if options || matches!(wanted, Ty::Prim(_) | Ty::Str(_) | Ty::Int(_)) {
                    wrong += 1;
                }
                continue;
            }
            if Some(i as u32) == given.skip {
                continue;
            }
            let ty = self.expr_type(given.file, arg.value);
            if self.fits(&wanted, &ty) == Some(false) {
                wrong += 1;
            }
        }
        wrong
    }

    /// Could a value of type `given` be passed where `wanted` is asked? `None`: not known.
    pub(crate) fn fits(&mut self, wanted: &Ty, given: &Ty) -> Option<bool> {
        use Ty::*;
        match (wanted, given) {
            (Unknown | Outside | Param(_) | Lazy(..) | This(_), _) => None,
            (_, Unknown | Outside | Param(_) | Lazy(..) | This(_)) => None,
            (Union(all), _) => {
                let mut known = true;
                for one in all.iter() {
                    match self.fits(one, given) {
                        Some(true) => return Some(true),
                        None => known = false,
                        _ => {}
                    }
                }
                known.then_some(false)
            }
            (_, Union(all)) => {
                let answers: Vec<Option<bool>> = all.iter().map(|t| self.fits(wanted, t)).collect();
                let first = answers.first().copied().flatten();
                if answers.iter().all(|a| *a == first) {
                    first
                } else {
                    None
                }
            }
            (Inst(at, _), Inter(_))
                if self.def(*at).kind == DefKind::Interface && !self.is_lib(at.0) =>
            {
                self.shaped(wanted, given)
            }
            (_, Inter(all)) => {
                let mut known = Some(false);
                for one in all.iter() {
                    match self.fits(wanted, one) {
                        Some(true) => return Some(true),
                        Some(false) => {}
                        None => known = None,
                    }
                }
                known
            }
            (Str(a), Str(b)) => Some(a == b),
            (Int(a), Int(b)) => Some(a == b),
            (Prim(crate::ir::Prim::Str), Str(_)) | (Prim(crate::ir::Prim::Num), Int(_)) => {
                Some(true)
            }
            (Prim(a), Prim(b)) => {
                let empty = |p| matches!(p, crate::ir::Prim::Null | crate::ir::Prim::Void);
                Some(a == b || empty(*a) && empty(*b))
            }
            (
                Prim(crate::ir::Prim::Object),
                Inst(..) | Obj(..) | Tuple(_) | Func(..) | Class(..),
            ) => Some(true),
            (Prim(_) | Str(_) | Int(_), _) => Some(false),
            (Inst(at, _), Prim(_) | Str(_) | Int(_)) => {
                let prim = match given {
                    Str(_) => crate::ir::Prim::Str,
                    Int(_) => crate::ir::Prim::Num,
                    Prim(p) => *p,
                    _ => return None,
                };
                if !self.is_lib(at.0) {
                    // An interface may ask no more than a string has.
                    let open = self.def(*at).kind == DefKind::Interface
                        && !matches!(prim, crate::ir::Prim::Null | crate::ir::Prim::Void);
                    return if open { None } else { Some(false) };
                }
                let name = self.def(*at).name.map(|n| self.text(n));
                use crate::ir::Prim as P;
                Some(matches!(
                    (name.as_deref(), prim),
                    (
                        Some("str" | "String" | "Iterable" | "Sequence" | "ArrayLike"),
                        P::Str
                    ) | (
                        Some("int" | "float" | "complex" | "Number"),
                        P::Num | P::Bool
                    ) | (Some("bool" | "Boolean"), P::Bool)
                        | (Some("bytes" | "bytearray" | "Iterable"), P::Bytes)
                        | (Some("object" | "Hashable" | "Object"), _)
                        | (Some("RegExp"), P::Regex)
                ))
            }
            (Inst(a, _), Inst(b, _)) => {
                if self.derives(*b, *a) {
                    return Some(true);
                }
                if !self.is_lib(a.0) && !self.is_py(a.0) && !self.is_lib(b.0) {
                    if self.implements(*b, *a) {
                        return Some(true);
                    }
                    return self.shaped(wanted, given);
                }
                let nominal = |p: &Self, at: At| {
                    p.is_py(at.0) || p.def(at).kind == DefKind::Class || p.is_lib(at.0)
                };
                if !nominal(self, *a) || !nominal(self, *b) {
                    return None;
                }
                let protocol = self
                    .def(*a)
                    .bases
                    .iter()
                    .any(|x| &*self.text(x.name) == "Protocol");
                let outside = self.linear(*b).iter().any(|(d, _)| d.0 == OUTSIDE);
                (!protocol && !outside).then_some(false)
            }
            (Tuple(a), Tuple(b)) => {
                let rest = |all: &[Ty]| all.iter().any(|t| matches!(t, Rest(_)));
                if rest(b) || rest(&a[..a.len().saturating_sub(1)]) {
                    return None;
                }
                // `[A, ...infer Others]`
                let ends_open = rest(a);
                let least = a.len() - usize::from(ends_open);
                if b.len() < least || !ends_open && b.len() > least {
                    return Some(false);
                }
                let mut known = Some(true);
                for (x, y) in a[..least].iter().zip(b.iter()) {
                    match self.fits(x, y) {
                        Some(true) => {}
                        Some(false) => return Some(false),
                        None => known = None,
                    }
                }
                known
            }
            (Inst(at, _), Obj(file, expr, _)) => {
                let spread = match &self.files[*file as usize].exprs[*expr as usize].kind {
                    Expr::Object(props) => props.iter().any(|p| p.spread || p.name.is_none()),
                    _ => true,
                };
                let interface = self.def(*at).kind == DefKind::Interface && !self.is_lib(at.0);
                if interface && !spread {
                    self.shaped(wanted, given)
                } else {
                    None
                }
            }
            (Func(..), Func(..) | Class(..)) => Some(true),
            (Func(..), Inst(at, _)) => {
                let python = self.is_py(at.0);
                let mut callable = false;
                for (class, _) in self.linear(*at).iter() {
                    if class.0 == OUTSIDE {
                        return None;
                    }
                    let call = |m: &Member| {
                        matches!(m.kind, MemberKind::Call(_))
                            || python && m.name == Some(self.s.call)
                    };
                    callable |= self.def(*class).members.iter().any(call);
                }
                (!callable && !self.is_lib(at.0)).then_some(false)
            }
            (Func(..), Obj(..) | Prim(_) | Str(_) | Int(_) | Tuple(_)) => Some(false),
            (Inst(at, _), Tuple(_)) => {
                let name = self.def(*at).name.map(|n| self.text(n));
                self.is_lib(at.0).then(|| {
                    matches!(
                        name.as_deref(),
                        Some(
                            "Array"
                                | "Iterable"
                                | "ReadonlyArray"
                                | "ArrayLike"
                                | "tuple"
                                | "object"
                                | "Sequence"
                                | "Collection"
                        )
                    )
                })
            }
            (Inst(at, _), Func(..)) => {
                let (class, lib) = (self.def(*at).kind == DefKind::Class, self.is_lib(at.0));
                if class && !lib {
                    return Some(false);
                }
                // `f({ name: … })`: a plain function is no set of options.
                let mut plain = !lib && !self.is_py(at.0);
                for (one, _) in self.linear(*at).iter() {
                    plain &= one.0 != OUTSIDE && !self.is_lib(one.0);
                    plain = plain
                        && self.def(*one).members.iter().all(|m| {
                            let field = matches!(m.kind, MemberKind::Field(_) | MemberKind::Def(_));
                            let own = |n: Sym| matches!(&*self.text(n), "name" | "length");
                            field
                                && m.name.is_some_and(|n| {
                                    !own(n) || self.is_optional(&self.files[one.0 as usize], m)
                                })
                        });
                }
                let written = matches!(given, Func(f, _) if !self.is_lib(f.0));
                (plain && written).then_some(false)
            }
            _ => None,
        }
    }

    /// Does a class, or one it extends, say that it implements an interface?
    fn implements(&mut self, class: At, interface: At) -> bool {
        for (one, _) in self.linear(class).iter() {
            if one.0 == OUTSIDE || !self.def(*one).bases.iter().any(|b| b.implements) {
                continue;
            }
            for base in self.base_types(*one, true) {
                if matches!(&base, Ty::Inst(d, _) if self.derives(*d, interface)) {
                    return true;
                }
            }
        }
        false
    }

    /// Has a value the members an interface asks for? Of their types only literals are compared.
    fn shaped(&mut self, wanted: &Ty, given: &Ty) -> Option<bool> {
        let Ty::Inst(at, _) = wanted else { return None };
        let mut known = Some(true);
        for (class, _) in self.linear(*at).iter() {
            if class.0 == OUTSIDE {
                return None;
            }
            let f = self.file(class.0);
            for member in f.defs[class.1 as usize].members.iter().take(48) {
                let Some(name) = member.name else {
                    known = None;
                    continue;
                };
                if !self.step(1) {
                    return None;
                }
                let text = self.text(name);
                let optional = self.is_optional(&f, member);
                match self.present(given, name) {
                    Some(true) => {}
                    // `[symbolObservable]` may be the same key under another name.
                    Some(false) if !optional && !text.starts_with('[') => return Some(false),
                    Some(false) => continue,
                    None => {
                        known = None;
                        continue;
                    }
                }
                let MemberKind::Field(Var { ty: Some(ty), .. }) = member.kind else {
                    continue;
                };
                if matches!(
                    f.types[ty as usize].kind,
                    TypeNode::Str(_) | TypeNode::Num(_)
                ) {
                    let own = self.node_type(class.0, ty);
                    let theirs = self.member_type(given, name);
                    if self.fits(&own, &theirs) == Some(false) {
                        return Some(false);
                    }
                }
            }
        }
        known
    }

    /// `open`, and types written on the spot (`{ a: T }`, `new () => T`), which name their parameters only inside.
    fn is_open(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Inst(at, _) if self.def(*at).name.is_none() => true,
            Ty::Union(all) | Ty::Inter(all) => all.iter().any(|t| self.is_open(t)),
            _ => open(ty, 0),
        }
    }

    /// `name?: …`
    fn is_optional(&self, f: &File, member: &Member) -> bool {
        let length = member.name.map_or(0, |n| self.text(n).len());
        let after = f.source.get(member.at as usize + length..);
        after.is_some_and(|s| s.trim_start().starts_with('?'))
    }

    /// Is there a member of this name? Looks at names only, without types.
    fn present(&mut self, ty: &Ty, name: Sym) -> Option<bool> {
        match ty {
            Ty::Inst(at, _) | Ty::This(at) => {
                for (class, _) in self.linear(*at).iter() {
                    if class.0 == OUTSIDE {
                        return None;
                    }
                    let def = self.def(*class);
                    if def.kind == DefKind::Function {
                        return None;
                    }
                    for member in &def.members {
                        if member.name == Some(name) && !member.is_static {
                            return Some(true);
                        }
                        if matches!(member.kind, MemberKind::Index(..)) {
                            return None;
                        }
                    }
                }
                Some(false)
            }
            Ty::Obj(file, expr, _) => {
                let f = self.file(*file);
                let Expr::Object(props) = &f.exprs[*expr as usize].kind else {
                    return None;
                };
                if props.iter().any(|p| p.name == Some(name)) {
                    return Some(true);
                }
                let open = props.iter().any(|p| p.spread || p.name.is_none());
                (!open).then_some(false)
            }
            Ty::Inter(all) => {
                let mut known = Some(false);
                for one in all.iter() {
                    match self.present(one, name) {
                        Some(true) => return Some(true),
                        Some(false) => {}
                        None => known = None,
                    }
                }
                known
            }
            _ => None,
        }
    }

    pub(crate) fn derives(&mut self, class: At, base: At) -> bool {
        class == base
            || self.linear(class).iter().any(|(d, _)| *d == base)
            || base.0 == class.0 && self.def(base).also.contains(&class.1)
    }

    // ------------------------------------------------------------ type arguments

    /// Type arguments that a call's arguments decide.
    fn inferred(&mut self, at: At, env: &Env, given: Given) -> Env {
        let mut out: Vec<(Key, Ty)> = Vec::new();
        for (i, ty) in given.types.iter().enumerate() {
            out.push(((at, i as u32), ty.clone()));
        }
        let f = self.file(given.file);
        // Functions last: their own parameters may need what the other arguments decide.
        for functions in [false, true] {
            for (i, arg) in given.args.iter().enumerate() {
                let literal = match &f.exprs[arg.value as usize].kind {
                    Expr::Def(d) => f.defs[*d as usize].kind != DefKind::Class,
                    Expr::Object(props) => props
                        .iter()
                        .any(|p| matches!(f.exprs[p.value as usize].kind, Expr::Def(_))),
                    _ => false,
                };
                if literal != functions || arg.spread {
                    continue;
                }
                if given
                    .skip
                    .is_some_and(|s| i as u32 == s || functions && i as u32 > s)
                {
                    continue;
                }
                let Some((place, rest)) = self.filled(at, given.args, i) else {
                    continue;
                };
                let wanted = self.param_type(at, place);
                let wanted = self.subst(&wanted, env, 0);
                if !self.is_open(&wanted) {
                    continue;
                }
                let ty = self.expr_type(given.file, arg.value);
                if !rest {
                    self.unify(&wanted, &ty, &mut out, 0);
                    continue;
                }
                if let Ty::Param(key) = &wanted {
                    // `...args: A`
                    out.push((*key, Ty::Tuple(Rc::new(vec![ty]))));
                    continue;
                }
                let inner = self.element(&wanted, i as u32);
                self.unify(&inner, &ty, &mut out, 0);
            }
        }
        Rc::new(out)
    }

    /// Finds what the parameters in `wanted` stand for when `given` is passed.
    pub(crate) fn unify(&mut self, wanted: &Ty, given: &Ty, out: &mut Vec<(Key, Ty)>, depth: u32) {
        if depth > 6 || matches!(given, Ty::Unknown) || !self.step(1) {
            return;
        }
        match (wanted, given) {
            (Ty::Param(key), _) => {
                if *key == RECEIVER {
                    return;
                }
                match out.iter_mut().find(|(k, _)| k == key) {
                    Some((_, known)) => {
                        if *known != *given && !matches!(given, Ty::Str(_) | Ty::Int(_)) {
                            *known = union_of(vec![known.clone(), given.clone()]);
                        }
                    }
                    None => out.push((*key, given.clone())),
                }
            }
            (Ty::Union(all), _) => {
                // `T | null` given `A | null`: what the plain parts take is not left for T.
                let parts: Vec<Ty> = match given {
                    Ty::Union(parts) => parts.to_vec(),
                    other => vec![other.clone()],
                };
                for part in parts {
                    self.unify_part(all, &part, out, depth);
                }
            }
            (Ty::Inter(all), _) => {
                for one in all.iter() {
                    self.unify(one, given, out, depth + 1);
                }
            }
            (_, Ty::Union(all)) => {
                for one in all.iter() {
                    self.unify(wanted, one, out, depth + 1);
                }
            }
            (Ty::Inst(..), Ty::Inter(all)) => {
                let before = out.len();
                for one in all.iter() {
                    self.unify(wanted, one, out, depth + 1);
                    if out.len() > before {
                        break;
                    }
                }
            }
            (Ty::Inst(a, own), Ty::Inst(b, theirs)) => {
                for (class, line) in self.linear(*b).iter() {
                    if class != a {
                        continue;
                    }
                    let line = if class == b {
                        theirs.clone()
                    } else {
                        self.merge(line, theirs, false, 0)
                    };
                    for (key, ty) in own.iter() {
                        if let Some((_, value)) = line.iter().find(|(k, _)| k == key) {
                            self.unify(ty, &value.clone(), out, depth + 1);
                        }
                    }
                    return;
                }
                if self.unify_implemented((*a, own), (*b, theirs), out, depth) {
                    return;
                }
                self.unify_shape(wanted, *a, given, out, depth);
            }
            (Ty::Inst(a, _), Ty::Obj(..) | Ty::This(_) | Ty::Class(..)) => {
                self.unify_shape(wanted, *a, given, out, depth)
            }
            (Ty::Inst(a, own), Ty::Tuple(_) | Ty::Str(_) | Ty::Prim(Prim::Str))
                if self.is_lib(a.0) =>
            {
                let inner = self.items(given, false);
                if let Some((_, ty)) = own.first() {
                    self.unify(&ty.clone(), &inner, out, depth + 1);
                }
            }
            (Ty::Inst(..), Ty::Func(..)) => {
                // An interface with a call signature.
                if let Some((signature, env)) = self.signature(wanted, NOTHING) {
                    self.unify(&Ty::Func(signature, env), given, out, depth + 1);
                }
            }
            (Ty::Tuple(a), Ty::Tuple(b)) => {
                for (i, x) in a.iter().enumerate() {
                    match (x, b.get(i)) {
                        (Ty::Rest(all), y) if !matches!(y, Some(Ty::Rest(_))) => {
                            // The rest of the list, unless more follows it.
                            if i + 1 == a.len() {
                                let tail = b.get(i..).unwrap_or_default().to_vec();
                                self.unify(all, &Ty::Tuple(Rc::new(tail)), out, depth + 1);
                            }
                            break;
                        }
                        (_, Some(y)) => self.unify(x, y, out, depth + 1),
                        _ => break,
                    }
                }
            }
            (Ty::Tuple(a), _) => {
                let inner = self.items(given, false);
                for x in a.iter() {
                    self.unify(x, &inner, out, depth + 1);
                }
            }
            (Ty::Rest(a), Ty::Rest(b)) => self.unify(a, b, out, depth + 1),
            (Ty::Func(a, env), Ty::Func(b, theirs)) if a != b => {
                self.unify_functions((*a, env), (*b, theirs), out, depth)
            }
            (Ty::Func(a, env), Ty::Class(..)) => {
                let made = self.made_by(given, Vec::new());
                let wanted = self.return_type(*a);
                let wanted = self.subst(&wanted, env, 0);
                self.unify(&wanted, &made, out, depth + 1);
            }
            (Ty::Class(a, own), Ty::Class(..)) => {
                let made = self.made_by(given, Vec::new());
                self.unify(&Ty::Inst(*a, own.clone()), &made, out, depth + 1);
            }
            _ => {}
        }
    }

    /// `class B implements A<X>` given where `A<T>` is asked.
    fn unify_implemented(
        &mut self,
        (a, own): (At, &Env),
        (b, theirs): (At, &Env),
        out: &mut Vec<(Key, Ty)>,
        depth: u32,
    ) -> bool {
        if self.is_py(b.0) || self.def(a).kind != DefKind::Interface {
            return false;
        }
        for (class, line) in self.linear(b).iter() {
            if class.0 == OUTSIDE || !self.def(*class).bases.iter().any(|b| b.implements) {
                continue;
            }
            for base in self.base_types(*class, true) {
                let Ty::Inst(d, env) = &base else { continue };
                let above = self.linear(*d);
                let Some((_, up)) = above.iter().find(|(c, _)| *c == a) else {
                    continue;
                };
                let line = self.merge(line, theirs, true, 0);
                let env = self.merge(env, &line, false, 0);
                let env = if *d == a {
                    env
                } else {
                    self.merge(up, &env, false, 0)
                };
                for (key, ty) in own.iter() {
                    if let Some((_, value)) = env.iter().find(|(k, _)| k == key) {
                        self.unify(ty, value, out, depth + 1);
                    }
                }
                return true;
            }
        }
        false
    }

    fn unify_part(&mut self, all: &[Ty], part: &Ty, out: &mut Vec<(Key, Ty)>, depth: u32) {
        for one in all.iter().filter(|t| !matches!(t, Ty::Param(_))) {
            let same = matches!((one, part), (Ty::Inst(a, _), Ty::Inst(b, _)) if a == b);
            if same || self.fits(one, part) == Some(true) {
                self.unify(one, part, out, depth + 1);
                return;
            }
        }
        for one in all {
            if matches!(one, Ty::Param(_)) {
                self.unify(one, part, out, depth + 1);
                return;
            }
            if self.is_open(one) {
                self.unify(one, part, out, depth + 1);
            }
        }
    }

    fn unify_functions(
        &mut self,
        (a, env): (At, &Env),
        (b, theirs): (At, &Env),
        out: &mut Vec<(Key, Ty)>,
        depth: u32,
    ) {
        let skip = u32::from(self.takes_self(b));
        let count = self.def(a).params.len().min(8) as u32;
        for i in 0..count {
            let Some(param) = self.def(b).params.get((i + skip) as usize) else {
                break;
            };
            // Only a written type says something; an unwritten one would ask back.
            if param.ty.is_none() {
                continue;
            }
            let (x, y) = (self.param_type(a, i), self.param_type(b, i + skip));
            let (x, y) = (self.subst(&x, env, 0), self.subst(&y, theirs, 0));
            self.unify(&x, &y, out, depth + 1);
        }
        let x = self.return_type(a);
        let x = self.subst(&x, env, 0);
        if self.is_open(&x) {
            let y = self.return_type(b);
            let y = self.subst(&y, theirs, 0);
            // Its own parameters are typed by what is known so far.
            let y = self.subst(&y, &Rc::new(out.clone()), 0);
            self.unify(&x, &y, out, depth + 1);
        }
    }

    /// Structural types: member by member, for small shapes with parameters in them.
    fn unify_shape(
        &mut self,
        wanted: &Ty,
        at: At,
        given: &Ty,
        out: &mut Vec<(Key, Ty)>,
        depth: u32,
    ) {
        let def = self.def(at);
        let protocol = def.bases.iter().any(|b| &*self.text(b.name) == "Protocol");
        if def.kind == DefKind::Class && !protocol {
            return;
        }
        let names: Vec<Sym> = def.members.iter().filter_map(|m| m.name).take(12).collect();
        for name in names {
            let theirs = self.find(given, name);
            if theirs.is_empty() || matches!(theirs[0].slot, Slot::Outside) {
                continue;
            }
            let ours = self.member_type(wanted, name);
            if self.is_open(&ours) {
                let theirs = self.hits_type(&theirs);
                self.unify(&ours, &theirs, out, depth + 1);
            }
        }
        // `theClass: new () => T` given a class.
        let news = |d: &Def| {
            d.members
                .iter()
                .any(|m| matches!(m.kind, MemberKind::New(_)))
        };
        if matches!(given, Ty::Class(..)) && news(self.def(at)) {
            let ours = self.made_by(wanted, Vec::new());
            let theirs = self.made_by(given, Vec::new());
            self.unify(&ours, &theirs, out, depth + 1);
        }
        let ours = self.index_signature(wanted);
        if ours != Ty::Unknown {
            let theirs = self.index_signature(given);
            self.unify(&ours, &theirs, out, depth + 1);
        }
    }

    // ------------------------------------------------------------ results

    pub(crate) fn return_type(&mut self, at: At) -> Ty {
        self.ask(Ask::Return(at), |p| p.return_of(at))
    }

    fn return_of(&mut self, at: At) -> Ty {
        let f = self.file(at.0);
        let def = &f.defs[at.1 as usize];
        let python = f.lang == Lang::Py;
        let managed = if python {
            def.decorators
                .iter()
                .find_map(|d| match self.last_name(&f, *d).as_deref() {
                    Some("contextmanager") => Some("ContextManager"),
                    Some("asynccontextmanager") => Some("AsyncContextManager"),
                    _ => None,
                })
        } else {
            None
        };
        if let Some(ret) = def.ret {
            let ty = self.node_type(at.0, ret);
            if let Some(manager) = managed {
                let inner = match &ty {
                    Ty::Inst(_, env) => env.first().map_or(Ty::Unknown, |(_, t)| t.clone()),
                    _ => Ty::Unknown,
                };
                return self.library_inst(Lang::Py, manager, vec![inner]);
            }
            if python && def.is_async && !def.is_generator {
                return self.library_inst(Lang::Py, "Coroutine", vec![ty]);
            }
            return ty;
        }
        if !def.has_body || f.library || def.returns.len() > 24 {
            return Ty::Unknown;
        }
        let returned = if def.returns.is_empty() {
            Ty::Prim(if python { Prim::Null } else { Prim::Void })
        } else {
            let parts = def
                .returns
                .iter()
                .map(|v| self.expr_type(at.0, *v))
                .collect();
            union_of(parts)
        };
        if def.is_generator {
            let mut parts = Vec::new();
            for value in def.yields.iter().take(12) {
                parts.push(self.expr_type(at.0, *value));
            }
            for value in def.yields_from.iter().take(6) {
                let inner = self.expr_type(at.0, *value);
                parts.push(self.items(&inner, false));
            }
            let yielded = union_of(parts);
            if let Some(manager) = managed {
                return self.library_inst(Lang::Py, manager, vec![yielded]);
            }
            let name = if def.is_async {
                "AsyncGenerator"
            } else {
                "Generator"
            };
            let args = if python {
                vec![yielded, Ty::Unknown, returned]
            } else {
                vec![yielded, returned]
            };
            return self.library_inst(f.lang, name, args);
        }
        if def.is_async {
            if python {
                return self.library_inst(Lang::Py, "Coroutine", vec![returned]);
            }
            let inner = self.awaited(&returned, 0);
            return self.library_inst(Lang::Ts, "Promise", vec![inner]);
        }
        returned
    }

    /// The type of a call.
    pub(crate) fn applied(&mut self, function: &Ty, given: Given, depth: u32) -> Ty {
        if depth > 4 {
            return Ty::Unknown;
        }
        match function {
            Ty::Outside => return Ty::Outside,
            Ty::Union(all) => {
                let parts = all
                    .iter()
                    .map(|t| self.applied(t, given, depth + 1))
                    .collect();
                return union_of(parts);
            }
            Ty::Inter(all) => {
                for one in all.iter() {
                    let found = self.applied(one, given, depth + 1);
                    if found != Ty::Unknown {
                        return found;
                    }
                }
                return Ty::Unknown;
            }
            Ty::Class(at, env) => {
                if self.def(*at).kind != DefKind::Class {
                    return Ty::Unknown;
                }
                if !given.types.is_empty() {
                    let own = self.arguments(*at, given.types.to_vec());
                    return Ty::Inst(*at, own);
                }
                let keys = self.own_params(*at);
                if keys.is_empty() || !env.is_empty() {
                    return Ty::Inst(*at, env.clone());
                }
                let mut own: Vec<(Key, Ty)> = Vec::new();
                if let Some((signature, line)) = self.signature(function, given) {
                    let found = self.inferred(signature, &line, given);
                    own.extend(found.iter().filter(|(k, _)| keys.contains(k)).cloned());
                }
                let rest = self.arguments(*at, Vec::new());
                return Ty::Inst(*at, self.with(&rest, own));
            }
            Ty::ThisClass(at) => return Ty::This(*at),
            Ty::Func(at, _) if given.new && self.files[at.0 as usize].is_js => {
                return Ty::Inst(*at, self.empty.clone());
            }
            _ => {}
        }
        let Some((at, env)) = self.signature(function, given) else {
            if let Ty::Inst(at, _) = function {
                if self.linear(*at).iter().any(|(d, _)| d.0 == OUTSIDE) {
                    return Ty::Outside;
                }
            }
            return Ty::Unknown;
        };
        let ret = self.return_type(at);
        let ret = self.subst(&ret, &env, 0);
        if !self.is_open(&ret) {
            return ret;
        }
        let mut own = self.inferred(at, &env, given).to_vec();
        // Declared defaults stand in for what the arguments leave open.
        for i in 0..self.def(at).type_params.len() {
            let key = (at, i as u32);
            if !own.iter().any(|(k, _)| *k == key) {
                if let Some(default) = self.def(at).type_params[i].default {
                    let ty = self.node_type(at.0, default);
                    own.push((key, ty));
                }
            }
        }
        self.subst(&ret, &Rc::new(own), 0)
    }
}
