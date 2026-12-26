//! What the static analysis of `findex-semantics` says about the functions listed for a report:
//! who calls, names or replaces whom. Only what stands in them is resolved, so the cost has
//! a bound whatever the project's size. It does not change their order: on 3,893 reports it did not help.

use super::functions::Function;
use crate::{semantic, Result};
use findex_semantics::{supported, Link, LinkKind, Status};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// Files over this size are not read for it.
const MAX_FILE: usize = 400_000;
/// Questions the resolver may ask itself for all of the functions.
const RESOLVING: u64 = 60_000;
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
    pub line: u32,
}

#[derive(Default)]
pub(crate) struct Links {
    pub edges: Vec<Edge>,
    /// Calls that could not be bound: the function around them and the name they call.
    pub open: Vec<(usize, String)>,
}

/// Uses among the `listed` functions, likeliest first, from their files.
pub(crate) fn between(
    project: &Path,
    database: &Path,
    functions: &[Function],
    listed: &[usize],
) -> Result<Links> {
    let listed = listed.iter().map(|index| &functions[*index]);
    let places: Vec<(String, u32, u32)> = listed
        .filter(|f| supported(&f.path) && f.file_bytes <= MAX_FILE)
        .map(|f| (f.path.clone(), f.first as u32, f.last as u32))
        .collect();
    if places.is_empty() {
        return Ok(Links::default());
    }
    let links = semantic::ask(project, database, None, move |program| {
        let all = program.links_within(&places, RESOLVING);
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
        for to in link.to.iter().take(TARGETS) {
            let Some(to) = at(to.path.as_str(), to.line).filter(|to| *to != from) else {
                continue;
            };
            if seen.insert((from, to, kind as u8)) {
                out.edges.push(Edge {
                    from,
                    to,
                    kind,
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
