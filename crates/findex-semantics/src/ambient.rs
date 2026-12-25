//! `declare module "x" { … }`, `declare global { … }` and declaration files without imports: what one file adds to others.

use crate::infer::*;
use crate::ir::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Default)]
pub(crate) struct Ambient {
    scanned: bool,
    /// Blocks for packages that are not part of the project.
    packages: HashMap<Sym, Vec<At>>,
    /// Names that a block adds to a module of the project.
    added: HashMap<(FileId, Sym), Vec<(FileId, ScopeId)>>,
    globals: HashMap<Sym, Vec<(FileId, ScopeId)>>,
    /// Further declarations of an interface in other files.
    pub also: HashMap<At, Vec<At>>,
}

/// A declaration file without imports and exports speaks to the whole project.
fn is_global(path: &str, text: &str) -> bool {
    path.ends_with(".d.ts")
        && !text
            .lines()
            .any(|l| l.starts_with("import ") || l.starts_with("export "))
}

impl Program<'_> {
    /// Reads the blocks of the project once, before the first script is looked into.
    pub(crate) fn scan_ambient(&mut self) {
        if std::mem::replace(&mut self.ambient.scanned, true) {
            return;
        }
        let mut scopes: Vec<(FileId, Option<Sym>, ScopeId, DefId)> = Vec::new();
        for path in self.source.paths() {
            let script = [".ts", ".tsx", ".mts", ".cts"];
            if !script.iter().any(|end| path.ends_with(end)) || path.contains("node_modules/") {
                continue;
            }
            let Some(text) = self.source.read(&path) else {
                continue;
            };
            let global = is_global(&path, &text);
            if !global && !text.contains("declare module") && !text.contains("declare global") {
                continue;
            }
            let Some(file) = self.load(&path) else {
                continue;
            };
            if global {
                scopes.push((file, None, 0, 0));
            }
            for block in &self.file(file).ambient {
                scopes.push((file, block.module, block.scope, block.def));
            }
        }
        // Packages first: names in the other blocks may come from them.
        for (file, module, _, def) in &scopes {
            let Some(module) = module else { continue };
            if matches!(self.module(*file, *module), Slot::Outside) {
                let blocks = self.ambient.packages.entry(*module).or_default();
                blocks.push((*file, *def));
            }
        }
        for (file, module, scope, _) in scopes {
            let target = match module.map(|m| self.module(file, m)) {
                Some(Slot::Module(target)) => Some(target),
                Some(_) => continue,
                None => None,
            };
            self.steps = 0;
            for (name, bindings) in self.file(file).scopes[scope as usize].names.clone() {
                let hits = match target {
                    Some(target) => self.exported(target, name, Space::Any, &mut HashSet::new()),
                    None => {
                        let script = self.script;
                        let place = (u32::MAX, 0);
                        self.bound(script, 0, name, Space::Any, place, &mut HashSet::new())
                    }
                };
                let known = hits.iter().find_map(|h| match h.slot {
                    Slot::Def(at) if at.0 != file => Some(at),
                    _ => None,
                });
                if let Some(known) = known {
                    for binding in &bindings {
                        if let Bind::Def(def) = binding.kind {
                            let all = self.ambient.also.entry(known).or_default();
                            all.push((file, def));
                        }
                    }
                } else if hits.is_empty() {
                    let places = match target {
                        Some(target) => self.ambient.added.entry((target, name)).or_default(),
                        None => self.ambient.globals.entry(name).or_default(),
                    };
                    places.push((file, scope));
                }
            }
        }
        self.forget();
    }

    /// The block that describes a package from outside the project.
    pub(crate) fn package_block(&self, module: Sym) -> Option<At> {
        self.ambient.packages.get(&module)?.first().copied()
    }

    pub(crate) fn is_package_block(&self, at: At) -> bool {
        let def = self.def(at);
        def.kind == DefKind::Namespace && def.name.is_none()
    }

    /// A name of a package that the project describes. What the blocks leave out is the package's own.
    pub(crate) fn from_package(
        &mut self,
        block: At,
        name: Sym,
        space: Space,
        seen: &mut Seen,
    ) -> Vec<Hit> {
        let mut blocks = vec![block];
        for all in self.ambient.packages.values() {
            if all.contains(&block) {
                blocks.clone_from(all);
            }
        }
        for at in blocks {
            let scope = self.def(at).scope;
            let found = self.bound(at.0, scope, name, space, (u32::MAX, scope), seen);
            if !found.is_empty() {
                return found;
            }
        }
        if name == self.s.default {
            return vec![self.plain(Slot::Def(block))];
        }
        vec![self.plain(Slot::Outside)]
    }

    pub(crate) fn added_export(
        &mut self,
        file: FileId,
        name: Sym,
        space: Space,
        seen: &mut Seen,
    ) -> Vec<Hit> {
        let places = self.ambient.added.get(&(file, name)).cloned();
        self.nearest(file, places, name, space, seen)
    }

    pub(crate) fn global(
        &mut self,
        file: FileId,
        name: Sym,
        space: Space,
        seen: &mut Seen,
    ) -> Vec<Hit> {
        let places = self.ambient.globals.get(&name).cloned();
        self.nearest(file, places, name, space, seen)
    }

    /// Of several declarations the one whose folder is closest to the file that asks.
    fn nearest(
        &mut self,
        file: FileId,
        places: Option<Vec<(FileId, ScopeId)>>,
        name: Sym,
        space: Space,
        seen: &mut Seen,
    ) -> Vec<Hit> {
        let from = self.files[file as usize].path.clone();
        let shared = |p: &Self, other: FileId| {
            let other = p.files[other as usize].path.clone();
            let same = from.split('/').zip(other.split('/'));
            same.take_while(|(a, b)| a == b).count()
        };
        let places = places.unwrap_or_default();
        let best = places.iter().max_by_key(|(f, _)| shared(self, *f)).copied();
        best.map_or(Vec::new(), |(f, scope)| {
            self.bound(f, scope, name, space, (u32::MAX, scope), seen)
        })
    }

    /// Declarations in other files that add to an interface or class, with their type parameters named as its own.
    pub(crate) fn declared_elsewhere(&self, at: At) -> Vec<(At, Env)> {
        let Some(all) = self.ambient.also.get(&at) else {
            return Vec::new();
        };
        all.iter()
            .filter(|o| matches!(self.def(**o).kind, DefKind::Interface | DefKind::Class))
            .map(|other| (*other, self.same_params(at, *other)))
            .collect()
    }

    /// The type parameters of another declaration of a class or interface, as its own.
    pub(crate) fn same_params(&self, at: At, other: At) -> Env {
        let count = self.def(other).type_params.len() as u32;
        let named = |i| ((other, i), Ty::Param((at, i)));
        Rc::new((0..count).map(named).collect())
    }
}
