//! How definitions of a project are connected over several steps, with the source that shows each step.
//!
//! The ways come from `findex_semantics::walk`, which resolves every step in source that was checked against its hash.
//! This module finds where to start, chooses what to show within a budget, and says what is certain, what is only
//! possible and what could not be found out. It describes relationships in the source, not what ran.

use crate::trace::{find, line_of, live};
use crate::{storage_dir, Result};
use findex_index::semantic::ask;
use findex_index::{estimated_tokens, Likely};
use findex_semantics::query::Tier;
use findex_semantics::walk::{Bounds, Hop, Via, Walker};
use findex_semantics::{At, Program};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path as FilePath;

pub const MAX_BUDGET: usize = 8000;
/// Definitions whose uses are resolved for one question, and steps of inference spent on them.
const NODES: usize = 400;
const WORK: u64 = 1_000_000;
/// Functions that may be meant by a question in plain words, and how far each is followed.
const STARTS: usize = 100;
const NEAR: usize = 48;
/// What a step takes from the fit of a path.
const FAR: f32 = 0.02;
/// What a fit to the whole question counts, where 1 is a fit to a half.
const WHOLE: f32 = 0.5;
/// How well a definition fits that the question names, where the likeliest other one has 1.
const NAMED: f32 = 2.0;
/// Why a path is shown when its ends were not given.
const FITS: &str = "connects functions that fit the question";
/// Why a use of a definition is shown that the question names.
const USES: &str = "uses a definition the question names";
/// Names in a question that are looked up, definitions one of them may have, and uses of each definition that are shown.
const MAX_NAMES: usize = 6;
const MAX_SAME: usize = 4;
const MAX_USERS: usize = 8;
/// Definitions one symbol may stand for.
const MAX_MEANT: usize = 12;
const MAX_LEADS: usize = 5;
/// One path for this many tokens of budget, within limits.
const PER_PATH: usize = 100;
const PATHS: (usize, usize) = (4, 30);
/// Candidates shown before the second path.
const FIRST_CANDIDATES: usize = 6;

#[derive(Clone, Debug)]
pub struct Inquiry {
    /// In plain words; may be empty when both ends are given.
    pub question: String,
    /// `name`, `Owner.name`, `path:line` or `path:name`.
    pub from: Option<String>,
    pub to: Option<String>,
    /// Kinds of step that may be taken; all when empty.
    pub follow: Vec<Via>,
    pub depth: usize,
    pub budget: usize,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entity {
    pub path: String,
    pub line: u32,
    pub end_line: u32,
    pub name: String,
    pub kind: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct Step {
    pub from: Entity,
    pub to: Entity,
    pub kind: Via,
    /// compiler and inferred: bound to that definition. possible: may be, at run time.
    pub tier: Tier,
    /// Where the source shows it.
    pub path: String,
    pub line: u32,
    pub text: String,
    /// The method a dispatched call is bound to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub through: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Path {
    pub why: String,
    /// The least sure of its steps.
    pub tier: Tier,
    pub hops: Vec<Step>,
}

/// A call by the name that was looked for, whose target could not be found out.
#[derive(Clone, Debug, Serialize)]
pub struct Unresolved {
    pub from: Entity,
    pub path: String,
    pub line: u32,
    pub text: String,
    /// Known steps from the start to `from`; `None` when none is known.
    pub steps: Option<usize>,
}

/// Lines of source, as they were when their file had the hash in `digests`.
#[derive(Clone, Debug, Serialize)]
pub struct Excerpt {
    pub entity: Entity,
    /// Number and text of each line.
    pub lines: Vec<(u32, String)>,
}

const NO_PATH: &str =
    "unknown: static analysis found none, which is no proof that the two are not connected";

#[derive(Debug, Serialize)]
pub struct Investigation {
    pub from: Vec<Entity>,
    pub to: Vec<Entity>,
    pub paths: Vec<Path>,
    /// Functions that fit the words of the question and are on no path.
    pub candidates: Vec<Entity>,
    pub unresolved: Vec<Unresolved>,
    pub evidence: Vec<Excerpt>,
    /// Every known step within the depth was followed and every call by the wanted name was bound. That is no proof that
    /// nothing connects them. Never `true` for a question
    /// in plain words, whose ends are a guess.
    pub searched_every_known_step: bool,
    /// Said when there is no path, so that no reader takes the end of a search for proof.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_path_means: Option<&'static str>,
    pub definitions_followed: usize,
    pub digests: BTreeMap<String, String>,
    pub notes: Vec<String>,
    #[serde(skip)]
    budget: usize,
}

fn entity(program: &Program, at: At) -> Entity {
    let place = program.place(at);
    Entity {
        name: program.qualified(at),
        kind: place.kind,
        path: place.path,
        line: place.line,
        end_line: place.end_line,
    }
}

fn step(program: &mut Program, hop: &Hop) -> Step {
    Step {
        from: entity(program, hop.from),
        to: entity(program, hop.to),
        kind: hop.via,
        tier: hop.tier,
        path: hop.link.path.clone(),
        line: hop.link.line,
        text: line_of(program, &hop.link.path, hop.link.line),
        through: hop
            .through
            .as_ref()
            .map(|p| format!("{} {}:{}", p.name, p.path, p.line)),
    }
}

fn path(program: &mut Program, way: &[Hop], why: String) -> Path {
    let hops: Vec<Step> = way.iter().map(|hop| step(program, hop)).collect();
    let tier = hops.iter().map(|h| h.tier).max().unwrap_or(Tier::Inferred);
    Path { why, tier, hops }
}

/// Words of a question that are written like names of code: `save_all`, `Store.load`, `HttpClient`, `Response`.
fn names(question: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for (index, word) in question
        .split(|c: char| c.is_whitespace() || "`,;()[]{}\"'?!".contains(c))
        .filter(|w| !w.is_empty())
        .enumerate()
    {
        let word = word.trim_matches(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'));
        let inner = word.trim_matches('_');
        let capital = word.starts_with(char::is_uppercase) && index > 0;
        let mixed = inner.contains(['_', '.']) || inner.chars().skip(1).any(char::is_uppercase);
        let number = word.starts_with(|c: char| c.is_ascii_digit());
        if inner.len() > 2
            && !number
            && (capital || mixed || inner.len() < word.len())
            && !out.contains(&word)
        {
            out.push(word);
        }
    }
    out.truncate(4 * MAX_NAMES);
    out
}

/// The question and its two halves: a question about a connection mostly names one end in each, and the words of one end
/// drown those of the other.
fn parts(question: &str) -> Vec<&str> {
    let question = question.trim();
    let spaces = question.char_indices().filter(|(_, c)| c.is_whitespace());
    let middle = spaces.min_by_key(|(at, _)| at.abs_diff(question.len() / 2));
    match middle {
        Some((at, _)) => vec![question, &question[..at], &question[at..]],
        None => vec![question],
    }
}

/// Reconciles the index, then answers.
pub fn investigate(project: &FilePath, inquiry: &Inquiry) -> Result<Investigation> {
    findex_index::synchronize(project)?;
    let index = storage_dir(project)?.join("index.sqlite3");
    investigate_in_db(project, &index, inquiry)
}

/// Answers from an index that is already up to date.
pub fn investigate_in_db(
    project: &FilePath,
    index: &FilePath,
    inquiry: &Inquiry,
) -> Result<Investigation> {
    let guessed = inquiry.from.is_none() || inquiry.to.is_none();
    let mut likely = Vec::new();
    if guessed && !inquiry.question.trim().is_empty() {
        for part in parts(&inquiry.question) {
            likely.push(findex_index::likely(index, part, STARTS)?);
        }
    }
    let asked = inquiry.clone();
    let mut out = ask(project, index, None, move |program| {
        run(program, &asked, &likely)
    })?;
    let paths = out.files();
    let (digests, changed) = live(project, index, paths)?;
    out.digests = digests;
    if !changed.is_empty() {
        out.forget(&changed);
    }
    out.fit();
    Ok(out)
}

fn run(program: &mut Program, inquiry: &Inquiry, likely: &[Vec<Likely>]) -> Investigation {
    let mut out = Investigation {
        from: Vec::new(),
        to: Vec::new(),
        paths: Vec::new(),
        candidates: Vec::new(),
        unresolved: Vec::new(),
        evidence: Vec::new(),
        searched_every_known_step: false,
        missing_path_means: None,
        definitions_followed: 0,
        digests: BTreeMap::new(),
        notes: Vec::new(),
        budget: inquiry.budget.clamp(100, MAX_BUDGET),
    };
    let mut ends: [Vec<At>; 2] = [Vec::new(), Vec::new()];
    for (end, symbol) in [&inquiry.from, &inquiry.to].into_iter().enumerate() {
        let Some(symbol) = symbol else { continue };
        let mut found = find(program, symbol);
        if found.is_empty() {
            out.notes.push(format!(
                "no TypeScript, JavaScript or Python function, method, class or type named `{symbol}`"
            ));
            return out;
        }
        if found.len() > 1 {
            out.notes.push(format!(
                "`{symbol}` names {} definitions{}; ask for one as Owner.name or path:line",
                found.len(),
                if found.len() > MAX_MEANT {
                    ", too many to follow"
                } else {
                    ", all of them were tried"
                }
            ));
            if found.len() > MAX_MEANT {
                return out;
            }
        }
        ends[end].append(&mut found);
    }
    let [from, to] = ends;
    out.from = from.iter().map(|at| entity(program, *at)).collect();
    out.to = to.iter().map(|at| entity(program, *at)).collect();
    let kinds = match inquiry.follow.is_empty() {
        true => Via::ALL.to_vec(),
        false => inquiry.follow.clone(),
    };
    let bounds = Bounds {
        depth: inquiry.depth,
        nodes: NODES,
        work: WORK,
    };
    let mut likeliest = Vec::new();
    if !from.is_empty() && !to.is_empty() {
        between(program, &from, &to, &kinds, &bounds, &mut out);
    } else {
        likeliest = around(
            program,
            [&from, &to],
            &inquiry.question,
            likely,
            &kinds,
            &bounds,
            &mut out,
        );
    }
    excerpts(program, &likeliest, &mut out);
    out
}

/// Both ends are known: how does one lead to the other?
fn between(
    program: &mut Program,
    from: &[At],
    to: &[At],
    kinds: &[Via],
    bounds: &Bounds,
    out: &mut Investigation,
) {
    let found = Walker::new(program, bounds.work).connect(from, to, kinds, bounds);
    out.definitions_followed = found.visited;
    for way in found.ways.iter().take(MAX_MEANT) {
        let sure = match way.iter().map(|h| h.via).max() {
            Some(Via::Call) => "every step is a call",
            Some(Via::Extends) => "calls and base classes",
            Some(Via::Dispatch) => "no chain of direct calls; a call may land in a method that replaces the one it names",
            _ => "no chain of calls; a function is handed over as a value, and when it runs is not known",
        };
        out.paths.push(path(program, way, sure.to_owned()));
    }
    for lead in found.leads.iter().take(MAX_LEADS) {
        out.unresolved.push(Unresolved {
            from: entity(program, lead.from),
            path: lead.link.path.clone(),
            line: lead.link.line,
            text: line_of(program, &lead.link.path, lead.link.line),
            steps: lead.reached.as_ref().map(Vec::len),
        });
    }
    out.searched_every_known_step = !found.capped && found.unread == 0 && found.leads.is_empty();
    if found.unread > 0 {
        out.notes.push(format!(
            "{} files changed since they were indexed or could not be read",
            found.unread
        ));
    }
    if out.paths.is_empty() {
        let steps = bounds.depth;
        out.notes.push(match (found.capped, found.leads.len()) {
            (true, _) => format!("no path found before a limit was reached ({} definitions followed); there may be one", found.visited),
            (false, 0) => format!("no path of at most {steps} known steps and no unresolved call by that name; code this analysis does not follow may still connect them"),
            (false, n) => format!("no path of at most {steps} known steps; {n} calls by that name could not be bound"),
        });
    }
}

/// At most one end is known. The functions that fit the question are followed, and the ways that connect them come first.
fn around(
    program: &mut Program,
    [from, to]: [&[At]; 2],
    question: &str,
    likely: &[Vec<Likely>],
    kinds: &[Via],
    bounds: &Bounds,
    out: &mut Investigation,
) -> Vec<Entity> {
    let mut said: Vec<At> = Vec::new();
    let mut looked_up = 0;
    for name in names(question) {
        let found = find(program, name);
        if looked_up < MAX_NAMES && !found.is_empty() {
            looked_up += 1;
            if found.len() <= MAX_SAME {
                said.extend(found);
            }
        }
    }
    let mut walker = Walker::new(program, bounds.work);
    let said = walker.nodes(&said);
    // How well each function fits the whole question and each half of it.
    let mut fits: BTreeMap<At, [f32; 3]> = BTreeMap::new();
    for (part, some) in likely.iter().enumerate() {
        for (rank, one) in some.iter().enumerate() {
            let Some(at) = walker.at_line(&one.path, one.first as u32) else {
                continue;
            };
            let fit = &mut fits.entry(at).or_default()[part];
            *fit = fit.max(weight(rank));
        }
    }
    for at in &said {
        fits.insert(*at, [NAMED; 3]);
    }
    let alone = |fit: &[f32; 3]| fit[0].max(fit[1]).max(fit[2]) + 0.2 * (fit[0] + fit[1] + fit[2]);
    let mut seeds: Vec<(At, [f32; 3])> = fits.into_iter().collect();
    seeds.sort_by(|a, b| alone(&b.1).total_cmp(&alone(&a.1)).then(a.0.cmp(&b.0)));
    let given =
        |all: &[At]| -> Vec<(At, [f32; 3])> { all.iter().map(|at| (*at, [1.0; 3])).collect() };
    let begins = match from.is_empty() {
        true => seeds.clone(),
        false => given(&walker.nodes(from)),
    };
    let ends = match to.is_empty() {
        true => seeds.clone(),
        false => given(&walker.nodes(to)),
    };
    let mut ways: Vec<(f32, Vec<Hop>)> = Vec::new();
    for (begin, first) in &begins {
        let near = Bounds {
            nodes: walker.visited + NEAR,
            ..*bounds
        };
        let reached = walker.spread(&[*begin], &[], kinds, &near);
        for (end, last) in &ends {
            if end == begin || !reached.holds(*end) {
                continue;
            }
            let way = reached.way(*end);
            // The two ends should fit different halves; every step in between makes the connection weaker.
            let apart = (first[1] + last[2]).max(first[2] + last[1]);
            let fit = apart.max(WHOLE * (first[0] + last[0]));
            ways.push((fit - FAR * way.len() as f32, way));
        }
    }
    let mut uses: Vec<Hop> = Vec::new();
    for at in &said {
        let (mut hops, _) = walker.backward(*at, kinds);
        let mut seen = BTreeSet::from([*at]);
        hops.retain(|h| seen.insert(h.from));
        hops.truncate(MAX_USERS);
        uses.append(&mut hops);
    }
    out.definitions_followed = walker.visited;
    drop(walker);
    ways.sort_by(|a, b| b.0.total_cmp(&a.0));
    let most = (out.budget / PER_PATH).clamp(PATHS.0, PATHS.1);
    let mut covered: BTreeSet<At> = BTreeSet::new();
    for (_, way) in ways {
        if out.paths.len() >= most {
            break;
        }
        let on: Vec<At> = way.iter().flat_map(|h| [h.from, h.to]).collect();
        if on.iter().all(|at| covered.contains(at)) {
            continue;
        }
        covered.extend(on);
        out.paths.push(path(program, &way, FITS.to_owned()));
    }
    for hop in uses {
        covered.insert(hop.from);
        out.paths.push(path(program, &[hop], USES.to_owned()));
    }
    let left = seeds.iter().filter(|(at, _)| !covered.contains(at));
    out.candidates = left.map(|(at, _)| entity(program, *at)).collect();
    out.notes.push("start and end were chosen by the words of the question; name them with from and to to be sure".to_owned());
    seeds.iter().map(|(at, _)| entity(program, *at)).collect()
}

fn weight(rank: usize) -> f32 {
    1.0 / (rank as f32 + 2.0).log2()
}

/// The declaration and the lines that lead on, for everything on a path and every candidate; the most useful first.
fn excerpts(program: &mut Program, likeliest: &[Entity], out: &mut Investigation) {
    let mut order: Vec<Entity> = Vec::new();
    let mut lines: BTreeMap<Entity, BTreeSet<u32>> = BTreeMap::new();
    let mut show = |one: &Entity, line: u32| {
        if !lines.contains_key(one) {
            order.push(one.clone());
        }
        let shown = lines.entry(one.clone()).or_default();
        shown.extend([one.line, line]);
    };
    let early = likeliest.len().min(FIRST_CANDIDATES);
    let (uses, ways): (Vec<&Path>, Vec<&Path>) = out.paths.iter().partition(|p| p.why == USES);
    let (first, rest) = ways.split_at(ways.len().min(1));
    let (likely, others) = likeliest.split_at(early);
    let none: &[Entity] = &[];
    for (paths, candidates) in [(first, likely), (&uses[..], none), (rest, others)] {
        for hop in paths.iter().flat_map(|p| &p.hops) {
            let inside = hop.path == hop.from.path;
            show(&hop.from, if inside { hop.line } else { hop.from.line });
            show(&hop.to, hop.to.line);
        }
        candidates.iter().for_each(|one| show(one, one.line));
    }
    for one in order {
        let wanted = &lines[&one];
        let texts = wanted
            .iter()
            .map(|line| (*line, line_of(program, &one.path, *line)));
        let lines = texts.collect();
        out.evidence.push(Excerpt { entity: one, lines });
    }
}

impl Investigation {
    fn files(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        out.extend(
            self.from
                .iter()
                .chain(&self.to)
                .chain(&self.candidates)
                .map(|e| e.path.clone()),
        );
        out.extend(self.evidence.iter().map(|e| e.entity.path.clone()));
        out.extend(self.unresolved.iter().map(|u| u.path.clone()));
        let hops = self.paths.iter().flat_map(|p| &p.hops);
        out.extend(hops.map(|h| h.path.clone()));
        out
    }

    /// Leaves out everything that stands on a file which is no longer what was read.
    fn forget(&mut self, changed: &BTreeSet<String>) {
        let old = |path: &String| changed.contains(path);
        self.paths.retain(|p| {
            !p.hops
                .iter()
                .any(|h| old(&h.path) || old(&h.from.path) || old(&h.to.path))
        });
        self.evidence.retain(|e| !old(&e.entity.path));
        self.unresolved.retain(|u| !old(&u.path));
        for all in [&mut self.from, &mut self.to, &mut self.candidates] {
            all.retain(|e| !old(&e.path));
        }
        self.searched_every_known_step = false;
        self.notes.push(format!(
            "{} files changed while this was worked out; what stood on them is left out",
            changed.len()
        ));
    }

    /// The answer as text, never more than the budget: what does not fit is cut at the end of a line and said so.
    #[must_use]
    pub fn render(&self) -> String {
        const CUT: &str = "CUT to fit the budget; INCOMPLETE\n";
        let whole = self.write();
        if estimated_tokens(&whole) <= self.budget {
            return whole;
        }
        let mut end = whole.len();
        loop {
            // A first line that is too long by itself, such as one of a long path, is cut between two steps.
            let before = &whole[..end];
            end = before
                .trim_end()
                .rfind('\n')
                .map_or_else(|| before.rfind(" -").unwrap_or(0), |at| at + 1);
            let kept = whole[..end].trim_end();
            let out = if kept.is_empty() {
                CUT.to_owned()
            } else {
                format!("{kept}\n{CUT}")
            };
            if end == 0 || estimated_tokens(&out) <= self.budget {
                return out;
            }
        }
    }

    /// Drops evidence from the end until the answer fits its budget.
    fn fit(&mut self) {
        let mut left_out = 0;
        while estimated_tokens(&self.write()) > self.budget {
            let Some(last) = self.evidence.pop() else {
                break;
            };
            // What says that something is missing counts too.
            if left_out > 0 {
                self.notes.pop();
            }
            left_out += 1;
            self.notes.push(format!(
                "{left_out} more places fit the question but not the budget"
            ));
            self.candidates.retain(|c| *c != last.entity);
            // A path is shown with the source of all its steps or not at all, except the best one.
            let on = |p: &Path| {
                p.hops
                    .iter()
                    .any(|h| h.from == last.entity || h.to == last.entity)
            };
            let mut index = 0;
            self.paths.retain(|p| {
                index += 1;
                index == 1 || !on(p)
            });
        }
        self.missing_path_means = self.paths.is_empty().then_some(NO_PATH);
    }

    fn write(&self) -> String {
        let mut out = String::new();
        let (uses, ways): (Vec<&Path>, Vec<&Path>) = self.paths.iter().partition(|p| p.why == USES);
        for (index, path) in ways.iter().enumerate() {
            let start = path.hops.first().map_or("", |h| &h.from.name);
            let _ = write!(out, "path {}: {start}", index + 1);
            for hop in &path.hops {
                let arrow = match (hop.kind, hop.tier) {
                    (Via::Call, _) => "->",
                    (Via::Extends, _) => "-extends->",
                    (Via::Dispatch, _) => "-possibly->",
                    (Via::Passes, _) => "-hands over->",
                };
                let _ = write!(out, " {arrow} {}", hop.to.name);
            }
            out.push('\n');
            if ways.len() == 1 || !path.why.starts_with(FITS) {
                let _ = writeln!(out, "  {}", path.why);
            }
        }
        let mut used: Vec<(&Entity, Vec<&str>)> = Vec::new();
        for hop in uses.iter().flat_map(|p| &p.hops) {
            match used.iter_mut().find(|(to, _)| *to == &hop.to) {
                Some((_, by)) => by.push(&hop.from.name),
                None => used.push((&hop.to, vec![&hop.from.name])),
            }
        }
        for (to, by) in used {
            let _ = writeln!(out, "{} is used by {}", to.name, by.join(", "));
        }
        // Each file once, in the order of its most useful place.
        let mut files: Vec<&str> = Vec::new();
        for one in &self.evidence {
            if !files.contains(&one.entity.path.as_str()) {
                files.push(&one.entity.path);
            }
        }
        for file in files {
            let _ = writeln!(out, "{file}");
            for one in self.evidence.iter().filter(|e| e.entity.path == file) {
                let e = &one.entity;
                let _ = writeln!(out, " {}-{} {}", e.line, e.end_line, e.name);
                for (line, text) in &one.lines {
                    let _ = writeln!(out, "  {line}: {text}");
                }
            }
        }
        for one in &self.unresolved {
            let _ = writeln!(
                out,
                "unresolved call {}:{} [{}] {}",
                one.path, one.line, one.from.name, one.text
            );
        }
        for note in &self.notes {
            let _ = writeln!(out, "note: {note}");
        }
        let _ = writeln!(
            out,
            "{}; relationships in the source, not a record of what ran; checked against its hash",
            if self.searched_every_known_step {
                "every known step was followed"
            } else {
                "INCOMPLETE"
            }
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_code_are_told_from_words() {
        let question = "Does `Store.load` call read_row, _hidden() or HttpClient when the Response of a request is 2.0?";
        let expected = [
            "Store.load",
            "read_row",
            "_hidden",
            "HttpClient",
            "Response",
        ];
        assert_eq!(names(question), expected);
        assert!(names("How does saving a file end up here?").is_empty());
    }

    #[test]
    fn a_question_is_cut_between_words() {
        assert_eq!(parts("one"), ["one"]);
        assert_eq!(parts(" ab cd ef "), ["ab cd ef", "ab cd", " ef"]);
        assert_eq!(parts("çok uzun değil").len(), 3);
    }
}
