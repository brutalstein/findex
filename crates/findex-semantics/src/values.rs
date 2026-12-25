//! Types of expressions, and what conditions around them add.

use crate::annotations::class_around;
use crate::calls::Given;
use crate::infer::*;
use crate::ir::*;
use std::collections::HashSet;
use std::rc::Rc;

impl Program {
    pub(crate) fn this_type(&mut self, f: &Rc<File>, file: FileId, mut scope: ScopeId) -> Ty {
        loop {
            let s = &f.scopes[scope as usize];
            if let Some(bindings) = s.names.get(&self.s.this) {
                if let Some(Bind::Var(Var { ty: Some(ty), .. })) = bindings.first().map(|b| &b.kind)
                {
                    return self.node_type(file, *ty);
                }
            }
            match (s.kind, s.owner) {
                (ScopeKind::Function, Some(owner)) => {
                    let def = &f.defs[owner as usize];
                    let empty = self.empty.clone();
                    match def.this {
                        // An arrow function in a class field still belongs to the class.
                        _ if def.is_arrow => {}
                        This::Def(class) if def.is_static => {
                            return Ty::Class((file, class), empty)
                        }
                        This::Def(class) if f.defs[class as usize].kind == DefKind::Function => {
                            return Ty::Inst((file, class), empty);
                        }
                        This::Def(class) => return Ty::This((file, class)),
                        This::Object(object) => return self.object_this(file, object),
                        This::None if f.is_js && def.kind == DefKind::Function => {
                            return Ty::Inst((file, owner), empty);
                        }
                        This::None => return Ty::Unknown,
                    }
                }
                (ScopeKind::Class, Some(class)) => return Ty::This((file, class)),
                _ => {}
            }
            match s.parent {
                Some(parent) => scope = parent,
                None => return Ty::Unknown,
            }
        }
    }

    /// `this` in a method of an object literal: what `ThisType` or the expected type says, and the literal itself.
    fn object_this(&mut self, file: FileId, object: ExprId) -> Ty {
        let own = Ty::Obj(file, object, self.empty.clone());
        let expected = self.expected(file, Context::Through(object));
        let parts: Vec<Ty> = match &expected {
            Ty::Inter(all) => all.to_vec(),
            other => vec![other.clone()],
        };
        for part in &parts {
            if let Ty::Inst(at, env) = part {
                if self.is_library(*at, "ThisType") {
                    return match env.first() {
                        Some((_, Ty::Unknown | Ty::Param(_))) | None => own,
                        Some((_, ty)) => ty.clone(),
                    };
                }
            }
        }
        let project = |t: &Ty| matches!(t, Ty::Inst(at, _) if !self.is_lib(at.0));
        if parts.iter().any(project) {
            return Ty::Inter(Rc::new(vec![expected, own]));
        }
        own
    }

    /// The declarations a name or member expression leads to.
    pub(crate) fn expr_hits(&mut self, file: FileId, expr: ExprId) -> Vec<Hit> {
        let f = self.file(file);
        let e = &f.exprs[expr as usize];
        match &e.kind {
            Expr::Name(name) => self.named(
                file,
                e.scope,
                *name,
                Space::Value,
                e.at,
                &mut HashSet::new(),
            ),
            Expr::Member(object, name) => {
                let ty = self.expr_type(file, *object);
                self.find(&ty, *name)
            }
            Expr::Same(inner) => self.expr_hits(file, *inner),
            _ => Vec::new(),
        }
    }

    pub(crate) fn expr_type(&mut self, file: FileId, expr: ExprId) -> Ty {
        self.ask(Ask::Expr(file, expr), |p| {
            let ty = p.ask(Ask::Raw(file, expr), |p| p.expr_raw(file, expr));
            let f = p.file(file);
            if p.without.types && !p.is_named_outright(&f, expr, &ty) {
                return Ty::Unknown;
            }
            if p.without.narrowing {
                return ty;
            }
            if f.exprs[expr as usize].path.is_some() {
                p.narrowed(&f, file, expr, ty)
            } else {
                ty
            }
        })
    }

    fn is_named_outright(&self, f: &File, expr: ExprId, ty: &Ty) -> bool {
        match f.exprs[expr as usize].kind {
            Expr::This | Expr::Super => true,
            Expr::Name(name) if matches!(&*self.text(name), "self" | "cls") => true,
            Expr::Name(_) | Expr::Member(..) => matches!(ty, Ty::Class(..) | Ty::Module(_)),
            _ => false,
        }
    }

    // ------------------------------------------------------------ conditions

    fn narrowed(&mut self, f: &Rc<File>, file: FileId, expr: ExprId, mut ty: Ty) -> Ty {
        let e = &f.exprs[expr as usize];
        let mut around = Vec::new();
        let mut scope = Some(e.scope);
        while let Some(s) = scope {
            let guards = &f.scopes[s as usize].guards;
            around.extend(
                guards
                    .iter()
                    .filter(|g| Some(g.path) == e.path && g.from <= e.start),
            );
            scope = f.scopes[s as usize].parent;
        }
        for guard in around.into_iter().rev() {
            ty = self.guarded(file, guard, ty);
        }
        ty
    }

    fn guarded(&mut self, file: FileId, guard: &Guard, ty: Ty) -> Ty {
        let parts: Vec<Ty> = match &ty {
            Ty::Union(all) => all.to_vec(),
            other => vec![other.clone()],
        };
        let mut kept = Vec::new();
        match guard.test {
            Test::Is(class) => {
                let class = self.expr_type(file, class);
                let target = self.instance_of(&class);
                return self.narrow_to(ty, &parts, &target, guard.yes);
            }
            Test::Call(call, index) => {
                let Some(target) = self.predicate(file, call, index) else {
                    return ty;
                };
                return self.narrow_to(ty, &parts, &target, guard.yes);
            }
            _ if parts.len() < 2 => return ty,
            Test::Equals(name, with) => {
                let with = self.expr_type(file, with);
                if !matches!(with, Ty::Str(_) | Ty::Int(_) | Ty::Inst(..)) {
                    return ty;
                }
                for part in parts {
                    let tag = self.member_type(&part, name);
                    let same = self.fits(&tag, &with);
                    // A wide tag (`string`) can differ from the value and still fit it.
                    let wide = matches!(tag, Ty::Prim(_) | Ty::Union(_));
                    if same.is_none_or(|s| s == guard.yes || !guard.yes && wide) {
                        kept.push(part);
                    }
                }
            }
            Test::TypeOf(name) => {
                let text = self.text(name);
                for part in parts {
                    let own = match &part {
                        Ty::Str(_) | Ty::Prim(Prim::Str) => "string",
                        Ty::Int(_) | Ty::Prim(Prim::Num) => "number",
                        Ty::Prim(Prim::Bool) => "boolean",
                        Ty::Prim(Prim::Void) => "undefined",
                        Ty::Prim(Prim::Symbol) => "symbol",
                        Ty::Prim(Prim::BigInt) => "bigint",
                        Ty::Func(..) | Ty::Class(..) => "function",
                        Ty::Obj(..) | Ty::Tuple(_) | Ty::Prim(Prim::Null | Prim::Regex) => "object",
                        Ty::Inst(at, _) => {
                            let members = &self.def(*at).members;
                            if members
                                .iter()
                                .any(|m| matches!(m.kind, MemberKind::Call(_)))
                            {
                                "function"
                            } else {
                                "object"
                            }
                        }
                        _ => {
                            kept.push(part);
                            continue;
                        }
                    };
                    if (own == &*text) == guard.yes {
                        kept.push(part);
                    }
                }
            }
            Test::Has(name) => {
                for part in parts {
                    let hits = self.find(&part, name);
                    let has = hits.iter().any(|h| !matches!(h.slot, Slot::Outside));
                    if has == guard.yes || matches!(part, Ty::Unknown | Ty::Outside | Ty::Param(_))
                    {
                        kept.push(part);
                    }
                }
            }
        }
        if kept.is_empty() {
            ty
        } else {
            union_of(kept)
        }
    }

    /// `isFoo(x)` where `isFoo` returns `x is Foo`: Foo.
    fn predicate(&mut self, file: FileId, call: ExprId, index: u32) -> Option<Ty> {
        let f = self.file(file);
        let Expr::Call(callee, args, _, _) = &f.exprs[call as usize].kind else {
            return None;
        };
        let given = Given {
            file,
            args,
            types: &[],
            new: false,
            skip: None,
        };
        let function = self.expr_type(file, *callee);
        let (at, env) = self.signature(&function, given)?;
        let g = self.file(at.0);
        let def = &g.defs[at.1 as usize];
        let TypeNode::Is(name, target) = g.types[def.ret? as usize].kind else {
            return None;
        };
        if def.params.get(index as usize)?.name != Some(name) {
            return None;
        }
        Some(self.node_in(at.0, target, &env))
    }

    fn narrow_to(&mut self, whole: Ty, parts: &[Ty], target: &Ty, yes: bool) -> Ty {
        let targets: Vec<Ty> = match target {
            Ty::Union(all) => all.to_vec(),
            Ty::Unknown => return whole,
            Ty::Outside => return if yes { Ty::Outside } else { whole },
            other => vec![other.clone()],
        };
        let mut kept = Vec::new();
        for part in parts {
            let mut inside = false;
            for t in &targets {
                inside |= match (part, t) {
                    (Ty::Inst(a, _) | Ty::This(a), Ty::Inst(b, _)) => self.derives(*a, *b),
                    _ => self.fits(t, part) == Some(true),
                };
            }
            if inside == yes {
                kept.push(part.clone());
            }
        }
        match (kept.is_empty(), yes) {
            (true, true) => target.clone(),
            (true, false) => whole,
            _ => union_of(kept),
        }
    }

    // ------------------------------------------------------------ expressions

    fn expr_raw(&mut self, file: FileId, expr: ExprId) -> Ty {
        let f = self.file(file);
        let e = &f.exprs[expr as usize];
        let empty = self.empty.clone();
        match &e.kind {
            Expr::Name(_) => {
                let hits = self.expr_hits(file, expr);
                self.hits_type(&hits)
            }
            Expr::Member(object, _) => {
                let hits = self.expr_hits(file, expr);
                let ty = self.hits_type(&hits);
                if f.lang == Lang::Py && hits.iter().any(|h| matches!(h.slot, Slot::Var(..))) {
                    let object = self.expr_type(file, *object);
                    self.described(ty, &object)
                } else {
                    ty
                }
            }
            Expr::Call(callee, args, types, new) => {
                if f.lang == Lang::Py {
                    if let Some(found) = self.python_call(&f, file, *callee, args) {
                        return found;
                    }
                }
                // `f.call(x)` and `f.apply(x)` give what `f` gives.
                if let Expr::Member(object, name) = f.exprs[*callee as usize].kind {
                    if f.lang == Lang::Ts && matches!(&*self.text(name), "call" | "apply") {
                        let object = self.expr_type(file, object);
                        if matches!(object, Ty::Func(..)) {
                            return self.result_of(&object);
                        }
                    }
                }
                let function = self.expr_type(file, *callee);
                let types: Vec<Ty> = types.iter().map(|t| self.node_type(file, *t)).collect();
                let given = Given {
                    file,
                    args,
                    types: &types,
                    new: *new,
                    skip: None,
                };
                self.applied(&function, given, 0)
            }
            Expr::Index(object, index) if f.lang == Lang::Py => {
                self.python_index(&f, file, *object, index)
            }
            Expr::Index(object, index) => {
                let ty = self.expr_type(file, *object);
                let Some(index) = index.first() else {
                    return Ty::Unknown;
                };
                match f.exprs[*index as usize].kind {
                    Expr::Str(name) => self.member_type(&ty, name),
                    Expr::Int(n) => self.element(&ty, n),
                    _ if ty == Ty::Outside => ty,
                    _ => {
                        let key = self.expr_type(file, *index);
                        match self.indexed(&ty, &key) {
                            Ty::Unknown => self.items(&ty, false),
                            found => found,
                        }
                    }
                }
            }
            Expr::Str(text) => Ty::Str(*text),
            Expr::Int(n) => Ty::Int(*n),
            Expr::Prim(prim) => Ty::Prim(*prim),
            Expr::List(items, kind) => self.list(&f, file, e.context, items, *kind),
            Expr::Comp(value, kind) => {
                let inner = self.expr_type(file, *value);
                let name = match kind {
                    Container::Set => "set",
                    Container::Generator => "Generator",
                    _ => "list",
                };
                self.library_inst(Lang::Py, name, vec![inner])
            }
            Expr::Dict(pairs) => {
                let (mut keys, mut values) = (Vec::new(), Vec::new());
                for (key, value) in pairs.iter().take(12) {
                    keys.push(self.expr_type(file, *key));
                    values.push(self.expr_type(file, *value));
                }
                self.library_inst(Lang::Py, "dict", vec![union_of(keys), union_of(values)])
            }
            Expr::Object(_) => Ty::Obj(file, expr, empty),
            Expr::Def(def) if f.defs[*def as usize].kind == DefKind::Class => {
                Ty::Class((file, *def), empty)
            }
            Expr::Def(def) => Ty::Func((file, *def), empty),
            Expr::Await(inner) => {
                let ty = self.expr_type(file, *inner);
                self.awaited(&ty, 0)
            }
            Expr::Any(all) => {
                let parts = all.iter().map(|a| self.expr_type(file, *a)).collect();
                union_of(parts)
            }
            Expr::Cast(ty, value) => match self.node_type(file, *ty) {
                Ty::Unknown => self.expr_type(file, *value),
                ty => ty,
            },
            Expr::Same(inner) => self.expr_type(file, *inner),
            Expr::Binary(operator, left, right) => {
                let text = self.text(*operator);
                self.binary(f.lang, file, &text, *left, *right)
            }
            Expr::Spread(inner) => Ty::Rest(Rc::new(self.expr_type(file, *inner))),
            Expr::Super => match class_around(&f, e.scope) {
                Some(class) => Ty::Super((file, class)),
                None => Ty::Unknown,
            },
            Expr::This => self.this_type(&f, file, e.scope),
            Expr::Import(module) => match self.module(file, *module) {
                Slot::Module(target) => {
                    let whole = self.files[target as usize].export_equals;
                    match whole.map(|value| self.expr_type(target, value)) {
                        None | Some(Ty::Unknown) => Ty::Module(target),
                        Some(ty) => ty,
                    }
                }
                Slot::Outside => Ty::Outside,
                Slot::Def(block) => Ty::Class(block, self.empty.clone()),
                _ => Ty::Unknown,
            },
            Expr::Written(_) | Expr::Unknown => Ty::Unknown,
        }
    }

    fn list(
        &mut self,
        f: &File,
        file: FileId,
        context: Context,
        items: &[ExprId],
        kind: Container,
    ) -> Ty {
        let mut parts = Vec::new();
        for item in items.iter().take(16) {
            parts.push(self.expr_type(file, *item));
        }
        let fixed =
            kind == Container::Tuple || kind == Container::Array && (1..=8).contains(&items.len());
        if fixed {
            return Ty::Tuple(Rc::new(parts));
        }
        let mut inner = self.items(&Ty::Tuple(Rc::new(parts)), false);
        if items.is_empty() && f.lang == Lang::Ts {
            let expected = self.expected(file, context);
            inner = self.items(&expected, false);
        }
        match kind {
            Container::Set => self.library_inst(Lang::Py, "set", vec![inner]),
            _ => self.list_of(f.lang, inner),
        }
    }

    fn binary(
        &mut self,
        lang: Lang,
        file: FileId,
        operator: &str,
        left: ExprId,
        right: ExprId,
    ) -> Ty {
        let ty = self.expr_type(file, left);
        if operator == "import()" {
            return self.library_inst(Lang::Ts, "Promise", vec![ty]);
        }
        if lang == Lang::Ts {
            let other = self.expr_type(file, right);
            let text = |t: &Ty| matches!(t, Ty::Str(_) | Ty::Prim(Prim::Str));
            let joined = operator == "+" && (text(&ty) || text(&other));
            return Ty::Prim(if joined { Prim::Str } else { Prim::Num });
        }
        let name = match operator {
            "+" => "add",
            "-" => "sub",
            "*" => "mul",
            "/" => "truediv",
            "//" => "floordiv",
            "%" => "mod",
            "**" => "pow",
            "|" => "or",
            "&" => "and",
            "^" => "xor",
            "<<" => "lshift",
            ">>" => "rshift",
            "@" => "matmul",
            _ => return Ty::Unknown,
        };
        if ty == Ty::Outside {
            return ty;
        }
        let hits = self.find(&ty, self.names.id(&format!("__{name}__")));
        if hits.is_empty() {
            let other = self.expr_type(file, right);
            return self.called_member(&other, self.names.id(&format!("__r{name}__")));
        }
        let member = self.hits_type(&hits);
        self.with_args(&member, file, &[right])
    }

    fn with_args(&mut self, function: &Ty, file: FileId, values: &[ExprId]) -> Ty {
        let args: Vec<Arg> = values
            .iter()
            .map(|v| Arg {
                name: None,
                value: *v,
                spread: false,
            })
            .collect();
        let given = Given {
            file,
            args: &args,
            types: &[],
            new: false,
            skip: None,
        };
        self.applied(function, given, 0)
    }

    fn python_index(&mut self, f: &File, file: FileId, object: ExprId, index: &[ExprId]) -> Ty {
        let ty = self.expr_type(file, object);
        match &ty {
            Ty::Class(at, _) => {
                // `Color["RED"]` is a member; `Box[int]` is the class.
                if self.is_enum(*at) {
                    return Ty::Inst(*at, self.empty.clone());
                }
                let given = index.iter().map(|i| self.value_as_type(file, *i)).collect();
                let own = self.arguments(*at, given);
                Ty::Class(*at, own)
            }
            Ty::Outside => ty,
            Ty::Tuple(all) => match index.first().map(|i| &f.exprs[*i as usize].kind) {
                Some(Expr::Int(n)) => self.element(&ty, *n),
                _ => union_of(all.to_vec()),
            },
            _ => {
                let member = self.member_type(&ty, self.s.index);
                self.with_args(&member, file, index)
            }
        }
    }

    /// Reading a class attribute that has `__get__` gives what that returns.
    fn described(&mut self, ty: Ty, object: &Ty) -> Ty {
        let Ty::Inst(at, _) = &ty else { return ty };
        if self.is_lib(at.0) || !matches!(object, Ty::Inst(..) | Ty::This(_)) {
            return ty;
        }
        let hits = self.find(&ty, self.names.id("__get__"));
        let mut parts = Vec::new();
        for hit in &hits {
            let Slot::Def(get) = hit.slot else { continue };
            let f = self.file(get.0);
            let mut all = vec![get.1];
            all.extend(f.defs[get.1 as usize].also.iter().copied());
            let overloads: Vec<DefId> = all
                .iter()
                .copied()
                .filter(|d| self.is_overload(&f, *d))
                .collect();
            for one in if overloads.is_empty() { all } else { overloads } {
                let ret = self.return_type((get.0, one));
                let ret = self.subst(&ret, &hit.env, 0);
                // What the class itself gives when it is read without an instance.
                if !matches!(&ret, Ty::Inst(d, _) if d == at) {
                    parts.push(ret);
                }
            }
        }
        match union_of(parts) {
            Ty::Unknown => ty,
            found => found,
        }
    }

    /// Library calls whose result depends on more than a signature says.
    fn python_call(
        &mut self,
        f: &Rc<File>,
        file: FileId,
        callee: ExprId,
        args: &[Arg],
    ) -> Option<Ty> {
        let name = self.last_name(f, callee)?;
        if args.len() == 3 {
            // `Meta("Name", (Base,), {})` makes a class like its base.
            if let Expr::List(bases, Container::Tuple) = &f.exprs[args[1].value as usize].kind {
                if let Ty::Class(meta, _) = self.expr_type(file, callee) {
                    let line = self.linear(meta);
                    if line
                        .iter()
                        .any(|(d, _)| d.0 != OUTSIDE && self.is_library(*d, "type"))
                    {
                        return Some(self.expr_type(file, *bases.first()?));
                    }
                }
            }
        }
        if !matches!(&*name, "type" | "partial" | "getattr") {
            return None;
        }
        let library = self
            .expr_hits(file, callee)
            .iter()
            .any(|h| self.is_from_library(h));
        let first = args.first().filter(|_| library)?.value;
        match &*name {
            "type" if args.len() == 1 => {
                let ty = self.expr_type(file, first);
                Some(match ty {
                    Ty::Inst(at, env) => Ty::Class(at, env),
                    Ty::This(at) => Ty::ThisClass(at),
                    Ty::Outside => Ty::Outside,
                    _ => Ty::Unknown,
                })
            }
            // Calling the partial gives what the function gives.
            "partial" => Some(self.expr_type(file, first)),
            "getattr" => {
                let Expr::Str(name) = f.exprs[args.get(1)?.value as usize].kind else {
                    return None;
                };
                let ty = self.expr_type(file, first);
                Some(self.member_type(&ty, name))
            }
            _ => None,
        }
    }
}
