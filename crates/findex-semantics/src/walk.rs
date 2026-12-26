//! Ways between definitions over several steps: by which calls, replaced methods, handed-over functions and base
//! classes one of them leads to another. Every step is a use that was resolved in the source; a name alone never is.

use crate::infer::*;
use crate::ir::*;
use crate::query::Tier;
use crate::resolve::{constructs, Link, LinkKind, Place, Status};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

/// Definitions of one name that are looked at as methods that replace it, and files that may hold them.
const MAX_NAMESAKES: usize = 96;
const MAX_HOLDERS: usize = 300;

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
    pub const NAMES: [&'static str; 4] = ["call", "extends", "dispatch", "passes"];

    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        let at = Self::NAMES.iter().position(|name| *name == word)?;
        Some(Self::ALL[at])
    }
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

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    /// Steps in a way.
    pub depth: usize,
    /// Definitions whose uses or users are resolved.
    pub nodes: usize,
    /// Steps of inference, counted instead of time so that every machine gives the same answer.
    pub work: u64,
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
    /// The shortest one to each target, made of the surest kinds of step that lead there at all.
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

/// What a search has got to, and by which last step.
pub struct Reached {
    seen: HashMap<At, (usize, Option<Hop>)>,
    pub capped: bool,
}

impl Reached {
    #[must_use]
    pub fn holds(&self, at: At) -> bool {
        self.seen.contains_key(&at)
    }

    /// The steps from a start to `at`, in order.
    #[must_use]
    pub fn way(&self, mut at: At) -> Vec<Hop> {
        let mut out = Vec::new();
        while let Some((_, Some(hop))) = self.seen.get(&at) {
            at = hop.from;
            out.push(hop.clone());
        }
        out.reverse();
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

    /// Everything the starts lead to, nearest first, until each of `until` is reached or a bound is. Going forward only
    /// costs least: what a definition uses is written in it, while who uses it has to be looked for everywhere.
    pub fn spread(
        &mut self,
        starts: &[At],
        until: &[At],
        kinds: &[Via],
        bounds: &Bounds,
    ) -> Reached {
        let mut out = Reached {
            seen: starts.iter().map(|at| (*at, (0, None))).collect(),
            capped: false,
        };
        let mut left = until.iter().filter(|at| !starts.contains(at)).count();
        let sought = left > 0;
        let mut queue: VecDeque<(At, usize)> = starts.iter().map(|at| (*at, 0)).collect();
        while let Some((at, steps)) = queue.pop_front() {
            if steps >= bounds.depth {
                continue;
            }
            if self.spent(bounds) {
                out.capped = true;
                break;
            }
            let (hops, whole) = self.onward(at, kinds);
            out.capped |= !whole;
            for hop in hops {
                let to = hop.to;
                if out.seen.contains_key(&to) {
                    continue;
                }
                out.seen.insert(to, (steps + 1, Some(hop)));
                queue.push_back((to, steps + 1));
                left -= usize::from(sought && until.contains(&to));
            }
            if sought && left == 0 {
                break;
            }
        }
        out
    }

    /// The node of what is declared at a line.
    pub fn at_line(&mut self, path: &str, line: u32) -> Option<At> {
        let at = self.program.definition_at(path, line)?;
        Some(self.node(at))
    }

    /// The same definitions as nodes, each once.
    pub fn nodes(&self, all: &[At]) -> Vec<At> {
        let mut out: Vec<At> = Vec::new();
        for at in all {
            let at = self.node(*at);
            if !out.contains(&at) {
                out.push(at);
            }
        }
        out
    }

    /// How one of `sources` leads to each of `targets`. The surest kinds of step are tried first, and less sure ones only
    /// where those do not lead there.
    pub fn connect(
        &mut self,
        sources: &[At],
        targets: &[At],
        kinds: &[Via],
        bounds: &Bounds,
    ) -> Ways {
        let (sources, targets) = (self.nodes(sources), self.nodes(targets));
        let mut out = Ways::default();
        let class = |at: &At| {
            let kind = self.program.def(*at).kind;
            matches!(kind, DefKind::Class | DefKind::Interface)
        };
        let related = sources.iter().chain(&targets).all(class);
        let mut stages: Vec<Vec<Via>> = Vec::new();
        for upto in [if related { 2 } else { 1 }, 3, Via::ALL.len()] {
            let all = Via::ALL[..upto].iter().copied();
            let stage: Vec<Via> = all.filter(|v| kinds.contains(v)).collect();
            if !stage.is_empty() && stages.last() != Some(&stage) {
                stages.push(stage);
            }
        }
        let mut last = None;
        let mut spent = false;
        for stage in &stages {
            let reached = self.spread(&sources, &targets, stage, bounds);
            for target in &targets {
                let known = |way: &Vec<Hop>| way.last().map(|h| h.to) == Some(*target);
                if reached.holds(*target) && !out.ways.iter().any(known) {
                    out.ways.push(reached.way(*target));
                }
            }
            out.ways.retain(|w| !w.is_empty());
            spent = reached.capped;
            last = Some(reached);
            if !out.ways.is_empty() || self.spent(bounds) {
                break;
            }
        }
        out.capped = spent && out.ways.is_empty();
        if let (true, Some(reached)) = (out.ways.is_empty(), last) {
            self.look_back(&targets, &reached, kinds, bounds, &mut out);
        }
        out.unread = self.users.values().map(|u| u.unread).sum();
        out.visited = self.visited;
        out
    }

    /// Before saying that nothing leads there: who uses the targets, and which calls by their names could not be bound?
    fn look_back(
        &mut self,
        targets: &[At],
        reached: &Reached,
        kinds: &[Via],
        bounds: &Bounds,
        out: &mut Ways,
    ) {
        for target in targets {
            let (hops, whole) = self.backward(*target, kinds);
            out.capped |= !whole;
            let near = |h: &&Hop| {
                let steps = reached.seen.get(&h.from).map(|(steps, _)| *steps);
                steps.is_some_and(|s| s < bounds.depth)
            };
            if let Some(hop) = hops.iter().filter(near).min_by_key(|h| h.via) {
                let mut way = reached.way(hop.from);
                way.push(hop.clone());
                out.ways.push(way);
            }
        }
        if out.ways.is_empty() {
            self.leads(targets, reached, out);
        }
    }

    /// Calls by the target's name that could not be bound, those the source gets to first.
    fn leads(&mut self, targets: &[At], reached: &Reached, out: &mut Ways) {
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
            if reached.holds(lead.from) {
                lead.reached = Some(reached.way(lead.from));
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
