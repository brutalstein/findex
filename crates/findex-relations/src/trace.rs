//! Callers, callees, implementations, impact and call paths of one definition, for TypeScript, JavaScript and Python.
//!
//! Every relationship is worked out from source that was just checked against its hash, so there is no graph that could
//! be out of date. With `compiled`, an imported SCIP or LSP snapshot is asked first, for files whose hash it still has.

use crate::resolve::utf8_column;
use crate::{
    database, open, project_file, storage_dir, verify_path, ImpactHit, ImpactReport, Result,
};
use findex_index::semantic::{ask, Compiled, Snapshot};
use findex_semantics::query::{Relation, Tier};
use findex_semantics::{supported, At, LinkKind, Place, Program, Status};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use std::path::Path;
use std::rc::Rc;

const MAX_DEFINITIONS: usize = 12;
pub const MAX_STEPS: usize = 8;
pub const MAX_ROWS: usize = 5000;
/// Definitions followed while looking for a path between two.
const MAX_FOLLOWED: usize = 400;
const MAX_LINE: usize = 160;
/// Places shown that share only the name.
const MAX_UNRESOLVED: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Relationship {
    Callers,
    Callees,
    References,
    Implementations,
    Impact,
    Path,
}

impl Relationship {
    pub const NAMES: [&'static str; 6] = [
        "callers",
        "callees",
        "references",
        "implementations",
        "impact",
        "path",
    ];

    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "callers" => Self::Callers,
            "callees" => Self::Callees,
            "references" => Self::References,
            "implementations" => Self::Implementations,
            "impact" => Self::Impact,
            "path" => Self::Path,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Question {
    /// `name`, `Owner.name`, `path:line` or `path:name`
    pub symbol: String,
    pub relationship: Relationship,
    /// Where a path starts: the caller. `symbol` is where it ends.
    pub from: Option<String>,
    pub depth: usize,
    pub limit: usize,
    /// Prefer imported compiler answers over inferred ones.
    pub compiled: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Definition {
    pub name: String,
    pub kind: &'static str,
    pub path: String,
    pub line: u32,
    pub end_line: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Row {
    /// call, reference, type, base, override or import
    pub kind: LinkKind,
    /// compiler, inferred, possible or unresolved; `None` for a callee outside the project
    pub tier: Option<Tier>,
    pub depth: usize,
    pub path: String,
    pub line: u32,
    /// The definition the place stands in; `None` at the top of a file.
    pub from: Option<Definition>,
    pub to: Vec<Definition>,
    /// What a possible call is bound to, when a method that replaces it was asked about.
    pub bound_to: Option<Definition>,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct Answer {
    pub relationship: Relationship,
    pub definitions: Vec<Definition>,
    pub rows: Vec<Row>,
    /// Calls that leave the project, by name (callees only).
    pub external: Vec<String>,
    /// Places with the same name whose target could not be found out.
    pub unresolved: usize,
    /// BLAKE3 of each file a row stands in.
    pub digests: BTreeMap<String, String>,
    pub truncated: bool,
    pub notes: Vec<String>,
}

fn definition(program: &Program, at: At) -> Definition {
    let place = program.place(at);
    Definition {
        name: program.qualified(at),
        kind: place.kind,
        path: place.path,
        line: place.line,
        end_line: place.end_line,
    }
}

/// Definitions a question can mean.
pub(crate) fn find(program: &mut Program, symbol: &str) -> Vec<At> {
    if let Some((path, rest)) = symbol.rsplit_once(':').filter(|(p, _)| supported(p)) {
        let path = path.trim_end_matches(':').replace('\\', "/");
        if let Ok(line) = rest.parse::<u32>() {
            return program.definition_at(&path, line).into_iter().collect();
        }
        return named(program, rest, Some(&path));
    }
    named(program, symbol, None)
}

fn named(program: &mut Program, symbol: &str, path: Option<&str>) -> Vec<At> {
    let symbol = symbol.trim_end_matches("()").replace("::", ".");
    match symbol.rsplit_once('.') {
        Some((owner, name)) => {
            let owner = owner.rsplit('.').next().unwrap_or(owner);
            program.definitions_of(name, Some(owner), path)
        }
        None => program.definitions_of(&symbol, None, path),
    }
}

fn row(program: &mut Program, relation: &Relation, depth: usize, wanted: &[At]) -> Row {
    let link = &relation.link;
    let mut known = |place: &Place| match program.at(place) {
        Some(at) => definition(program, at),
        None => Definition {
            name: place.name.clone(),
            kind: place.kind,
            path: place.path.clone(),
            line: place.line,
            end_line: place.end_line,
        },
    };
    let from = link.from.as_ref().map(&mut known);
    let bound_to = relation.through.as_ref().map(&mut known);
    let to = match relation.target.and_then(|i| wanted.get(i)) {
        Some(at) => vec![definition(program, *at)],
        None => link.to.iter().map(&mut known).collect(),
    };
    Row {
        kind: link.kind,
        tier: Some(relation.tier),
        depth,
        path: link.path.clone(),
        line: link.line,
        from,
        to,
        bound_to,
        text: line_of(program, &link.path, link.line),
    }
}

pub(crate) fn line_of(program: &mut Program, path: &str, line: u32) -> String {
    let text = program.line(path, line).unwrap_or_default();
    let text = findex_core::redact_secrets(text.trim()).into_owned();
    match text.char_indices().nth(MAX_LINE) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text,
    }
}

/// Reconciles the index, then answers.
pub fn trace(project: &Path, question: &Question) -> Result<Answer> {
    findex_index::synchronize(project)?;
    trace_in_db(
        project,
        &storage_dir(project)?.join("index.sqlite3"),
        question,
    )
}

/// Answers from an index that is already up to date.
pub fn trace_in_db(project: &Path, index: &Path, question: &Question) -> Result<Answer> {
    let compiled: Option<Snapshot> = question.compiled.then(|| {
        let (project, index) = (project.to_path_buf(), index.to_path_buf());
        Box::new(move || snapshot(&project, &index)) as Snapshot
    });
    let asked = question.clone();
    let mut answer = ask(project, index, compiled, move |program| {
        run(program, &asked)
    })?;
    let paths: BTreeSet<String> = answer
        .rows
        .iter()
        .map(|r| r.path.clone())
        .chain(answer.definitions.iter().map(|d| d.path.clone()))
        .collect();
    let (digests, changed) = live(project, index, paths)?;
    answer.digests = digests;
    if !changed.is_empty() {
        answer.rows.retain(|r| !changed.contains(&r.path));
        answer.definitions.retain(|d| !changed.contains(&d.path));
        note_unread(changed.len(), &mut answer);
    }
    Ok(answer)
}

/// The hashes of files that are still what was indexed, and the files that are not.
pub(crate) fn live(
    project: &Path,
    index: &Path,
    paths: BTreeSet<String>,
) -> Result<(BTreeMap<String, String>, BTreeSet<String>)> {
    let conn = Connection::open_with_flags(index, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = conn.prepare("SELECT hash FROM files WHERE path=?1")?;
    let (mut digests, mut changed) = (BTreeMap::new(), BTreeSet::new());
    for path in paths {
        let hash: Option<String> = stmt.query_row(params![path], |r| r.get(0)).optional()?;
        // Parsed files are kept between questions: look at the disk once more before citing a line.
        match hash.filter(|hash| verify_path(project, &path, hash)) {
            Some(hash) => {
                digests.insert(path, hash);
            }
            None => {
                changed.insert(path);
            }
        }
    }
    Ok((digests, changed))
}

fn run(program: &mut Program, question: &Question) -> Answer {
    let limit = question.limit.clamp(1, MAX_ROWS);
    let depth = question.depth.clamp(1, MAX_STEPS);
    let mut answer = Answer {
        relationship: question.relationship,
        definitions: Vec::new(),
        rows: Vec::new(),
        external: Vec::new(),
        unresolved: 0,
        digests: BTreeMap::new(),
        truncated: false,
        notes: Vec::new(),
    };
    let wanted = find(program, &question.symbol);
    answer.definitions = wanted
        .iter()
        .take(MAX_ROWS)
        .map(|at| definition(program, *at))
        .collect();
    if wanted.is_empty() {
        answer.notes.push(format!(
            "no TypeScript, JavaScript or Python function, method, class or type named `{}`; for variables and other languages: findex_context",
            question.symbol
        ));
        return answer;
    }
    if wanted.len() > MAX_DEFINITIONS {
        answer.notes.push(format!(
            "{} definitions of that name; ask for one of them as Owner.name or path:line",
            wanted.len()
        ));
        return answer;
    }
    match question.relationship {
        Relationship::Callers | Relationship::References | Relationship::Implementations => {
            if question.relationship == Relationship::Callers && depth > 1 {
                chains(program, &wanted, false, depth, limit, &mut answer);
            } else {
                uses(program, &wanted, limit, &mut answer);
            }
        }
        Relationship::Impact => chains(program, &wanted, true, depth, limit, &mut answer),
        Relationship::Callees => callees(program, &wanted, limit, &mut answer),
        Relationship::Path => path(program, &wanted, question, &mut answer),
    }
    answer
}

fn uses(program: &mut Program, wanted: &[At], limit: usize, answer: &mut Answer) {
    let found = program.uses(wanted);
    answer.truncated = found.capped;
    note_unread(found.unread, answer);
    if !found.names.is_empty() {
        let names = found.names.iter().take(8).cloned().collect::<Vec<_>>();
        answer
            .notes
            .push(format!("also looked for: {}", names.join(", ")));
    }
    for relation in &found.relations {
        let kind = relation.link.kind;
        let asked = match answer.relationship {
            Relationship::Callers => kind == LinkKind::Call,
            Relationship::Implementations => matches!(kind, LinkKind::Base | LinkKind::Override),
            _ => true,
        };
        if !asked || relation.tier == Tier::Elsewhere {
            continue;
        }
        if relation.tier == Tier::Unresolved {
            answer.unresolved += 1;
        }
        if answer.rows.len() >= MAX_ROWS {
            answer.truncated = true;
            continue;
        }
        let row = row(program, relation, 1, wanted);
        answer.rows.push(row);
    }
    // What is known comes first: a cut must not hide it behind guesses.
    answer
        .rows
        .sort_by(|a, b| (a.tier, &a.path, a.line).cmp(&(b.tier, &b.path, b.line)));
    if answer.unresolved > MAX_UNRESOLVED {
        let known = answer
            .rows
            .partition_point(|r| r.tier < Some(Tier::Unresolved));
        answer.rows.truncate(known + MAX_UNRESOLVED);
        answer.notes.push(format!(
            "{} more places write the name but could not be bound; findex_context lists them",
            answer.unresolved - MAX_UNRESOLVED
        ));
    }
    if answer.rows.len() > limit {
        answer
            .notes
            .push(format!("{} of {} places shown", limit, answer.rows.len()));
        answer.rows.truncate(limit);
        answer.truncated = true;
    }
}

fn note_unread(unread: usize, answer: &mut Answer) {
    if unread > 0 {
        answer.truncated = true;
        answer.notes.push(format!(
            "{unread} files changed since they were indexed or could not be read, and are left out"
        ));
    }
}

fn chains(
    program: &mut Program,
    wanted: &[At],
    all: bool,
    depth: usize,
    limit: usize,
    answer: &mut Answer,
) {
    let found = program.reach(wanted, None, all, depth, limit);
    answer.truncated = found.capped;
    note_unread(found.unread, answer);
    for step in &found.steps {
        let mut row = row(program, &step.relation, step.depth, wanted);
        if step.depth > 1 {
            // `target` counts definitions of the step, not of the question.
            let next = step.next.and_then(|i| answer.rows.get(i));
            row.to = next.and_then(|r| r.from.clone()).into_iter().collect();
        }
        row.tier = Some(step.tier);
        answer.rows.push(row);
    }
}

fn callees(program: &mut Program, wanted: &[At], limit: usize, answer: &mut Answer) {
    let mut external = BTreeSet::new();
    for at in wanted {
        for link in program.outgoing(*at) {
            if link.kind != LinkKind::Call {
                continue;
            }
            let tier = match link.status {
                Status::External => {
                    external.insert(link.name.clone());
                    continue;
                }
                Status::Inferred if link.compiled => Tier::Compiler,
                Status::Inferred => Tier::Inferred,
                Status::Value | Status::Unresolved => {
                    answer.unresolved += 1;
                    Tier::Unresolved
                }
            };
            if answer.rows.len() >= limit {
                answer.truncated = true;
                continue;
            }
            let relation = Relation {
                link,
                tier,
                target: None,
                through: None,
            };
            let row = row(program, &relation, 1, &[]);
            answer.rows.push(row);
        }
    }
    answer.external = external.into_iter().take(60).collect();
}

fn path(program: &mut Program, wanted: &[At], question: &Question, answer: &mut Answer) {
    let start = question.from.as_deref().unwrap_or_default();
    let sources = find(program, start);
    let [source] = sources[..] else {
        answer.notes.push(format!(
            "`{start}` names {} definitions; a path needs one: Owner.name or path:line",
            sources.len()
        ));
        return;
    };
    let depth = question.depth.clamp(1, MAX_STEPS);
    let found = program.reach(wanted, Some(source), false, depth, MAX_FOLLOWED);
    note_unread(found.unread, answer);
    if found.steps.is_empty() {
        answer.truncated |= found.capped;
        answer.notes.push(match found.capped {
            true => format!("no path found among the first {MAX_FOLLOWED} callers; there may be one"),
            false => format!("no chain of at most {depth} known calls; calls that could not be resolved may still connect them"),
        });
    }
    for (index, step) in found.steps.iter().enumerate() {
        let mut row = row(program, &step.relation, index + 1, wanted);
        if let Some(next) = found.steps.get(index + 1) {
            let place = next.relation.link.from.as_ref();
            let at = place.and_then(|p| program.at(p));
            row.to = at.map(|a| definition(program, a)).into_iter().collect();
        }
        row.tier = Some(step.relation.tier);
        answer.rows.push(row);
    }
}

impl Answer {
    /// One line per relationship, the surest first.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::new();
        let word = Relationship::NAMES[self.relationship as usize];
        for one in &self.definitions {
            let _ = writeln!(
                out,
                "{word} of {} {} {}:{}-{}",
                one.kind, one.name, one.path, one.line, one.end_line
            );
        }
        let several = self.definitions.len() > 1;
        let nested = self.rows.iter().any(|r| r.depth > 1);
        for row in &self.rows {
            let tier = match row.tier {
                Some(Tier::Compiler) => "compiler",
                Some(Tier::Inferred) => "inferred",
                Some(Tier::Possible) => "possible",
                _ => "unresolved",
            };
            let kind = format!("{:?}", row.kind).to_lowercase();
            let depth = if nested {
                format!("{} ", row.depth)
            } else {
                String::new()
            };
            let from = row.from.as_ref();
            let from = from.map_or("(top level)".to_owned(), |f| f.name.clone());
            let _ = write!(
                out,
                "{depth}{tier} {kind} {}:{} [{from}]",
                row.path, row.line
            );
            let outward = matches!(
                self.relationship,
                Relationship::Callees | Relationship::Path
            );
            if outward || several || row.depth > 1 {
                for to in &row.to {
                    if outward {
                        let _ = write!(out, " -> {} {}:{}", to.name, to.path, to.line);
                    } else {
                        let _ = write!(out, " -> {}", to.name);
                    }
                }
            }
            if let Some(bound) = &row.bound_to {
                let _ = write!(
                    out,
                    " (bound to {} {}:{})",
                    bound.name, bound.path, bound.line
                );
            }
            let _ = writeln!(out, " {}", row.text);
        }
        if !self.external.is_empty() {
            let _ = writeln!(out, "outside the project: {}", self.external.join(", "));
        }
        for note in &self.notes {
            let _ = writeln!(out, "note: {note}");
        }
        let count = |t: Tier| self.rows.iter().filter(|r| r.tier == Some(t)).count();
        let _ = writeln!(
            out,
            "{} compiler, {} inferred, {} possible (run-time dispatch), {} unresolved; source checked against its hash{}",
            count(Tier::Compiler),
            count(Tier::Inferred),
            count(Tier::Possible),
            self.unresolved,
            if self.truncated { "; TRUNCATED" } else { "" }
        );
        out
    }
}

/// Files that use what a file defines, found from source alone.
pub(crate) fn impact_from_source(
    project: &Path,
    relative: &Path,
    depth: usize,
    limit: usize,
) -> Result<ImpactReport> {
    let index = storage_dir(project)?.join("index.sqlite3");
    let (changed, _) = project_file(project, relative)?;
    ask(project, &index, None, move |program| {
        let mut report = ImpactReport {
            changed_file: changed.clone(),
            source: "static-analysis".to_owned(),
            hits: Vec::new(),
            stale_evidence_discarded: 0,
            truncated: false,
            interpretation:
                "uses-bound-by-static-analysis;deeper-hits-use-something-that-uses-the-file",
        };
        let all = program.definitions_in(&changed);
        let mut found = program.reach(&all, None, true, depth, 1000);
        let (variables, capped) = program.variable_uses(&changed);
        report.truncated = found.capped || capped;
        report.stale_evidence_discarded = found.unread;
        let mut users = Vec::new();
        for link in &variables {
            users.extend(link.from.as_ref().and_then(|p| program.at(p)));
        }
        if depth > 1 && !users.is_empty() {
            users.sort_unstable();
            users.dedup();
            let further = program.reach(&users, None, true, depth - 1, 1000);
            report.truncated |= further.capped;
            for mut step in further.steps {
                step.depth += 1;
                found.steps.push(step);
            }
        }
        let mut seen = BTreeSet::from([changed.clone()]);
        for link in variables {
            if seen.contains(&link.path) {
                continue;
            }
            if report.hits.len() >= limit {
                report.truncated = true;
                break;
            }
            if seen.insert(link.path.clone()) {
                report.hits.push(ImpactHit {
                    path: link.path,
                    depth: 1,
                    via_symbol: link.name,
                    referenced_at_line: link.line as usize,
                    definition_path: changed.clone(),
                    definition_line: 1,
                    provenance: "static-analysis".to_owned(),
                    interpretation: "inferred-reference-to-a-variable",
                });
            }
        }
        found
            .steps
            .sort_by_key(|s| (s.tier == Tier::Possible, s.depth));
        for step in &found.steps {
            let link = &step.relation.link;
            if !seen.insert(link.path.clone()) {
                continue;
            }
            if report.hits.len() >= limit {
                report.truncated = true;
                break;
            }
            let Some(to) = link.to.first() else { continue };
            let name = program
                .at(to)
                .map_or(to.name.clone(), |at| program.qualified(at));
            report.hits.push(ImpactHit {
                path: link.path.clone(),
                depth: step.depth,
                via_symbol: name,
                referenced_at_line: link.line as usize,
                definition_path: to.path.clone(),
                definition_line: to.line as usize,
                provenance: "static-analysis".to_owned(),
                interpretation: if step.tier == Tier::Possible {
                    "possible-run-time-dispatch"
                } else if step.depth > 1 {
                    "potential-transitive-impact"
                } else {
                    "inferred-reference"
                },
            });
        }
        report
    })
}

/// What an imported snapshot knows, for files that still have the hash it was imported for.
fn snapshot(project: &Path, index: &Path) -> Result<Rc<Compiled>> {
    if !database(project)?.is_file() {
        return Err("no semantic snapshot: import SCIP or captured LSP references first".into());
    }
    let known = open(project)?;
    let admitted = Connection::open_with_flags(index, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut fresh: BTreeSet<String> = BTreeSet::new();
    {
        let mut stmt = known.prepare("SELECT path,digest FROM evidence_files")?;
        let mut same = admitted.prepare("SELECT 1 FROM files WHERE path=?1 AND hash=?2")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (path, digest) = row?;
            if same.exists(params![path, digest])? {
                fresh.insert(path);
            }
        }
    }
    let root = project.canonicalize()?;
    type Sites = HashMap<(u32, u32), Vec<String>>;
    let sites: RefCell<HashMap<String, Rc<Sites>>> = RefCell::default();
    let load = move |known: &Connection, path: &str| -> Result<Sites> {
        let text = std::fs::read_to_string(root.join(path))?;
        let lines: Vec<&str> = text.lines().collect();
        let mut stmt = known.prepare_cached(
            "SELECT symbol,line,column,position_encoding FROM semantic_sites WHERE path=?1",
        )?;
        let rows = stmt.query_map(params![path], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u32>(1)?,
                r.get::<_, usize>(2)?,
                r.get::<_, i32>(3)?,
            ))
        })?;
        let mut out = Sites::new();
        for row in rows {
            let (symbol, line, column, encoding) = row?;
            let written = lines.get((line as usize).wrapping_sub(1));
            let column = written.and_then(|text| utf8_column(text, column, encoding));
            if let Some(column) = column {
                out.entry((line, column as u32)).or_default().push(symbol);
            }
        }
        Ok(out)
    };
    Ok(Rc::new(move |path: &str, line: u32, column: u32| {
        if !fresh.contains(path) {
            return None;
        }
        let cached = sites.borrow().get(path).cloned();
        let here = cached.unwrap_or_else(|| {
            let read = Rc::new(load(&known, path).unwrap_or_default());
            sites.borrow_mut().insert(path.to_owned(), read.clone());
            read
        });
        let symbols = here.get(&(line, column))?;
        let mut stmt = known
            .prepare_cached(
                "SELECT path,line FROM semantic_sites WHERE symbol=?1 AND kind='definition'
                 ORDER BY path,line",
            )
            .ok()?;
        let mut found = Vec::new();
        for symbol in symbols {
            let rows = stmt.query_map(params![symbol], |r| Ok((r.get(0)?, r.get(1)?)));
            found.extend(rows.ok()?.flatten());
        }
        found.retain(|(path, _): &(String, u32)| fresh.contains(path));
        found.dedup();
        (!found.is_empty()).then_some(found)
    }))
}
