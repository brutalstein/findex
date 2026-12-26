//! Ways between definitions over several steps: by which calls, replaced methods, handed-over functions and base
//! classes one of them leads to another. Every step is a use that was resolved in the source; a name alone never is.

use crate::infer::*;
use crate::ir::*;
use crate::query::Tier;
use crate::resolve::{constructs, Link, LinkKind, Place, Status};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Definitions of one name that are looked at as methods that replace it, and files that may hold them.
const MAX_NAMESAKES: usize = 96;
const MAX_HOLDERS: usize = 300;
/// Reading a file that holds a name costs about this share of resolving what one definition uses.
const PER_USER: usize = 3;

/// What one step stands on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    /// A call bound to that definition.
    Call,
    /// Names it as a base class or implemented interface.
    Extends,
    /// A call bound to a method that this one replaces: which of them runs is decided at run time.
    Dispatch,
    /// Names the function as a value, such as a callback. Whether and when it is called is not known.
    Passes,
}

impl Via {
    pub const ALL: [Self; 4] = [Self::Call, Self::Extends, Self::Dispatch, Self::Passes];
}

#[derive(Clone, Debug)]
pub struct Hop {
    pub from: At,
    pub to: At,
    pub via: Via,
    pub tier: Tier,
    /// The place in `from` that leads to `to`.
    pub link: Link,
    /// The method a dispatched call is bound to.
    pub through: Option<Place>,
}

/// How to search. The product uses `default()`; the others are there to be compared with it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Search {
    /// From both ends, whichever is cheaper to widen next.
    #[default]
    Cheaper,
    /// From both ends in turn.
    Turns,
    Forward,
    Backward,
}

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    /// Steps in a way.
    pub depth: usize,
    /// Definitions whose uses or users are resolved.
    pub nodes: usize,
    /// Steps of inference, counted instead of time so that every machine gives the same answer.
    pub work: u64,
    pub ways: usize,
}

/// A place that writes the target's name and could not be bound.
#[derive(Clone, Debug)]
pub struct Lead {
    pub from: At,
    pub link: Link,
    /// Steps from the source to `from`, where that is known.
    pub reached: Option<Vec<Hop>>,
}

#[derive(Clone, Debug, Default)]
pub struct Ways {
    /// The best first. All of them are made of the surest kind of step that connects the two at all.
    pub ways: Vec<Vec<Hop>>,
    pub leads: Vec<Lead>,
    /// A bound was reached or a file could not be read, so there may be more.
    pub capped: bool,
    pub unread: usize,
    /// Definitions looked at.
    pub visited: usize,
}

#[derive(Default)]
struct Uses {
    hops: Vec<Hop>,
    /// Calls that could not be bound.
    open: Vec<Link>,
    whole: bool,
}

#[derive(Default)]
struct Users {
    hops: Vec<Hop>,
    open: Vec<(At, Link)>,
    whole: bool,
    unread: usize,
}

/// One end of a search: how each definition was reached.
struct Side {
    seen: HashMap<At, (usize, Option<Hop>)>,
    edge: Vec<At>,
    depth: usize,
}

impl Side {
    fn new(from: &[At]) -> Self {
        Self {
            seen: from.iter().map(|at| (*at, (0, None))).collect(),
            edge: from.to_vec(),
            depth: 0,
        }
    }

    /// The hops between an end and `at`, nearest to `at` first.
    fn trail(&self, mut at: At, forward: bool) -> Vec<Hop> {
        let mut out = Vec::new();
        while let Some((_, Some(hop))) = self.seen.get(&at) {
            at = if forward { hop.from } else { hop.to };
            out.push(hop.clone());
        }
        out
    }
}

/// A search over one program. What was resolved for one question is kept for the next one asked of it.
pub struct Walker<'a> {
    pub program: &'a mut Program,
    uses: HashMap<At, Rc<Uses>>,
    users: HashMap<At, Rc<Users>>,
    replacing: HashMap<At, Rc<(Vec<At>, bool)>>,
    pub visited: usize,
}

impl<'a> Walker<'a> {
    pub fn new(program: &'a mut Program, work: u64) -> Self {
        program.patience = program.worked.saturating_add(work);
        Self {
            program,
            uses: HashMap::new(),
            users: HashMap::new(),
            replacing: HashMap::new(),
            visited: 0,
        }
    }

    /// A class stands for its constructor, and one declaration for all overloads.
    pub fn node(&self, at: At) -> At {
        let at = self.program.whole(at);
        let def = self.program.def(at);
        match (def.this, def.name) {
            (This::Def(class), Some(name))
                if def.kind == DefKind::Method && constructs(&self.program.text(name)) =>
            {
                self.program.whole((at.0, class))
            }
            _ => at,
        }
    }

    fn uses(&mut self, at: At) -> Rc<Uses> {
        if let Some(known) = self.uses.get(&at) {
            return known.clone();
        }
        self.visited += 1;
        let (found, whole) = self.program.uses_inside(at);
        let mut out = Uses {
            whole,
            ..Uses::default()
        };
        let mut seen = HashSet::new();
        for (link, targets) in found {
            if matches!(link.status, Status::Unresolved | Status::Value) {
                if link.kind == LinkKind::Call {
                    out.open.push(link);
                }
                continue;
            }
            for to in targets {
                let to = self.node(to);
                let kind = self.program.def(to).kind;
                let via = match link.kind {
                    LinkKind::Call => Via::Call,
                    // A type that is only named is not a step.
                    _ if matches!(kind, DefKind::Function | DefKind::Method | DefKind::Class) => {
                        Via::Passes
                    }
                    _ => continue,
                };
                if to != at && seen.insert((to, via)) {
                    out.hops.push(Hop {
                        from: at,
                        to,
                        via,
                        tier: sure(&link),
                        link: link.clone(),
                        through: None,
                    });
                }
            }
        }
        if matches!(
            self.program.def(at).kind,
            DefKind::Class | DefKind::Interface
        ) {
            for (link, targets) in self.program.bases_of(at) {
                for to in targets {
                    let to = self.program.whole(to);
                    if to != at && seen.insert((to, Via::Extends)) {
                        out.hops.push(Hop {
                            from: at,
                            to,
                            via: Via::Extends,
                            tier: sure(&link),
                            link: link.clone(),
                            through: None,
                        });
                    }
                }
            }
        }
        let out = Rc::new(out);
        self.uses.insert(at, out.clone());
        out
    }

    /// Methods that replace one, however far down.
    fn replacing(&mut self, method: At) -> Rc<(Vec<At>, bool)> {
        if let Some(known) = self.replacing.get(&method) {
            return known.clone();
        }
        let def = self.program.def(method);
        let mut out = (Vec::new(), true);
        if let (DefKind::Method, Some(name)) = (def.kind, def.name) {
            let name = self.program.text(name);
            if self.program.source.containing(&name).len() > MAX_HOLDERS {
                out.1 = false;
            } else {
                let mut all = self.program.definitions_of(&name, None, None);
                out.1 = all.len() <= MAX_NAMESAKES;
                all.truncate(MAX_NAMESAKES);
                for one in all {
                    if one != method && self.program.replaced(one).contains(&method) {
                        out.0.push(one);
                    }
                }
            }
        }
        let out = Rc::new(out);
        self.replacing.insert(method, out.clone());
        out
    }

    fn users(&mut self, at: At) -> Rc<Users> {
        if let Some(known) = self.users.get(&at) {
            return known.clone();
        }
        self.visited += 1;
        let mut out = Users {
            whole: true,
            ..Users::default()
        };
        let mut all = vec![at];
        if self.program.def(at).kind == DefKind::Class {
            all.extend(self.program.together(at));
        }
        let mut seen = HashSet::new();
        for one in all {
            let found = self.program.incoming(one);
            out.whole &= !found.capped;
            out.unread += found.unread;
            for relation in found.relations {
                let place = relation.link.from.as_ref();
                let Some(from) = place.and_then(|p| self.program.at(p)) else {
                    continue;
                };
                // The functions around a nested one hold its code.
                let around = self.program.together(from);
                let outer = self.program.def(from).kind != DefKind::Class;
                let mut holders = vec![self.node(from)];
                holders.extend(around.into_iter().filter(|_| outer).map(|a| self.node(a)));
                holders.dedup();
                let via = match (relation.link.kind, relation.tier) {
                    (LinkKind::Call, Tier::Possible) => Via::Dispatch,
                    (LinkKind::Call, _) => Via::Call,
                    (LinkKind::Reference, _) => Via::Passes,
                    (LinkKind::Base, _) => Via::Extends,
                    _ => continue,
                };
                if relation.tier > Tier::Possible {
                    if via == Via::Call {
                        out.open.push((holders[0], relation.link));
                    }
                    continue;
                }
                for from in holders {
                    if from != at && seen.insert((from, via)) {
                        out.hops.push(Hop {
                            from,
                            to: at,
                            via,
                            tier: relation.tier,
                            link: relation.link.clone(),
                            through: relation.through.clone(),
                        });
                    }
                }
            }
        }
        out.whole &= self.program.worked < self.program.patience;
        let out = Rc::new(out);
        self.users.insert(at, out.clone());
        out
    }

    /// The steps that lead away from a definition, of the kinds asked for. The flag tells whether these are all.
    pub fn onward(&mut self, at: At, kinds: &[Via]) -> (Vec<Hop>, bool) {
        let uses = self.uses(at);
        let mut whole = uses.whole;
        let mut out: Vec<Hop> = Vec::new();
        for hop in &uses.hops {
            if kinds.contains(&hop.via) {
                out.push(hop.clone());
            }
            if hop.via == Via::Call && kinds.contains(&Via::Dispatch) {
                let others = self.replacing(hop.to);
                whole &= others.1;
                for to in &others.0 {
                    out.push(Hop {
                        from: at,
                        to: *to,
                        via: Via::Dispatch,
                        tier: Tier::Possible,
                        link: hop.link.clone(),
                        through: Some(self.program.place(hop.to)),
                    });
                }
            }
        }
        (out, whole)
    }

    /// The steps that lead to a definition.
    pub fn backward(&mut self, at: At, kinds: &[Via]) -> (Vec<Hop>, bool) {
        let users = self.users(at);
        let fits = |h: &&Hop| kinds.contains(&h.via);
        let hops = users.hops.iter().filter(fits).cloned().collect();
        (hops, users.whole)
    }

    fn spent(&self, bounds: &Bounds) -> bool {
        self.visited >= bounds.nodes || self.program.worked >= self.program.patience
    }

    /// Takes one end a step further. Returns the definitions where it meets the other one.
    fn widen(
        &mut self,
        side: &mut Side,
        other: &Side,
        forward: bool,
        kinds: &[Via],
        bounds: &Bounds,
        capped: &mut bool,
    ) -> Vec<At> {
        let mut next = Vec::new();
        let mut met = Vec::new();
        side.depth += 1;
        for at in std::mem::take(&mut side.edge) {
            if self.spent(bounds) {
                *capped = true;
                break;
            }
            let (hops, whole) = match forward {
                true => self.onward(at, kinds),
                false => self.backward(at, kinds),
            };
            *capped |= !whole;
            for hop in hops {
                let to = if forward { hop.to } else { hop.from };
                if side.seen.contains_key(&to) {
                    continue;
                }
                side.seen.insert(to, (side.depth, Some(hop)));
                next.push(to);
                if other.seen.contains_key(&to) {
                    met.push(to);
                }
            }
        }
        side.edge = next;
        met
    }

    /// What it costs to take one end a step further, in definitions to resolve.
    fn price(&self, side: &Side, forward: bool) -> usize {
        let one = |at: &At| match forward {
            true if self.uses.contains_key(at) => 0,
            true => 1,
            false if self.users.contains_key(at) => 0,
            false => {
                let name = self.program.def(*at).name.map(|n| self.program.text(n));
                1 + name.map_or(0, |n| self.program.source.containing(&n).len()) / PER_USER
            }
        };
        side.edge.iter().map(one).sum()
    }

    fn meet(
        &mut self,
        sources: &[At],
        targets: &[At],
        kinds: &[Via],
        search: Search,
        bounds: &Bounds,
        capped: &mut bool,
    ) -> (Vec<Vec<Hop>>, Side) {
        let mut ahead = Side::new(sources);
        let mut behind = Side::new(targets);
        let mut ways = Vec::new();
        while ahead.depth + behind.depth < bounds.depth
            && !ahead.edge.is_empty()
            && !behind.edge.is_empty()
        {
            let forward = match search {
                Search::Forward => true,
                Search::Backward => false,
                Search::Turns => ahead.depth <= behind.depth,
                Search::Cheaper => self.price(&ahead, true) <= self.price(&behind, false),
            };
            let mut met = match forward {
                true => self.widen(&mut ahead, &behind, true, kinds, bounds, capped),
                false => self.widen(&mut behind, &ahead, false, kinds, bounds, capped),
            };
            if !met.is_empty() {
                met.sort_by_key(|at| ahead.seen[at].0 + behind.seen[at].0);
                for at in met.into_iter().take(bounds.ways) {
                    let mut way = ahead.trail(at, true);
                    way.reverse();
                    way.extend(behind.trail(at, false));
                    ways.push(way);
                }
                break;
            }
            if self.spent(bounds) {
                *capped = true;
                break;
            }
        }
        (ways, ahead)
    }

    /// How one of `sources` leads to one of `targets`. The surest kinds of step are tried first, and less sure ones
    /// only where those do not connect the two.
    pub fn connect(
        &mut self,
        sources: &[At],
        targets: &[At],
        kinds: &[Via],
        search: Search,
        bounds: &Bounds,
    ) -> Ways {
        let nodes = |all: &[At], w: &Self| -> Vec<At> {
            let mut out: Vec<At> = Vec::new();
            for at in all {
                let at = w.node(*at);
                if !out.contains(&at) {
                    out.push(at);
                }
            }
            out
        };
        let (sources, targets) = (nodes(sources, self), nodes(targets, self));
        let mut out = Ways::default();
        let types = |all: &[At], w: &Self| {
            let kind = |at: &At| w.program.def(*at).kind;
            all.iter()
                .all(|a| matches!(kind(a), DefKind::Class | DefKind::Interface))
        };
        let related = types(&sources, self) && types(&targets, self);
        let mut stages: Vec<Vec<Via>> = Vec::new();
        for upto in [if related { 2 } else { 1 }, 3, Via::ALL.len()] {
            let stage: Vec<Via> = Via::ALL[..upto]
                .iter()
                .filter(|v| kinds.contains(v))
                .copied()
                .collect();
            if !stage.is_empty() && stages.last() != Some(&stage) {
                stages.push(stage);
            }
        }
        let mut reached = Side::new(&sources);
        for stage in stages {
            let mut capped = false;
            let (ways, ahead) = self.meet(&sources, &targets, &stage, search, bounds, &mut capped);
            out.capped = capped;
            if ahead.seen.len() >= reached.seen.len() {
                reached = ahead;
            }
            if !ways.is_empty() {
                out.ways = ways;
                break;
            }
            if self.spent(bounds) {
                break;
            }
        }
        if out.ways.is_empty() {
            self.leads(&targets, &reached, &mut out);
        }
        out.unread = self.users.values().map(|u| u.unread).sum();
        out.visited = self.visited;
        out
    }

    /// All kinds of step at once, to measure what trying the surest first is worth.
    pub fn connect_plain(
        &mut self,
        sources: &[At],
        targets: &[At],
        kinds: &[Via],
        search: Search,
        bounds: &Bounds,
    ) -> Ways {
        let all = |ends: &[At], w: &Self| ends.iter().map(|at| w.node(*at)).collect::<Vec<_>>();
        let (sources, targets) = (all(sources, self), all(targets, self));
        let mut capped = false;
        let (ways, _) = self.meet(&sources, &targets, kinds, search, bounds, &mut capped);
        Ways {
            ways,
            capped,
            visited: self.visited,
            ..Ways::default()
        }
    }

    /// Calls by the target's name that could not be bound, those the source gets to first.
    fn leads(&mut self, targets: &[At], reached: &Side, out: &mut Ways) {
        let names: HashSet<String> = targets
            .iter()
            .filter_map(|t| self.program.def(*t).name)
            .map(|n| self.program.text(n).to_string())
            .collect();
        let mut found: Vec<Lead> = Vec::new();
        for (at, uses) in &self.uses {
            for link in uses.open.iter().filter(|l| names.contains(&l.name)) {
                found.push(Lead {
                    from: *at,
                    link: link.clone(),
                    reached: None,
                });
            }
        }
        for users in targets.iter().filter_map(|t| self.users.get(t)) {
            for (from, link) in &users.open {
                found.push(Lead {
                    from: *from,
                    link: link.clone(),
                    reached: None,
                });
            }
        }
        for lead in &mut found {
            if reached.seen.contains_key(&lead.from) {
                let mut way = reached.trail(lead.from, true);
                way.reverse();
                lead.reached = Some(way);
            }
        }
        found.sort_by(|a, b| {
            let key = |l: &Lead| {
                let steps = l.reached.as_ref().map_or(usize::MAX, Vec::len);
                (steps, l.link.path.clone(), l.link.line, l.link.column)
            };
            key(a).cmp(&key(b))
        });
        found.dedup_by_key(|l| (l.link.path.clone(), l.link.line, l.link.column));
        out.leads = found;
    }
}

impl Drop for Walker<'_> {
    fn drop(&mut self) {
        self.program.patience = u64::MAX;
    }
}

fn sure(link: &Link) -> Tier {
    match link.compiled {
        true => Tier::Compiler,
        false => Tier::Inferred,
    }
}
