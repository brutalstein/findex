//! File ranking for a task in plain words: a linear model over lexical, syntax-name
//! and path signals, plus chunk embeddings when the optional local model is present.
//!
//! The weights are fitted offline (`validation/harness/fit_ranker.py`) on the dev
//! repositories of `validation/golden/semble_split.json`, from the signals this file
//! computes (`examples/rank_signals.rs`). They are data: refit them after changing a signal.

use crate::report::{self, Pointed, Report};
use crate::summary::{self, Summary};
use crate::{camel_parts, context, dense, request, symbols, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};

/// Files scored per task, best lexical matches first.
const WINDOW: usize = 256;
/// Further files whose path or compound identifiers match, however long their text.
const NAME_WINDOW: usize = 96;
const MAX_TERMS: usize = 24;
/// A report has more to say; its rarest and most repeated words are kept.
const REPORT_TERMS: usize = 48;
/// Words of a report whose rarity is looked up.
const REPORT_LOOKUPS: usize = 160;
/// Names of a report whose definitions are looked up, and how many definers still say something.
const REPORT_NAMES: usize = 48;
const MAX_DEFINERS: usize = 32;
/// Definitions much longer than this must cover more of a report to be shown.
const REGION_LINES: f32 = 30.0;
/// What the embedding model reads of a report.
const REPORT_BYTES: usize = 1200;
/// Target size of one scored passage, in bytes.
const CHUNK_BYTES: usize = 800;

/// Signals of one candidate file, in the order of the weight tables.
pub const SIGNALS: [&str; 22] = [
    "text",
    "definitions",
    "coverage",
    "stem_recall",
    "stem_precision",
    "directory",
    "passage",
    "more_passages",
    "defines_name",
    "named_after",
    "not_source",
    "reexport",
    "definition_count",
    "similar_passage",
    "more_similar_passages",
    "similar_outline",
    "stem_in_task",
    "place_coverage",
    "learned_use",
    "learned_place",
    // Reports only.
    "pointed_at",
    "title",
];
const LEARNED_USE: usize = 18;
const LEARNED_PLACE: usize = 19;
pub type Signals = [f32; SIGNALS.len()];

struct Weights {
    phrase: Signals,
    word: Signals,
    report: Signals,
}

include!("ranker_weights.rs");

pub struct Ranked {
    pub path: String,
    pub hash: String,
    pub signals: Signals,
    pub score: f32,
    /// A report names this file or its trace runs through it.
    pub named: bool,
    /// Lines a report names in this file.
    pub lines: Vec<usize>,
}

impl Ranked {
    /// The signals an agent can check for itself.
    pub fn reason(&self) -> String {
        let [_, _, coverage, stem, _, directory, _, _, defines, named, not_source, ..] =
            self.signals;
        let mut reasons = vec![format!("covers {:.0}% of the query", coverage * 100.0)];
        for (holds, reason) in [
            (defines > 0.0, "defines a name in the query"),
            (named > 0.0 || stem > 0.0, "file name matches"),
            (directory > 0.0, "directory matches"),
            (not_source > 0.0, "test, vendored or auxiliary path"),
        ] {
            if holds {
                reasons.push(reason.to_owned());
            }
        }
        reasons.join("; ")
    }
}

pub struct Ranking {
    query: Query,
    pub files: Vec<Ranked>,
    /// More files matched than were scored.
    pub truncated: bool,
    /// The embedding model took part.
    pub dense: bool,
}

impl Ranking {
    /// Where to look first in a ranked file: the centre of the lines that cover the task best.
    pub fn line(&self, text: &str) -> usize {
        best_line(&line_masks(text, &self.query), &self.query)
    }

    /// The lines of a ranked file a report is about: the definition that covers most of it,
    /// or the best window inside one longer than `limit` lines. `named` lines come from the
    /// report itself, and `definitions` are the 1-based spans in this file.
    pub fn region(
        &self,
        text: &str,
        definitions: &[(usize, usize)],
        named: &[usize],
        limit: usize,
    ) -> (usize, usize) {
        let masks = line_masks(text, &self.query);
        let total = masks.len().max(1);
        let cover = |first: usize, last: usize| {
            let lines = masks.get(first - 1..last.min(total)).unwrap_or_default();
            self.query
                .weight(lines.iter().fold(0, |all, mask| all | mask))
        };
        let around = |line: usize, first: usize, last: usize| {
            let start = line.saturating_sub(limit / 2).max(first);
            let end = (start + limit - 1).min(last);
            ((end + 1).saturating_sub(limit).max(first), end)
        };
        let mut best = (0.0, around(best_line(&masks, &self.query), 1, total));
        for &(first, last) in definitions {
            let last = last.min(total);
            if first == 0 || first > last {
                continue;
            }
            let length = last + 1 - first;
            let span = if length <= limit {
                (first, last)
            } else {
                let inside = &masks[first - 1..last];
                around(first - 1 + best_line(inside, &self.query), first, last)
            };
            let holds = named.iter().any(|line| (first..=last).contains(line));
            let size = (span.1 + 1 - span.0) as f32;
            let score = cover(span.0, span.1) / (1.0 + size / REGION_LINES).sqrt()
                * if holds { 2.0 } else { 1.0 };
            if score > best.0 {
                best = (score, span);
            }
        }
        best.1
    }
}

const FILLER: &[&str] = &[
    "a",
    "an",
    "and",
    "are",
    "as",
    "at",
    "be",
    "between",
    "by",
    "can",
    "codebase",
    "do",
    "does",
    "each",
    "explain",
    "find",
    "for",
    "from",
    "has",
    "have",
    "how",
    "i",
    "if",
    "in",
    "into",
    "is",
    "it",
    "its",
    "locate",
    "me",
    "not",
    "of",
    "on",
    "or",
    "please",
    "repo",
    "repository",
    "show",
    "that",
    "the",
    "their",
    "then",
    "they",
    "this",
    "to",
    "use",
    "used",
    "uses",
    "using",
    "via",
    "was",
    "we",
    "were",
    "what",
    "when",
    "where",
    "which",
    "who",
    "why",
    "with",
    "you",
];

const SUFFIXES: &[(&str, &str)] = &[
    ("ization", "iz"),
    ("isation", "iz"),
    ("ational", "at"),
    ("ations", "at"),
    ("ation", "at"),
    ("izers", "iz"),
    ("izer", "iz"),
    ("izing", "iz"),
    ("ized", "iz"),
    ("izes", "iz"),
    ("ize", "iz"),
    ("ators", "at"),
    ("ator", "at"),
    ("ating", "at"),
    ("ated", "at"),
    ("ates", "at"),
    ("ate", "at"),
    ("ings", ""),
    ("ing", ""),
    ("iness", "y"),
    ("ness", ""),
    ("ments", ""),
    ("ment", ""),
    ("ities", "y"),
    ("ity", ""),
    ("ies", "y"),
    ("ied", "y"),
    ("ions", ""),
    ("ion", ""),
    ("ers", ""),
    ("er", ""),
    ("ors", ""),
    ("or", ""),
    ("ed", ""),
    ("ives", ""),
    ("ive", ""),
    ("able", ""),
    ("ible", ""),
    ("ables", ""),
    ("ally", ""),
    ("ly", ""),
    ("es", ""),
    ("s", ""),
    ("e", ""),
];

/// Light English stemmer: `serialization`, `serializer` and `serializes` agree.
/// Only ASCII words change; other text is compared whole.
pub(crate) fn stem(word: &str) -> String {
    let mut stem = word.to_owned();
    if word.len() <= 3 || !word.is_ascii() {
        return stem;
    }
    if let Some((suffix, end)) = SUFFIXES
        .iter()
        .find(|(suffix, end)| word.ends_with(suffix) && word.len() - suffix.len() + end.len() >= 3)
    {
        stem.truncate(word.len() - suffix.len());
        stem.push_str(end);
    }
    let bytes = stem.as_bytes();
    if let [.., a, b] = bytes {
        if bytes.len() > 3 && a == b && !b"aeiouls".contains(b) {
            stem.pop();
        }
    }
    if stem.len() > 3 && stem.ends_with('y') {
        stem.pop();
        stem.push('i');
    }
    stem
}

pub(crate) fn stems(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .flat_map(camel_parts)
        .map(|part| stem(&part))
}

/// `HTTPServer`, `http_server` and `http-server` share one key.
pub(crate) fn squashed(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

struct Term {
    stem: String,
    /// Finds the word and its forms in the full-text index.
    lookup: String,
    weight: f32,
    in_title: bool,
}

impl Term {
    /// Looks up the longest literal prefix shared by the word and its stem.
    fn new(part: &str) -> Self {
        let stem = stem(part);
        let shared = part.chars().zip(stem.chars()).take_while(|(a, b)| a == b);
        let prefix: String = shared.map(|(a, _)| a).collect();
        let star = if prefix.chars().count() >= 3 { "*" } else { "" };
        Self {
            stem,
            lookup: format!("\"{}\"{star}", prefix.replace('"', "")),
            weight: 0.0,
            in_title: false,
        }
    }
}

struct Query {
    task: String,
    terms: Vec<Term>,
    /// Names written as code: `Router`, `parse_config`, `std::fs`; a lone word counts.
    names: Vec<String>,
    /// First two bytes of every stem, to skip most tokens without stemming them.
    heads: HashSet<[u8; 2]>,
    one_word: bool,
    about_tests: bool,
    report: Option<Report>,
}

impl Query {
    fn parse(task: &str) -> Self {
        let tokens: Vec<&str> = task
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|token| !token.is_empty())
            .collect();
        let mut terms: Vec<Term> = Vec::new();
        let mut collect = |skip_filler: bool| {
            for token in &tokens {
                if skip_filler && FILLER.contains(&token.to_lowercase().as_str()) {
                    continue;
                }
                for part in token
                    .split('_')
                    .filter(|p| !p.is_empty())
                    .flat_map(camel_parts)
                {
                    let term = Term::new(&part);
                    if terms.len() < MAX_TERMS && !terms.iter().any(|t| t.stem == term.stem) {
                        terms.push(term);
                    }
                }
            }
            terms.len()
        };
        if collect(true) == 0 {
            collect(false);
        }
        let one_word = !task.trim().contains(char::is_whitespace);
        let mut names = Vec::new();
        for token in task.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | ':'))) {
            let token = token.trim_matches(['.', ':']);
            let coded = token.contains(['_', '.', ':']) || token.contains(char::is_uppercase);
            if token.len() > 1 && (coded || one_word) {
                let name = last_segment(token).to_owned();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        Self {
            task: task.to_owned(),
            heads: terms.iter().filter_map(|t| head(&t.stem)).collect(),
            about_tests: tokens
                .iter()
                .any(|t| matches!(t.to_lowercase().as_str(), "test" | "tests")),
            terms,
            names,
            one_word,
            report: None,
        }
    }

    /// The words that tell a report's subject apart: rare in the project, repeated in the text.
    fn of_report(conn: &Connection, report: Report, files: f32) -> Result<Self> {
        let mut terms: Vec<(Term, f32)> = Vec::new();
        let mut places: HashMap<String, usize> = HashMap::new();
        let titled: HashSet<String> = stems(&report.title).collect();
        let mut add = |term: Term, weight: f32| {
            if let Some(index) = places.get(&term.stem) {
                terms[*index].1 += weight;
            } else {
                places.insert(term.stem.clone(), terms.len());
                terms.push((term, weight));
            }
        };
        for (word, weight) in &report.words {
            if FILLER.contains(&word.to_lowercase().as_str()) {
                continue;
            }
            let split = word.split('_').filter(|part| !part.is_empty());
            let parts: Vec<String> = split.flat_map(camel_parts).collect();
            for part in parts.iter().filter(|part| part.len() > 1) {
                add(Term::new(part), *weight);
            }
            if parts.len() > 1 {
                // The whole name: a phrase of its parts, or one word when written in camelCase.
                let phrase = word.trim_matches('_').replace('_', " ").to_lowercase();
                let term = Term {
                    stem: stem(&squashed(word)),
                    lookup: format!("\"{phrase}\""),
                    weight: 0.0,
                    in_title: false,
                };
                add(term, *weight);
            }
        }
        terms.sort_by(|a, b| b.1.total_cmp(&a.1));
        terms.truncate(REPORT_LOOKUPS);
        for (term, weight) in &mut terms {
            term.in_title = titled.contains(&term.stem);
            term.weight = rarity(conn, &term.lookup, files)? * (1.0 + weight.ln_1p());
        }
        // The reporter's own words that no file holds are the rarest and say nothing.
        let absent = (2.0 * files + 2.0).ln();
        terms.retain(|(term, weight)| term.weight < 0.999 * absent * (1.0 + weight.ln_1p()));
        terms.sort_by(|a, b| {
            b.0.weight
                .total_cmp(&a.0.weight)
                .then(a.0.stem.cmp(&b.0.stem))
        });
        terms.truncate(REPORT_TERMS);
        let terms: Vec<Term> = terms.into_iter().map(|(term, _)| term).collect();
        Ok(Self {
            task: report.title.clone(),
            heads: terms.iter().filter_map(|t| head(&t.stem)).collect(),
            about_tests: false,
            names: report.names.iter().map(|(name, _)| name.clone()).collect(),
            one_word: false,
            terms,
            report: Some(report),
        })
    }

    /// The text whose meaning is compared: a report's opening says what it is about.
    fn meaning<'a>(&'a self, task: &'a str) -> &'a str {
        let Some(report) = &self.report else {
            return task;
        };
        let starts = report.prose.char_indices().map(|(at, _)| at);
        let all = report.prose.len();
        let end = starts.chain([all]).take_while(|at| *at <= REPORT_BYTES);
        let end = end.last().unwrap_or(0);
        &report.prose[..end]
    }

    /// Index of the term a lower-case word part matches.
    fn term(&self, part: &str) -> Option<usize> {
        if !self.heads.contains(&head(part)?) {
            return None;
        }
        let stem = stem(part);
        self.terms.iter().position(|t| t.stem == stem)
    }

    /// False only when no word of `token` can start like a term.
    fn may_answer(&self, token: &str) -> bool {
        let bytes = token.as_bytes();
        let starts = |i: usize| i == 0 || bytes[i - 1] == b'_' || bytes[i].is_ascii_uppercase();
        !token.is_ascii()
            || (0..bytes.len()).filter(|i| starts(*i)).any(|i| {
                let first = bytes[i].to_ascii_lowercase();
                let next = bytes.get(i + 1).map(u8::to_ascii_lowercase);
                self.heads
                    .iter()
                    .any(|[a, b]| *a == first && (*b == 0 || next == Some(*b)))
            })
    }

    /// The terms an identifier answers, as a whole or in part.
    fn answers(&self, token: &str) -> u64 {
        let (mut mask, mut parts) = (0, 0);
        for part in token
            .split('_')
            .filter(|p| !p.is_empty())
            .flat_map(camel_parts)
        {
            parts += 1;
            mask |= self.term(&part).map_or(0, |i| 1 << i);
        }
        if parts > 1 {
            mask |= self.term(&squashed(token)).map_or(0, |i| 1 << i);
        }
        mask
    }

    fn mask(&self, text: &str) -> u64 {
        stems(text).fold(0, |mask, stem| {
            mask | self
                .terms
                .iter()
                .position(|t| t.stem == stem)
                .map_or(0, |i| 1 << i)
        })
    }

    fn weight(&self, mask: u64) -> f32 {
        let set = self
            .terms
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0);
        set.map(|(_, t)| t.weight).sum()
    }
}

fn head(word: &str) -> Option<[u8; 2]> {
    match word.as_bytes() {
        [a, b, ..] => Some([*a, *b]),
        [a] => Some([*a, 0]),
        [] => None,
    }
}

pub(crate) fn last_segment(name: &str) -> &str {
    name.rsplit(['.', ':']).next().unwrap_or(name)
}

/// One passage of consecutive lines, cut at blank lines where possible.
/// Ranges are byte offsets, with the 1-based first line.
pub(crate) fn passages(text: &str) -> Vec<(std::ops::Range<usize>, usize)> {
    let (mut found, mut start, mut first, mut end) = (Vec::new(), 0, 1, 0);
    for (index, line) in text.split_inclusive('\n').enumerate() {
        let size = end - start;
        let blank = line.trim().is_empty();
        if size > 0 && (size + line.len() > CHUNK_BYTES || (blank && size > CHUNK_BYTES / 2)) {
            found.push((start..end, first));
            (start, first) = (end, index + 1);
        }
        end += line.len();
    }
    if end > start {
        found.push((start..end, first));
    }
    found.retain(|(range, _)| !text[range.clone()].trim().is_empty());
    found
}

/// The terms each line answers.
fn line_masks(text: &str, query: &Query) -> Vec<u64> {
    let mut known = HashMap::new();
    text.lines()
        .map(|line| {
            line.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .filter(|token| query.may_answer(token))
                .fold(0, |mask, token| {
                    mask | *known.entry(token).or_insert_with(|| query.answers(token))
                })
        })
        .collect()
}

/// Centre of the five lines that cover the most query weight.
fn best_line(masks: &[u64], query: &Query) -> usize {
    let (mut line, mut best) = (1, 0.0);
    for (index, _) in masks.iter().enumerate().filter(|(_, mask)| **mask != 0) {
        let near = &masks[index.saturating_sub(2)..(index + 3).min(masks.len())];
        let weight = query.weight(near.iter().fold(0, |all, mask| all | mask));
        if weight > best {
            (best, line) = (weight, index + 1);
        }
    }
    line
}

fn saturate(count: f32, length: f32, mean: f32) -> f32 {
    count * 2.2 / (count + 1.2 * (0.4 + 0.6 * length / mean.max(1.0)))
}

const MODIFIERS: &[&str] = &[
    "abstract",
    "case",
    "comptime",
    "data",
    "export",
    "extern",
    "final",
    "fileprivate",
    "implicit",
    "inline",
    "internal",
    "lazy",
    "local",
    "mutating",
    "open",
    "override",
    "private",
    "protected",
    "pub",
    "public",
    "sealed",
    "static",
    "suspend",
    "virtual",
];
const KEYWORDS: &[&str] = &[
    "actor",
    "class",
    "const",
    "def",
    "defguard",
    "defimpl",
    "defmacro",
    "defmodule",
    "defp",
    "defprotocol",
    "enum",
    "extension",
    "fn",
    "fun",
    "func",
    "function",
    "given",
    "instance",
    "interface",
    "let",
    "module",
    "namespace",
    "newtype",
    "object",
    "package",
    "protocol",
    "record",
    "struct",
    "trait",
    "type",
    "typealias",
    "typedef",
    "val",
    "var",
];

/// Definition names by keyword, for languages without a bundled grammar.
/// Only ranking uses them; they are never returned as syntax evidence.
fn keyword_definitions(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in text.lines() {
        let line = line.trim_start();
        let mut rest = line;
        let mut keyword = false;
        loop {
            let word = rest
                .split(|c: char| !c.is_alphanumeric())
                .next()
                .unwrap_or_default();
            let after = rest[word.len()..].trim_start();
            if KEYWORDS.contains(&word) && rest.len() > word.len() {
                (keyword, rest) = (true, after);
            } else if MODIFIERS.contains(&word) {
                rest = after;
            } else {
                break;
            }
        }
        let rest = rest.strip_prefix("self.").unwrap_or(rest);
        let name: &str = rest
            .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')))
            .next()
            .unwrap_or_default();
        let after = rest[name.len()..].trim_start();
        // Shell `name() {`, Haskell `name :: Type`, Lua `M.name = function`.
        let shaped = after.starts_with("()")
            || (after.starts_with("::") && !line.starts_with(char::is_uppercase))
            || after
                .strip_prefix('=')
                .is_some_and(|v| v.trim_start().starts_with("function"));
        let name = name.trim_matches([':', '.', '-']);
        if (keyword || shaped) && name.starts_with(|c: char| c.is_alphabetic() || c == '_') {
            found.push(name.to_owned());
        }
    }
    found
}

/// Names a file defines, in source order and without repeats.
pub(crate) fn outline(conn: &Connection, path: &str, text: &str) -> Result<Vec<String>> {
    let mut names = if findex_syntax::supports_path(std::path::Path::new(path)) {
        symbols::defined_names(conn, path)?
    } else if context::is_code_path(path) {
        keyword_definitions(text)
    } else {
        Vec::new()
    };
    let mut seen = HashSet::new();
    names.retain(|name| seen.insert(name.clone()));
    Ok(names)
}

fn matching(conn: &Connection, expression: &str, limit: usize) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare_cached(
        "SELECT rowid FROM docs WHERE docs MATCH ?1 ORDER BY rank, rowid LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![expression, limit as i64], |row| row.get(0))?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

/// Like `matching`, but prose takes at most an eighth of the places: a report's words are
/// all over changelogs and translations.
fn matching_code(conn: &Connection, expression: &str, limit: usize) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare_cached(
        "SELECT f.id, f.path FROM (SELECT rowid AS id, rank FROM docs WHERE docs MATCH ?1
         ORDER BY rank, rowid LIMIT ?2) AS m JOIN files AS f ON f.id = m.id ORDER BY m.rank, f.id",
    )?;
    let rows = stmt.query_map(params![expression, 8 * limit as i64], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    let (mut ids, mut prose) = (Vec::new(), 0);
    for row in rows {
        let (id, path): (i64, String) = row?;
        if !context::is_code_path(&path) {
            prose += 1;
            if prose > limit / 8 {
                continue;
            }
        }
        ids.push(id);
        if ids.len() == limit {
            break;
        }
    }
    Ok(ids)
}

struct Candidate {
    path: String,
    hash: String,
    summary: Summary,
    similar: [f32; 3],
    pointed: Pointed,
}

/// What a report says about files beyond its words.
#[derive(Default)]
struct Reported {
    pointed: HashMap<i64, Pointed>,
    /// Files that define a name the report writes as code.
    definers: Vec<i64>,
}

impl Reported {
    fn find(conn: &Connection, report: &Report) -> Result<Self> {
        let mut found = Self::default();
        if !report.places.is_empty() {
            let mut stmt = conn.prepare_cached("SELECT id, path FROM files")?;
            let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let files: Vec<(i64, String)> = rows.collect::<std::result::Result<_, _>>()?;
            found.pointed = report::pointed_at(&report.places, &files);
        }
        let mut names: Vec<_> = report.names.iter().collect();
        names.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (name, _) in names.into_iter().take(REPORT_NAMES) {
            let definers = symbols::files_defining(conn, name, MAX_DEFINERS)?;
            // A name defined everywhere points nowhere.
            if definers.len() < MAX_DEFINERS {
                found.definers.extend(definers);
            }
        }
        Ok(found)
    }
}

/// Rank indexed files for `task`. Callers must verify the live hash before citing one.
pub fn rank_files(conn: &Connection, task: &str, tests_first: bool) -> Result<Ranking> {
    if report::read(task).is_some() {
        // A report tells a story line by line; nothing in it is an instruction.
        return rank_subject(conn, task, tests_first);
    }
    let subject = request::subject(task);
    let ranking = rank_subject(conn, &subject, tests_first)?;
    // What was left out as an instruction may be all this project knows about.
    if ranking.files.is_empty() && subject != task {
        return rank_subject(conn, task, tests_first);
    }
    Ok(ranking)
}

/// How much finding this word says: more when fewer files hold it.
fn rarity(conn: &Connection, lookup: &str, files: f32) -> Result<f32> {
    let mut count = conn.prepare_cached("SELECT count(*) FROM docs WHERE docs MATCH ?1")?;
    let found: f32 = count.query_row([lookup], |row| row.get(0))?;
    Ok((1.0 + (files - found + 0.5).max(0.5) / (found + 0.5)).ln())
}

fn rank_subject(conn: &Connection, task: &str, tests_first: bool) -> Result<Ranking> {
    let files: f32 = conn.query_row("SELECT count(*) FROM files", [], |row| row.get(0))?;
    let mut query = match report::read(task) {
        Some(report) => Query::of_report(conn, report, files)?,
        None => Query::parse(task),
    };
    if query.terms.is_empty() {
        return Ok(Ranking {
            query,
            files: Vec::new(),
            truncated: false,
            dense: false,
        });
    }
    if query.report.is_none() {
        for term in &mut query.terms {
            term.weight = rarity(conn, &term.lookup, files)?;
        }
    }
    let lookups = query.terms.iter().take(MAX_TERMS);
    let lookups: Vec<&str> = lookups.map(|term| term.lookup.as_str()).collect();
    let any = lookups.join(" OR ");
    let mut ids = if query.report.is_some() {
        matching_code(conn, &any, WINDOW + 1)?
    } else {
        matching(conn, &any, WINDOW + 1)?
    };
    let truncated = ids.len() > WINDOW;
    ids.truncate(WINDOW);
    if truncated {
        ids.extend(matching(conn, &format!("terms : ({any})"), NAME_WINDOW)?);
        for name in &query.names {
            ids.extend(symbols::files_defining(conn, name, 32)?);
        }
    }
    let mut evidence = Reported::default();
    if let Some(report) = &query.report {
        evidence = Reported::find(conn, report)?;
        let mut hinted: Vec<i64> = evidence.pointed.keys().copied().collect();
        hinted.extend(&evidence.definers);
        hinted.sort_unstable();
        ids.extend(hinted);
    }
    let similar = dense::similar_files(conn, query.meaning(task))?;
    if let Some(similar) = &similar {
        let mut nearest: Vec<_> = similar.iter().collect();
        nearest.sort_by(|a, b| b.1[0].total_cmp(&a.1[0]).then(a.0.cmp(b.0)));
        ids.extend(nearest.iter().take(NAME_WINDOW).map(|(id, _)| **id));
    }
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(*id));

    let mut candidates = Vec::with_capacity(ids.len());
    {
        let mut stmt = conn.prepare_cached("SELECT path, hash FROM files WHERE id = ?1")?;
        for id in ids {
            let row = stmt
                .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?;
            let Some((path, hash)): Option<(String, String)> = row else {
                continue;
            };
            let summary = summary::load(conn, id, &path, &hash)?;
            let similar = similar
                .as_ref()
                .and_then(|s| s.get(&id))
                .copied()
                .unwrap_or_default();
            candidates.push(Candidate {
                path,
                hash,
                summary,
                similar,
                pointed: evidence.pointed.remove(&id).unwrap_or_default(),
            });
        }
    }
    let mut files = score(&query, candidates, similar.is_some());
    // Agents act on source: prose and data follow it, and tests follow a request for code.
    files.sort_by(|a, b| {
        let role = |r: &Ranked| {
            (
                !context::is_code_path(&r.path),
                tests_first && !context::is_test_path(&r.path),
            )
        };
        role(a)
            .cmp(&role(b))
            .then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(Ranking {
        query,
        files,
        truncated,
        dense: similar.is_some(),
    })
}

fn score(query: &Query, candidates: Vec<Candidate>, dense: bool) -> Vec<Ranked> {
    let mean = |values: &mut dyn Iterator<Item = f32>| {
        let (sum, n) = values.fold((0.0, 0.0), |(sum, n), v| (sum + v, n + 1.0));
        sum / f32::max(n, 1.0)
    };
    let summaries = || candidates.iter().map(|c| &c.summary);
    let mean_words = mean(&mut summaries().map(Summary::words));
    let mean_outline = mean(&mut summaries().map(|s| s.outline_words() + 1.0));
    let passages: usize = summaries().map(Summary::passages).sum();
    let mean_passage = summaries().map(Summary::words).sum::<f32>() / passages.max(1) as f32;
    let keys: Vec<u32> = query.terms.iter().map(|t| summary::key(&t.stem)).collect();
    let total: f32 = query.terms.iter().map(|t| t.weight).sum::<f32>().max(1e-6);
    let bm25 = |counts: &[f32], length: f32, mean: f32| -> f32 {
        let terms = query.terms.iter().zip(counts);
        terms
            .map(|(t, count)| t.weight * saturate(*count, length, mean))
            .sum()
    };

    let titled = |counts: &[f32]| -> Vec<f32> {
        let terms = query.terms.iter().zip(counts);
        terms
            .map(|(t, count)| if t.in_title { *count } else { 0.0 })
            .collect()
    };

    let squashed_task = squashed(&query.task);
    let mut ranked = Vec::with_capacity(candidates.len());
    let mut summaries = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let summary = &candidate.summary;
        let path = std::path::Path::new(&candidate.path);
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let stem_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let directory = directory(&candidate.path);
        let stem_words: HashSet<String> = stems(stem_name).collect();
        let covered = query.mask(stem_name);
        let mut counts = vec![0.0; keys.len()];
        let mut by_passage: HashMap<usize, Vec<f32>> = HashMap::new();
        for (term, key) in keys.iter().enumerate() {
            for (passage, count) in summary.occurrences(*key) {
                counts[term] += count;
                by_passage
                    .entry(passage)
                    .or_insert_with(|| vec![0.0; keys.len()])[term] += count;
            }
        }
        let present = counts.iter().enumerate().fold(0_u64, |mask, (i, count)| {
            mask | (u64::from(*count > 0.0) << i)
        });
        let in_outline: Vec<f32> = keys.iter().map(|key| summary.in_outline(*key)).collect();
        let mut passages: Vec<f32> = by_passage
            .iter()
            .map(|(passage, counts)| bm25(counts, summary.passage_words(*passage), mean_passage))
            .collect();
        passages.sort_by(|a, b| b.total_cmp(a));
        let defines = query.names.iter().filter(|n| summary.defines(n)).count();
        let key = squashed(stem_name);
        let flag = |on: bool| f32::from(u8::from(on));
        let other_role = context::is_test_path(&candidate.path) && !query.about_tests
            || context::is_vendored_path(&candidate.path);
        let signals: Signals = [
            bm25(&counts, summary.words(), mean_words),
            bm25(&in_outline, summary.outline_words() + 1.0, mean_outline),
            query.weight(present) / total,
            query.weight(covered) / total,
            covered.count_ones() as f32 / stem_words.len().max(1) as f32,
            query.weight(query.mask(directory)) / total,
            passages.first().copied().unwrap_or(0.0),
            passages.iter().skip(1).take(3).sum(),
            defines.min(2) as f32,
            flag(query.names.iter().any(|n| squashed(n) == key)),
            // Copied and test code outweighs prose and helpers as a reason to look elsewhere.
            if other_role {
                2.0
            } else {
                flag(context::is_auxiliary_path(&candidate.path))
            },
            flag(matches!(
                name,
                "__init__.py" | "package-info.java" | "mod.rs" | "lib.rs" | "index.ts" | "index.js"
            )),
            (summary.names() as f32).ln_1p() / 8.0,
            candidate.similar[0].max(0.0),
            candidate.similar[1].max(0.0),
            candidate.similar[2].max(0.0),
            // A test named after the subject points at the subject, not at itself.
            flag(!other_role && key.len() > 3 && squashed_task.contains(&key)),
            query.weight(covered | query.mask(directory)) / total,
            0.0,
            0.0,
            candidate.pointed.share,
            if query.report.is_some() {
                bm25(&titled(&counts), summary.words(), mean_words)
            } else {
                0.0
            },
        ];
        ranked.push(Ranked {
            path: candidate.path,
            hash: candidate.hash,
            signals,
            score: 0.0,
            named: candidate.pointed.share > 0.3,
            lines: candidate.pointed.lines,
        });
        summaries.push(candidate.summary);
    }
    // Unbounded signals become a share of the best candidate's.
    // The coverage of a question means something by itself; nobody covers a whole report.
    let shares: &[usize] = if query.report.is_some() {
        &[0, 1, 2, 3, 5, 6, 7, 13, 14, 15, 17, 21]
    } else {
        &[0, 1, 6, 7, 13, 14, 15]
    };
    for &index in shares {
        let best = ranked.iter().map(|r| r.signals[index]).fold(0.0, f32::max);
        for r in &mut ranked {
            r.signals[index] /= best + 1e-6;
        }
    }
    let table = if dense { &WITH_MODEL } else { &LEXICAL };
    let weights = if query.report.is_some() {
        &table.report
    } else if query.one_word {
        &table.word
    } else {
        &table.phrase
    };
    let rescore = |ranked: &mut Vec<Ranked>| {
        for r in ranked {
            r.score = r.signals.iter().zip(weights).map(|(s, w)| s * w).sum();
        }
    };
    rescore(&mut ranked);
    learn(&mut ranked, &summaries);
    rescore(&mut ranked);
    ranked
}

/// Files the first pass trusts enough to learn from.
const TEACHERS: usize = 8;

/// Learns from this project what the question's words cannot say: the names the best files of
/// the first pass use, and the directories they sit in. Nothing learned is stored or shown;
/// it only orders files that were candidates already.
fn learn(ranked: &mut [Ranked], summaries: &[Summary]) {
    let mut order: Vec<usize> = (0..ranked.len())
        .filter(|i| {
            let path = &ranked[*i].path;
            context::is_code_path(path)
                && !context::is_test_path(path)
                && !context::is_vendored_path(path)
        })
        .collect();
    order.sort_by(|a, b| {
        let best = ranked[*b].score.total_cmp(&ranked[*a].score);
        best.then_with(|| ranked[*a].path.cmp(&ranked[*b].path))
    });
    order.truncate(TEACHERS);
    let Some(top) = order.first().map(|i| ranked[*i].score) else {
        return;
    };
    let teachers: Vec<(usize, f32, String)> = order
        .iter()
        .map(|i| {
            let r = &ranked[*i];
            (*i, (r.score - top).exp(), directory(&r.path).to_owned())
        })
        .collect();
    let everyone: f32 = teachers.iter().map(|(_, trust, _)| trust).sum();
    let mut definers: HashMap<u32, f32> = HashMap::new();
    for name in summaries.iter().flat_map(Summary::compound_names) {
        *definers.entry(name).or_default() += 1.0;
    }
    let mut users: HashMap<u32, f32> = HashMap::new();
    for (teacher, trust, _) in &teachers {
        for word in summaries[*teacher].vocabulary() {
            if definers.contains_key(&word) {
                *users.entry(word).or_default() += trust;
            }
        }
    }
    for (index, summary) in summaries.iter().enumerate() {
        // A teacher must not vouch for itself.
        let own = teachers
            .iter()
            .find(|(teacher, ..)| *teacher == index)
            .map_or(0.0, |(_, trust, _)| *trust);
        let others = everyone - own;
        if others < 1e-6 {
            continue;
        }
        let used = summary
            .compound_names()
            .filter_map(|name| Some((users.get(&name)? - own) / definers.get(&name)?))
            .fold(0.0, f32::max);
        let place = directory(&ranked[index].path);
        let near = teachers.iter().filter(|(_, _, d)| d == place);
        let near = near.map(|(_, trust, _)| trust).sum::<f32>() - own;
        let signals = &mut ranked[index].signals;
        signals[LEARNED_USE] = used / others;
        signals[LEARNED_PLACE] = near.max(0.0) / others;
    }
}

fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

/// Similarities of the files in `HashMap` order: best passage, next three, outline.
pub(crate) type Similar = HashMap<i64, [f32; 3]>;

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn word_forms_share_a_stem() {
        for (a, b) in [
            ("serialization", "serializer"),
            ("dependencies", "dependency"),
            ("caching", "cache"),
            ("routes", "routing"),
            ("mapped", "mapping"),
        ] {
            assert_eq!(stem(a), stem(b), "{a} {b}");
        }
        assert_ne!(stem("port"), stem("post"));
        assert_eq!(stem("çağırıyor"), "çağırıyor");
    }

    fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().expect("dir");
        for (path, text) in files {
            let path = dir.path().join("project").join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            std::fs::write(path, text).expect("write");
        }
        let db = dir.path().join("index.sqlite3");
        crate::synchronize_into(&dir.path().join("project"), &db).expect("sync");
        let conn = crate::connect(&db).expect("open");
        (dir, conn)
    }

    #[test]
    fn a_file_whose_names_the_best_match_uses_outranks_an_equal_one() {
        let helper = |name: &str| format!("fn {name}() {{ session }}\n");
        let (_dir, conn) = index(&[
            (
                "a/session_login.rs",
                "fn session_login() { rotate_key() }\n",
            ),
            ("b/aaa.rs", &helper("other_name")),
            ("c/bbb.rs", &helper("rotate_key")),
        ]);
        let ranking = rank_files(&conn, "session login", false).expect("rank");
        let paths: Vec<_> = ranking.files.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, ["a/session_login.rs", "c/bbb.rs", "b/aaa.rs"]);
        let used: Vec<f32> = ranking
            .files
            .iter()
            .map(|r| r.signals[LEARNED_USE])
            .collect();
        assert_eq!(used[0], 0.0, "nobody uses it, and it does not count itself");
        assert!(used[1] > 0.0 && used[2] == 0.0);
    }

    #[test]
    fn what_was_learned_adds_no_file() {
        let (_dir, conn) = index(&[
            ("login.rs", "fn login() { rotate_key() }\n"),
            ("keys.rs", "fn rotate_key() {}\n"),
        ]);
        let ranking = rank_files(&conn, "login", false).expect("rank");
        assert_eq!(ranking.files.len(), 1);
    }

    #[test]
    fn instructions_change_nothing_unless_they_are_all_there_is() {
        let (_dir, conn) = index(&[
            ("router.rs", "fn dispatch_route() {}\n"),
            ("files.rs", "fn relevant_files() {}\n"),
        ]);
        let order = |task: &str| -> Vec<String> {
            let ranking = rank_files(&conn, task, false).expect("rank");
            ranking.files.into_iter().map(|r| r.path).collect()
        };
        let agent = "I need to change route dispatch. Show me the relevant files first.";
        assert_eq!(order(agent), order("route dispatch"));
        assert_eq!(order(agent), ["router.rs"]);
        assert_eq!(order("Show me the relevant files for zebra"), ["files.rs"]);
    }

    #[test]
    fn passages_cover_every_non_blank_line_once() {
        let text = "fn a() {}\n\n".repeat(300) + "tail";
        let found = passages(&text);
        assert!(found.len() > 2);
        assert!(found.windows(2).all(|w| w[0].0.end <= w[1].0.start));
        let joined: usize = found
            .iter()
            .map(|(r, _)| text[r.clone()].matches("fn a").count())
            .sum();
        assert_eq!(joined, 300);
        for (range, first) in found {
            assert_eq!(text[..range.start].matches('\n').count() + 1, first);
        }
    }

    #[test]
    fn keyword_definitions_cover_languages_without_a_grammar() {
        let source = "defmodule Phoenix.Router do\n  def call(conn) do\nfun Table.insert(x) {\n_enable() {\nxmonad :: Config -> IO ()\nM.load = function(x)\nreturn foo(x)\nif (ready()) {\n";
        assert_eq!(
            keyword_definitions(source),
            [
                "Phoenix.Router",
                "call",
                "Table.insert",
                "_enable",
                "xmonad",
                "M.load"
            ]
        );
    }

    #[test]
    fn a_region_is_the_definition_that_covers_most_or_a_window_of_a_long_one() {
        let (_dir, conn) = index(&[("a.rs", "fn session_key() {}\n")]);
        let ranking = rank_files(&conn, "session key rotation", false).expect("rank");
        let filler = "    step();\n".repeat(60);
        let text = format!(
            "fn session() {{}}\nfn rotate() {{\n    session_key();\n    rotation();\n}}\nfn long() {{\n{filler}    session_key_rotation();\n}}\n"
        );
        let spans = [(1, 1), (2, 5), (6, 68)];
        assert_eq!(ranking.region(&text, &spans[..2], &[], 20), (2, 5));
        let (first, last) = ranking.region(&text, &spans[2..], &[], 20);
        assert!(first <= 67 && last == 68 && last + 1 - first == 20);
        // A line the report names decides between definitions that say the same.
        let twins = "fn one() { session_key() }\nfn two() { session_key() }\n";
        assert_eq!(ranking.region(twins, &[(1, 1), (2, 2)], &[2], 20), (2, 2));
        assert_eq!(ranking.region("", &[(1, 9)], &[], 20), (1, 1));
    }
}
