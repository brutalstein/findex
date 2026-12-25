//! What the static analysis of `findex-semantics` says about the functions that compete for a
//! report: who calls, names or replaces whom. Only the files of the likeliest functions are
//! resolved, so the cost has a bound whatever the project's size.

use super::functions::{own, Function};
use crate::{semantic, Result};
use findex_semantics::{supported, Link, LinkKind, Status};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// Functions whose files are resolved, and how many files and bytes that may be.
const SEEDS: usize = 80;
const FILES: usize = 24;
const MAX_FILE: usize = 400_000;
const MAX_BYTES: usize = 1_500_000;
/// Questions the resolver may ask itself for all of them. 95% of 299 development reports need fewer than 180,000; the few
/// that need millions took up to nine seconds.
const RESOLVING: u64 = 300_000;
/// Definitions one use may be bound to before it says nothing.
const TARGETS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Use {
    Call,
    Reference,
    Override,
    Type,
}

/// `from` uses `to`, both as indexes of the competing functions.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Edge {
    pub from: usize,
    pub to: usize,
    pub kind: Use,
    /// One over the number of definitions the use may be bound to.
    pub weight: f32,
    pub line: u32,
}

#[derive(Default)]
pub(crate) struct Links {
    pub edges: Vec<Edge>,
    /// Calls that could not be bound: the function around them and the name they call.
    pub open: Vec<(usize, String)>,
}

/// Uses among the functions, from the files of the best scored ones.
pub(crate) fn between(
    project: &Path,
    database: &Path,
    functions: &[Function],
    scores: &[f32],
) -> Result<Links> {
    let mut order: Vec<usize> = (0..functions.len()).collect();
    order.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]).then(a.cmp(b)));
    let (mut files, mut bytes): (Vec<String>, usize) = (Vec::new(), 0);
    for index in order.into_iter().take(SEEDS) {
        let f = &functions[index];
        if files.len() >= FILES {
            break;
        }
        if !supported(&f.path) || f.file_bytes > MAX_FILE || files.contains(&f.path) {
            continue;
        }
        if bytes + f.file_bytes > MAX_BYTES {
            continue;
        }
        bytes += f.file_bytes;
        files.push(f.path.clone());
    }
    if files.is_empty() {
        return Ok(Links::default());
    }
    let links = semantic::ask(project, database, None, move |program| {
        let all = program.links_within(&files, RESOLVING);
        all.into_iter()
            .filter(|l| !l.to.is_empty() || l.kind == LinkKind::Call)
            .collect::<Vec<Link>>()
    })?;
    let mut by_path: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, f) in functions.iter().enumerate() {
        by_path.entry(&f.path).or_default().push(index);
    }
    let mut known: HashMap<(&str, u32), Option<usize>> = HashMap::new();
    let mut out = Links::default();
    let mut seen = BTreeSet::new();
    for link in &links {
        let kind = match link.kind {
            LinkKind::Call => Use::Call,
            LinkKind::Reference => Use::Reference,
            LinkKind::Override => Use::Override,
            LinkKind::Type => Use::Type,
            _ => continue,
        };
        let mut at = |path, line| innermost(&by_path, functions, &mut known, path, line);
        let Some(from) = at(link.path.as_str(), link.line) else {
            continue;
        };
        if link.to.is_empty() {
            if link.status == Status::Unresolved {
                out.open.push((from, link.name.clone()));
            }
            continue;
        }
        let count = link.to.len().min(TARGETS);
        for to in link.to.iter().take(TARGETS) {
            let Some(to) = at(to.path.as_str(), to.line).filter(|to| *to != from) else {
                continue;
            };
            if seen.insert((from, to, kind as u8, count)) {
                out.edges.push(Edge {
                    from,
                    to,
                    kind,
                    weight: 1.0 / count as f32,
                    line: link.line,
                });
            }
        }
    }
    Ok(out)
}

/// The innermost competing function around a line.
fn innermost<'a>(
    by_path: &HashMap<&str, Vec<usize>>,
    functions: &[Function],
    known: &mut HashMap<(&'a str, u32), Option<usize>>,
    path: &'a str,
    line: u32,
) -> Option<usize> {
    *known.entry((path, line)).or_insert_with(|| {
        let around = by_path.get(path)?.iter().copied().filter(|i| {
            let f = &functions[*i];
            f.first <= line as usize && line as usize <= f.last
        });
        around.max_by_key(|i| (functions[*i].first, usize::MAX - functions[*i].last, *i))
    })
}

/// Places of the signals a function gets from the others, in the order of the weights.
pub(crate) mod near {
    crate::ranker::signals! { ALL:
        CALLEE_OF_BEST,
        CALLER_OF_BEST,
        CALLEE_SUM,
        CALLER_SUM,
        OVERRIDE,
        NAMED_BY_BEST,
        NAMES_BEST,
        WALK,
        USED_BY,
        USES,
        TYPE_OF,
        CALLEE_OF_NAMED,
        CALLEE_OF_SHORT,
        CALLEE_TWICE_REMOVED,
        ONLY_CALLEE,
        CALLER_OF_NAMED,
        CALLEE_OF_FIRST,
        FILE_BEST,
        FILE_MASS,
        PLACE_IN_FILE,
        AHEAD_IN_FILE,
        FILE_SECOND,
        BESIDE,
    }
}
pub type LinkSignals = [f32; near::ALL.len()];

/// Lines of a function that only passes a call on.
const SHORT: f32 = 6.0;
/// Steps of the walk along uses, and the part of it that moves on at each step.
const STEPS: usize = 15;
const MOVES: f32 = 0.4;

/// Signals a function gets from the others: from those it uses, those that use it and those in
/// its file. `scores` come from the functions alone.
pub(crate) fn signals(functions: &[Function], scores: &[f32], edges: &[Edge]) -> Vec<LinkSignals> {
    let count = functions.len();
    let mut out = vec![[0.0; near::ALL.len()]; count];
    if count == 0 {
        return out;
    }
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]).then(a.cmp(b)));
    let best = scores[order[0]];
    let total: f32 = scores.iter().map(|s| (s - best).exp()).sum();
    let mut chance = vec![0.0_f32; count];
    for index in order.iter().take(SEEDS) {
        chance[*index] = (scores[*index] - best).exp() / total;
    }
    from_uses(functions, &chance, edges, order[0], &mut out);
    from_file(functions, scores, best, &mut out);
    out
}

fn from_uses(
    functions: &[Function],
    chance: &[f32],
    edges: &[Edge],
    first: usize,
    out: &mut [LinkSignals],
) {
    let count = functions.len();
    // A function called and named by the same one counts once.
    let mut pairs: Vec<(usize, usize, f32)> = edges
        .iter()
        .filter(|e| matches!(e.kind, Use::Call | Use::Reference))
        .map(|e| (e.from, e.to, e.weight))
        .collect();
    pairs.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(b.2.total_cmp(&a.2)));
    pairs.dedup_by_key(|p| (p.0, p.1));
    let (mut uses, mut users) = (vec![0.0_f32; count], vec![0.0_f32; count]);
    for (from, to, _) in &pairs {
        uses[*from] += 1.0;
        users[*to] += 1.0;
    }
    let raise = |slot: &mut f32, value: f32| *slot = slot.max(value);
    for e in edges {
        let (a, b, w) = (e.from, e.to, e.weight);
        match e.kind {
            Use::Call => {
                raise(&mut out[b][near::CALLEE_OF_BEST], chance[a] * w);
                raise(&mut out[a][near::CALLER_OF_BEST], chance[b] * w);
                out[b][near::CALLEE_SUM] += chance[a] * w / uses[a].sqrt();
                out[a][near::CALLER_SUM] += chance[b] * w / users[b].sqrt();
            }
            Use::Reference => {
                raise(&mut out[b][near::NAMED_BY_BEST], chance[a] * w);
                raise(&mut out[a][near::NAMES_BEST], chance[b] * w);
            }
            Use::Override => {
                raise(&mut out[b][near::OVERRIDE], chance[a]);
                raise(&mut out[a][near::OVERRIDE], chance[b]);
            }
            Use::Type => {
                raise(&mut out[b][near::TYPE_OF], chance[a]);
                raise(&mut out[a][near::TYPE_OF], chance[b]);
            }
        }
    }
    let mut around = pairs.clone();
    let replaced = edges.iter().filter(|e| e.kind == Use::Override);
    around.extend(replaced.map(|e| (e.from, e.to, e.weight)));
    let mut degree = vec![0.0_f32; count];
    for (a, b, w) in &around {
        degree[*a] += w;
        degree[*b] += w;
    }
    let mut held = chance.to_vec();
    if !around.is_empty() {
        for _ in 0..STEPS {
            let mut next: Vec<f32> = (0..count)
                .map(|i| if degree[i] == 0.0 { held[i] } else { 0.0 })
                .collect();
            for (a, b, w) in &around {
                next[*b] += w * held[*a] / degree[*a];
                next[*a] += w * held[*b] / degree[*b];
            }
            for i in 0..count {
                held[i] = (1.0 - MOVES) * chance[i] + MOVES * next[i];
            }
        }
        for i in 0..count {
            out[i][near::WALK] = ((held[i] + 1e-6) / (chance[i] + 1e-6)).ln();
        }
    }
    let mut called: HashMap<usize, Vec<usize>> = HashMap::new();
    for (a, b, _) in &pairs {
        called.entry(*a).or_default().push(*b);
    }
    let named = |i: usize| functions[i].signals[own::NAME_WRITTEN] > 0.0;
    let short = SHORT.ln() + 1e-6;
    for (a, b, _) in &pairs {
        let (a, b) = (*a, *b);
        let share = 1.0 / uses[a].sqrt();
        if named(a) {
            raise(&mut out[b][near::CALLEE_OF_NAMED], share);
            for c in called.get(&b).into_iter().flatten().filter(|c| **c != a) {
                raise(
                    &mut out[*c][near::CALLEE_TWICE_REMOVED],
                    share / uses[b].sqrt(),
                );
            }
        }
        if named(b) {
            out[a][near::CALLER_OF_NAMED] = 1.0;
        }
        if functions[a].signals[own::LINES] <= short {
            raise(&mut out[b][near::CALLEE_OF_SHORT], chance[a].sqrt());
        }
        if uses[a] == 1.0 {
            raise(&mut out[b][near::ONLY_CALLEE], chance[a].sqrt());
        }
        if a == first {
            out[b][near::CALLEE_OF_FIRST] = 1.0;
        }
    }
    for i in 0..count {
        for slot in [
            near::CALLEE_OF_BEST,
            near::CALLER_OF_BEST,
            near::CALLEE_SUM,
            near::CALLER_SUM,
            near::OVERRIDE,
            near::NAMED_BY_BEST,
            near::NAMES_BEST,
            near::TYPE_OF,
        ] {
            out[i][slot] = out[i][slot].sqrt();
        }
        out[i][near::USED_BY] = users[i].ln_1p();
        out[i][near::USES] = uses[i].ln_1p();
    }
}

fn from_file(functions: &[Function], scores: &[f32], best: f32, out: &mut [LinkSignals]) {
    let total: f32 = scores.iter().map(|s| (s - best).exp()).sum();
    let mut start = 0;
    while start < functions.len() {
        let file = functions[start].file;
        let inside = functions[start..].iter().take_while(|f| f.file == file);
        let end = start + inside.count();
        let mut order: Vec<usize> = (start..end).collect();
        order.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]).then(a.cmp(b)));
        let top = scores[order[0]];
        let second = order.get(1).map_or(-6.0, |i| (scores[*i] - top).max(-6.0));
        let mass: f32 = order.iter().map(|i| (scores[*i] - best).exp()).sum();
        for (place, index) in order.iter().enumerate() {
            let s = &mut out[*index];
            s[near::FILE_BEST] = top - best;
            s[near::FILE_MASS] = (mass / total + 1e-4).ln();
            s[near::PLACE_IN_FILE] = 1.0 / (1.0 + place as f32);
            s[near::AHEAD_IN_FILE] = (place as f32).ln_1p();
            s[near::FILE_SECOND] = second;
        }
        start = end;
    }
    for (index, s) in out.iter_mut().enumerate() {
        let score = |i: Option<usize>| i.and_then(|i| scores.get(i)).map_or(-9.0, |s| s - best);
        let beside = score(index.checked_sub(1)).max(score(Some(index + 1)));
        s[near::BESIDE] = beside.max(-9.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn function(file: usize, name: &str) -> Function {
        Function {
            file,
            path: format!("{file}.py"),
            hash: String::new(),
            file_bytes: 0,
            name: name.to_owned(),
            kind: "function".to_owned(),
            container: None,
            first: 1,
            last: 9,
            signals: [0.0; own::ALL.len()],
        }
    }

    fn call(from: usize, to: usize) -> Edge {
        Edge {
            from,
            to,
            kind: Use::Call,
            weight: 1.0,
            line: 1,
        }
    }

    #[test]
    fn what_a_likely_function_calls_gains_and_a_helper_of_everyone_gains_less() {
        // 0 is likely and calls 1, its own helper; 3 to 7 all call 2.
        let functions: Vec<Function> = (0..8).map(|i| function(i, "f")).collect();
        let mut scores = vec![0.0; 8];
        scores[0] = 4.0;
        let mut edges = vec![call(0, 1), call(0, 2)];
        edges.extend((3..8).map(|i| call(i, 2)));
        let out = signals(&functions, &scores, &edges);
        assert_eq!(out[1][near::CALLEE_OF_FIRST], 1.0);
        assert!(out[1][near::CALLEE_OF_BEST] > 0.0);
        assert_eq!(out[1][near::CALLER_OF_BEST], 0.0);
        assert!(out[0][near::CALLER_OF_BEST] > 0.0);
        assert!(out[2][near::USED_BY] > out[1][near::USED_BY]);
        // The caller of a function that many use learns less from it than the caller of a private one.
        let mut other = scores.clone();
        other[1] = 4.0;
        other[2] = 4.0;
        other[0] = 0.0;
        let out = signals(&functions, &other, &[call(3, 1), call(4, 2), call(5, 2)]);
        assert!(out[3][near::CALLER_SUM] > out[4][near::CALLER_SUM]);
    }

    #[test]
    fn a_use_with_many_possible_targets_counts_less_and_no_use_counts_nothing() {
        let functions: Vec<Function> = (0..3).map(|i| function(i, "f")).collect();
        let sure = signals(&functions, &[3.0, 0.0, 0.0], &[call(0, 1)]);
        let open = Edge {
            weight: 0.25,
            ..call(0, 1)
        };
        let open = signals(&functions, &[3.0, 0.0, 0.0], &[open]);
        assert!(sure[1][near::CALLEE_OF_BEST] > open[1][near::CALLEE_OF_BEST]);
        let none = signals(&functions, &[3.0, 0.0, 0.0], &[]);
        assert!(none
            .iter()
            .all(|s| s[..near::FILE_BEST].iter().all(|v| *v == 0.0)));
        assert!(signals(&[], &[], &[]).is_empty());
    }
}
