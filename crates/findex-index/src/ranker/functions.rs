//! Ranks the functions and methods a problem report most likely wants changed.
//!
//! Every function of the files the report leads to is a document of its own: its words, its name
//! and class, the phrases it shares with the report, the trace that runs through it. What the
//! best of them call, and what calls them, comes from the static analysis of `findex-semantics`.
//!
//! The model is fitted offline (`validation/harness/fit_functions.py`) on issues of the `train`
//! repositories of `validation/golden/fault_corpus.json`, from the signals computed here.

use super::function_weights::WEIGHTS;
use super::{last_segment, saturate, squashed, stem, Query, Ranked, Ranking, FILLER};
use crate::{camel_parts, context, report, symbols, Result};
use rusqlite::{Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};

/// Files whose functions compete.
const FILES: usize = 160;
/// Source read for one report.
const MAX_BYTES: usize = 8 << 20;
const MAX_FUNCTIONS: usize = 12_000;
/// Different words of a report that are counted.
const WORDS: usize = 400;
/// Words of a phrase shared with the report.
const PHRASE: usize = 3;

pub const FUNCTION_SIGNALS: [&str; 58] = [
    "file_score",
    "file_place",
    "file_share",
    "file_pointed",
    "auxiliary",
    "file_functions",
    "text",
    "own_text",
    "coverage",
    "title_text",
    "window",
    "share_in_file",
    "place_in_file",
    "rarest",
    "name_weight",
    "name_precision",
    "name_title",
    "name_written",
    "name_called",
    "name_code",
    "qualified",
    "class_written",
    "class_weight",
    "namesakes",
    "in_frame",
    "named_line",
    "phrase",
    "phrases",
    "uses_names",
    "uses_code",
    "lines",
    "method",
    "constructor",
    "private",
    "nested",
    "unmatched",
    "similar_name",
    "class_text",
    "neighbour_text",
    "snippet_text",
    "prose_text",
    "pairs",
    "lead",
    "name_early",
    "name_in_title",
    "class_in_title",
    "stem_weight",
    "stem_precision",
    "folder_weight",
    "role_sample",
    "role_built",
    "role_tooling",
    "role_migration",
    "role_declared",
    "own_share",
    "best_of_file",
    "name_all",
    "wide_window",
];
pub type FunctionSignals = [f32; FUNCTION_SIGNALS.len()];

pub struct Function {
    /// Place of its file in the ranking.
    pub file: usize,
    pub path: String,
    pub hash: String,
    pub name: String,
    pub kind: String,
    /// Class or function around it.
    pub container: Option<String>,
    pub first: usize,
    pub last: usize,
    pub signals: FunctionSignals,
}

/// What the report says about names, beyond the stems of its words.
struct Clues {
    /// Stem → its index and weight in the report.
    stems: HashMap<String, usize>,
    weights: Vec<f32>,
    titled: Vec<bool>,
    prose: Vec<bool>,
    /// Neighbouring words of the report, in either order.
    pairs: HashSet<(u16, u16)>,
    /// Names in order of appearance.
    places: HashMap<String, usize>,
    title_names: HashSet<String>,
    /// Every word as written, with its weight.
    written: HashMap<String, f32>,
    code: HashMap<String, f32>,
    /// Names written with an opening bracket: `load(`.
    called: HashSet<String>,
    /// `Store.load`, `Store::load`, `Store#load`: last two parts.
    qualified: HashSet<(String, String)>,
    /// Function names of trace frames, by their place in the trace.
    frames: HashMap<String, usize>,
    phrases: HashSet<u64>,
}

fn tokens(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|token| !token.is_empty())
}

fn hash(words: &[u64]) -> u64 {
    words.iter().fold(0xcbf2_9ce4_8422_2325, |h, w| {
        (h ^ w).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23)
    })
}

/// Lower-case words of a line, for phrases: messages survive formatting, not identifiers.
fn plain(line: &str) -> impl Iterator<Item = u64> + '_ {
    line.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            w.chars()
                .flat_map(char::to_lowercase)
                .fold(0xcbf2_9ce4_8422_2325, |h: u64, c| {
                    (h ^ u64::from(c)).wrapping_mul(0x0000_0100_0000_01b3)
                })
        })
}

impl Clues {
    fn read(task: &str, query: &Query) -> Self {
        let empty = report::Report::default();
        let read = query.report.as_ref().unwrap_or(&empty);
        let titled: HashSet<String> = super::stems(&read.title).collect();
        let mut clues = Self {
            stems: HashMap::new(),
            weights: Vec::new(),
            titled: Vec::new(),
            prose: Vec::new(),
            pairs: HashSet::new(),
            places: HashMap::new(),
            title_names: tokens(&read.title).map(str::to_owned).collect(),
            written: HashMap::new(),
            code: HashMap::new(),
            called: HashSet::new(),
            qualified: HashSet::new(),
            frames: HashMap::new(),
            phrases: HashSet::new(),
        };
        let prose: HashSet<String> = super::stems(&read.prose).collect();
        for (place, (word, weight)) in read.words.iter().enumerate() {
            clues.places.entry(word.clone()).or_insert(place);
            *clues.written.entry(word.clone()).or_default() += weight;
            if FILLER.contains(&word.to_lowercase().as_str()) {
                continue;
            }
            for part in word
                .split('_')
                .filter(|p| p.len() > 1)
                .flat_map(camel_parts)
            {
                let stem = stem(&part);
                let next = clues.weights.len();
                let index = *clues.stems.entry(stem).or_insert(next);
                if index == next {
                    clues.weights.push(0.0);
                    let stem = super::stem(&part);
                    clues.titled.push(titled.contains(&stem));
                    clues.prose.push(prose.contains(&stem));
                }
                clues.weights[index] += weight;
            }
        }
        for (name, weight) in &read.names {
            clues.code.insert(name.clone(), *weight);
        }
        let mut frame = 0;
        for line in task.lines() {
            let words: Vec<u64> = plain(line).collect();
            clues.phrases.extend(words.windows(PHRASE).map(hash));
            for (at, _) in line.match_indices('(') {
                let name = line[..at].rsplit(|c: char| !(c.is_alphanumeric() || c == '_'));
                if let Some(name) = name.into_iter().next().filter(|n| n.len() > 1) {
                    clues.called.insert(name.to_owned());
                }
            }
            for word in line
                .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '#' | '$')))
            {
                let parts: Vec<&str> = word
                    .split(['.', ':', '#'])
                    .filter(|p| !p.is_empty())
                    .collect();
                for pair in parts.windows(2) {
                    clues
                        .qualified
                        .insert((pair[0].to_owned(), pair[1].to_owned()));
                }
            }
            if report::is_frame(line) {
                frame += 1;
                let name = line
                    .rsplit_once(", in ")
                    .map(|(_, name)| name)
                    .or_else(|| line.trim_start().strip_prefix("at "));
                let name = name.and_then(|n| n.split(['(', '<', ' ']).find(|n| !n.is_empty()));
                if let Some(name) = name.map(last_segment).filter(|n| n.len() > 1) {
                    clues.frames.entry(name.to_owned()).or_insert(frame);
                }
            }
        }
        // The innermost Python frame comes last.
        if task.contains("most recent call last") {
            for place in clues.frames.values_mut() {
                *place = frame + 1 - *place;
            }
        }
        // The most repeated words are kept.
        if clues.weights.len() > WORDS {
            let mut order: Vec<usize> = (0..clues.weights.len()).collect();
            order.sort_by(|a, b| {
                clues.weights[*b]
                    .total_cmp(&clues.weights[*a])
                    .then(a.cmp(b))
            });
            for index in &order[WORDS..] {
                clues.weights[*index] = 0.0;
            }
        }
        for line in task.lines() {
            let terms: Vec<u16> = tokens(line).flat_map(|t| clues.answers(t)).collect();
            clues.pairs.extend(terms.windows(2).filter_map(pair));
        }
        clues
    }

    /// Indexes of the report's words an identifier is made of.
    fn answers(&self, token: &str) -> Vec<u16> {
        let mut found: Vec<u16> = Vec::new();
        for part in token
            .split(['_', '$'])
            .filter(|p| !p.is_empty())
            .flat_map(camel_parts)
        {
            if let Some(index) = self.stems.get(&stem(&part)) {
                if self.weights[*index] > 0.0 {
                    found.push(*index as u16);
                }
            }
        }
        found
    }
}

fn pair(terms: &[u16]) -> Option<(u16, u16)> {
    match terms {
        [a, b] if a != b => Some((*a.min(b), *a.max(b))),
        _ => None,
    }
}

/// Words of one function: how often each word of the report is in it.
#[derive(Default)]
struct Bag {
    counts: HashMap<u16, f32>,
    own: HashMap<u16, f32>,
    length: f32,
    own_length: f32,
    names: HashSet<u32>,
    phrases: usize,
    longest: usize,
    lines: Vec<Vec<u16>>,
    pairs: HashMap<(u16, u16), f32>,
    /// Comment above, signature and first lines.
    lead: Vec<u16>,
}

struct Line {
    comment: bool,
    terms: Vec<u16>,
    words: f32,
    /// Names of the report used here, by index into `Clues` order.
    names: Vec<u32>,
    phrases: usize,
    longest: usize,
}

struct File {
    path: String,
    functions: Vec<usize>,
}

/// What a file is for, from where it lies: a sample, a build product, tooling, a migration, a
/// declaration file.
fn role_of(path: &str) -> [f32; 5] {
    let path = path.to_lowercase();
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    let within = |names: &[&str]| parts.iter().any(|p| names.contains(p));
    let flag = |on: bool| f32::from(u8::from(on));
    [
        flag(within(&[
            "example",
            "examples",
            "demo",
            "demos",
            "doc",
            "docs",
            "sample",
            "samples",
            "tutorial",
            "tutorials",
            "benchmark",
            "benchmarks",
            "bench",
            "website",
            "playground",
            "stories",
        ])),
        flag(
            within(&[
                "dist",
                "build",
                "vendor",
                "vendors",
                "third_party",
                "bundle",
                "browser",
                "lib-cov",
                "umd",
                "generated",
                "_vendor",
                "extern",
                "externals",
            ]) || name.contains(".min.")
                || name.contains(".bundle.")
                || name.contains("generated"),
        ),
        flag(
            within(&[
                "scripts", "script", "tools", "tool", "ci", ".github", "tasks", "gulp",
            ]) || parts.is_empty()
                && !matches!(name, "index.js" | "index.ts" | "main.js" | "main.py")
                || name.contains(".config."),
        ),
        flag(within(&["migrations", "migration", "alembic"])),
        flag(name.ends_with(".d.ts") || name.ends_with(".pyi")),
    ]
}

fn share(value: f32, best: f32) -> f32 {
    if best > 0.0 {
        value / best
    } else {
        0.0
    }
}

/// Source files without any word of the report, those beside the likeliest files first. A fault
/// often lies in a helper that nothing in the report describes.
fn unmatched(conn: &Connection, ranking: &Ranking) -> Result<Vec<Ranked>> {
    let known: HashSet<&str> = ranking.files.iter().map(|f| f.path.as_str()).collect();
    if known.len() >= FILES {
        return Ok(Vec::new());
    }
    let folder = |path: &str| path.rsplit_once('/').map_or("", |(f, _)| f).to_owned();
    let mut near: HashMap<String, usize> = HashMap::new();
    for (place, file) in ranking.files.iter().enumerate() {
        near.entry(folder(&file.path)).or_insert(place);
    }
    let lowest = ranking.files.iter().map(|f| f.score);
    let lowest = lowest.fold(0.0, f32::min);
    let mut stmt = conn.prepare_cached("SELECT path, hash FROM files ORDER BY path")?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (path, hash) = row?;
        if !known.contains(path.as_str())
            && context::is_code_path(&path)
            && !context::is_test_path(&path)
        {
            let place = near.get(&folder(&path)).copied().unwrap_or(usize::MAX);
            out.push((place, Ranked::unmatched(path, hash, lowest)));
        }
    }
    out.sort_by_key(|(place, _)| *place);
    out.truncate(FILES);
    Ok(out.into_iter().map(|(_, file)| file).collect())
}

/// Functions of the ranked files with their signals, in file and line order.
pub(crate) fn candidates(
    conn: &Connection,
    ranking: &Ranking,
    task: &str,
) -> Result<Vec<Function>> {
    let query = &ranking.query;
    let clues = Clues::read(task, query);
    let names: Vec<&String> = clues.written.keys().collect();
    let name_index: HashMap<&str, u32> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (name.as_str(), i as u32))
        .collect();
    let mut known: HashMap<String, (Vec<u16>, Option<u32>)> = HashMap::new();
    let mut functions: Vec<Function> = Vec::new();
    let mut bags: Vec<Bag> = Vec::new();
    let mut files: Vec<File> = Vec::new();
    let best = ranking.files.first().map_or(0.0, |f| f.score);
    let near = ranking.files.iter().take(12);
    let total: f32 = near.map(|f| (f.score - best).exp()).sum::<f32>().max(1e-6);
    let mut bytes = 0;
    let mut body = conn.prepare_cached(
        "SELECT d.body FROM docs AS d JOIN files AS f ON f.id = d.rowid WHERE f.path = ?1",
    )?;
    let others = unmatched(conn, ranking)?;
    let eligible = ranking.files.iter().chain(&others).enumerate();
    let eligible =
        eligible.filter(|(_, f)| context::is_code_path(&f.path) && !context::is_test_path(&f.path));
    for (place, (index, file)) in eligible.take(FILES).enumerate() {
        let defined = symbols::definitions_in_file(conn, &file.path, &file.hash, 2048)?;
        let mut spans: Vec<_> = defined.iter().filter(|d| d.kind != "impl").collect();
        spans.sort_by_key(|d| (d.start_line, usize::MAX - d.end_line));
        let callable = |kind: &str| matches!(kind, "function" | "method" | "macro");
        if !spans.iter().any(|d| callable(&d.kind)) {
            continue;
        }
        let text: Option<String> = body.query_row([&file.path], |row| row.get(0)).optional()?;
        let Some(text) = text else { continue };
        bytes += text.len();
        if bytes > MAX_BYTES || functions.len() > MAX_FUNCTIONS {
            break;
        }
        let lines: Vec<Line> = text
            .lines()
            .map(|line| {
                let start = line.trim_start();
                let mut out = Line {
                    comment: ["//", "*", "/*", "#", "@"]
                        .iter()
                        .any(|m| start.starts_with(m)),
                    terms: Vec::new(),
                    words: 0.0,
                    names: Vec::new(),
                    phrases: 0,
                    longest: 0,
                };
                for token in tokens(line) {
                    if !known.contains_key(token) {
                        let entry = (clues.answers(token), name_index.get(token).copied());
                        known.insert(token.to_owned(), entry);
                    }
                    let (terms, name) = &known[token];
                    out.terms.extend(terms);
                    out.names.extend(name);
                    out.words += 1.0;
                }
                let words: Vec<u64> = plain(line).collect();
                let mut run = 0;
                for gram in words.windows(PHRASE) {
                    if clues.phrases.contains(&hash(gram)) {
                        out.phrases += 1;
                        run += 1;
                        out.longest = out.longest.max(run);
                    } else {
                        run = 0;
                    }
                }
                out
            })
            .collect();
        let python = file.path.ends_with(".py") || file.path.ends_with(".pyi");
        let mut group = File {
            path: file.path.clone(),
            functions: Vec::new(),
        };
        let role = file.signals[10];
        for (at, span) in spans.iter().enumerate() {
            if !callable(&span.kind) || span.start_line > lines.len() {
                continue;
            }
            let (first, last) = (span.start_line, span.end_line.min(lines.len()));
            let around: Vec<_> = spans[..at]
                .iter()
                .filter(|o| o.start_line <= first && o.end_line >= span.end_line)
                .collect();
            let nested = around.iter().any(|o| callable(&o.kind));
            // A function inside a Python function is part of it.
            if python && nested {
                continue;
            }
            // Overloads and accessors of one name on the same lines are one place.
            let same = |f: &usize| {
                let f: &Function = &functions[*f];
                f.first == first && f.last == last
            };
            if group.functions.iter().rev().take(2).any(same) {
                continue;
            }
            let mut bag = Bag::default();
            let inner: Vec<_> = spans[at + 1..]
                .iter()
                .take_while(|o| o.start_line <= last)
                .filter(|o| callable(&o.kind) && o.end_line <= span.end_line)
                .collect();
            for number in first..=last {
                let line = &lines[number - 1];
                let own = !inner
                    .iter()
                    .any(|o| o.start_line <= number && number <= o.end_line);
                for term in &line.terms {
                    *bag.counts.entry(*term).or_default() += 1.0;
                    if own {
                        *bag.own.entry(*term).or_default() += 1.0;
                    }
                }
                bag.length += line.words;
                bag.own_length += if own { line.words } else { 0.0 };
                bag.names.extend(&line.names);
                if own {
                    for key in line.terms.windows(2).filter_map(pair) {
                        if clues.pairs.contains(&key) {
                            *bag.pairs.entry(key).or_default() += 1.0;
                        }
                    }
                    bag.phrases += line.phrases;
                    bag.longest = bag.longest.max(line.longest);
                }
                bag.lines
                    .push(if own { line.terms.clone() } else { Vec::new() });
            }
            let above = lines[..first - 1].iter().rev().take(12);
            let above = above.take_while(|line| line.comment);
            let start = lines[first - 1..last].iter().take(5);
            bag.lead
                .extend(above.chain(start).flat_map(|line| &line.terms));
            bag.lead.sort_unstable();
            bag.lead.dedup();
            let container = around.last().map(|o| o.name.clone());
            let name = last_segment(&span.name).to_owned();
            let flag = |on: bool| f32::from(u8::from(on));
            let mut signals = [0.0; FUNCTION_SIGNALS.len()];
            signals[0] = file.score - best;
            signals[1] = (1.0 + place as f32).ln();
            signals[2] = (file.score - best).exp() / total;
            signals[3] = file.signals[20];
            signals[4] = role;
            let written = clues.written.get(&name).copied().unwrap_or(0.0);
            let long = squashed(&name).len() > 2;
            signals[17] = if long { written.ln_1p() } else { 0.0 };
            signals[18] = flag(long && clues.called.contains(&name));
            signals[19] = clues.code.get(&name).copied().unwrap_or(0.0).ln_1p();
            signals[20] = flag(
                container
                    .as_ref()
                    .is_some_and(|c| clues.qualified.contains(&(c.clone(), name.clone()))),
            );
            let class = container.as_ref().filter(|c| squashed(c).len() > 2);
            signals[21] = class.map_or(0.0, |c| {
                clues.written.get(c).copied().unwrap_or(0.0).ln_1p()
            });
            let inside = |line: &usize| (first..=last).contains(line);
            signals[25] = file
                .lines
                .iter()
                .position(|l| inside(l))
                .map_or(0.0, |at| 1.0 / (1.0 + at as f32));
            signals[24] = clues.frames.get(&name).map_or(0.0, |at| {
                let sure = if file.signals[20] > 0.0 { 1.0 } else { 0.3 };
                sure / *at as f32
            });
            signals[26] = (bag.longest.min(8) as f32) / 8.0;
            signals[27] = (bag.phrases as f32).ln_1p();
            signals[30] = ((last + 1 - first) as f32).ln();
            signals[31] = flag(span.kind == "method");
            signals[32] = flag(matches!(
                name.as_str(),
                "constructor" | "__init__" | "__new__"
            ));
            signals[33] = flag(name.starts_with('_') || name.starts_with('#'));
            signals[34] = flag(nested);
            signals[35] = flag(index >= ranking.files.len());
            let early = clues.places.get(&name).filter(|_| long);
            signals[43] = early.map_or(0.0, |at| 1.0 / (1.0 + *at as f32 / 10.0));
            signals[44] = flag(long && clues.title_names.contains(&name));
            signals[45] = flag(class.is_some_and(|c| clues.title_names.contains(c)));
            signals[49..54].copy_from_slice(&role_of(&file.path));
            signals[54] = share(bag.own_length, bag.length);
            group.functions.push(functions.len());
            functions.push(Function {
                file: index,
                path: file.path.clone(),
                hash: file.hash.clone(),
                name,
                kind: span.kind.clone(),
                container,
                first,
                last,
                signals,
            });
            bags.push(bag);
        }
        files.push(group);
    }
    weigh(&clues, &names, &mut functions, &bags, &files);
    Ok(functions)
}

/// The signals that compare a function with the others.
fn weigh(
    clues: &Clues,
    names: &[&String],
    functions: &mut [Function],
    bags: &[Bag],
    files: &[File],
) {
    let count = functions.len() as f32;
    let mut held: HashMap<u16, f32> = HashMap::new();
    let mut users: HashMap<u32, f32> = HashMap::new();
    for bag in bags {
        for term in bag.counts.keys() {
            *held.entry(*term).or_default() += 1.0;
        }
        for name in &bag.names {
            *users.entry(*name).or_default() += 1.0;
        }
    }
    let rarity = |found: f32| (1.0 + (count - found + 0.5).max(0.5) / (found + 0.5)).ln();
    let weights: Vec<f32> = clues
        .weights
        .iter()
        .enumerate()
        .map(|(i, weight)| match held.get(&(i as u16)) {
            Some(found) if *weight > 0.0 => rarity(*found) * (1.0 + weight.ln_1p()),
            _ => 0.0,
        })
        .collect();
    let mut paired: HashMap<(u16, u16), f32> = HashMap::new();
    for bag in bags {
        for key in bag.pairs.keys() {
            *paired.entry(*key).or_default() += 1.0;
        }
    }
    let total: f32 = weights.iter().sum::<f32>().max(1e-6);
    let mean = |f: &dyn Fn(&Bag) -> f32| bags.iter().map(f).sum::<f32>() / count.max(1.0);
    let (length, own_length) = (mean(&|b| b.length), mean(&|b| b.own_length));
    let mut namesakes: HashMap<String, f32> = HashMap::new();
    for function in functions.iter() {
        *namesakes.entry(function.name.clone()).or_default() += 1.0;
    }
    // Sums are taken in term order: the order of a hash map changes from run to run.
    let sorted = |counts: &HashMap<u16, f32>| {
        let mut all: Vec<(u16, f32)> = counts.iter().map(|(t, c)| (*t, *c)).collect();
        all.sort_by_key(|(term, _)| *term);
        all
    };
    for (function, bag) in functions.iter_mut().zip(bags) {
        let counts = sorted(&bag.counts);
        let score =
            |counts: &[(u16, f32)], length: f32, mean: f32, of: &dyn Fn(usize) -> bool| -> f32 {
                let wanted = counts.iter().filter(|(t, _)| of(usize::from(*t)));
                wanted
                    .map(|(t, c)| weights[usize::from(*t)] * saturate(*c, length, mean))
                    .sum()
            };
        let s = &mut function.signals;
        s[6] = score(&counts, bag.length, length, &|_| true);
        let own = sorted(&bag.own);
        s[7] = score(&own, bag.own_length, own_length, &|_| true);
        s[39] = score(&own, bag.own_length, own_length, &|t| !clues.prose[t]);
        s[40] = score(&own, bag.own_length, own_length, &|t| clues.prose[t]);
        s[8] = counts
            .iter()
            .map(|(t, _)| weights[usize::from(*t)])
            .sum::<f32>()
            / total;
        s[9] = score(&counts, bag.length, length, &|t| clues.titled[t]);
        let mut pairs: Vec<_> = bag.pairs.iter().collect();
        pairs.sort_unstable_by_key(|(key, _)| **key);
        s[41] = pairs
            .iter()
            .map(|(key, c)| rarity(paired[*key]) * saturate(**c, bag.own_length, own_length))
            .sum();
        s[42] = bag.lead.iter().map(|t| weights[usize::from(*t)]).sum();
        let mut window: Vec<u16> = Vec::new();
        for at in 0..bag.lines.len() {
            window.clear();
            window.extend(
                bag.lines[at..(at + 5).min(bag.lines.len())]
                    .iter()
                    .flatten(),
            );
            window.sort_unstable();
            window.dedup();
            s[10] = s[10].max(window.iter().map(|t| weights[usize::from(*t)]).sum());
        }
        for at in (0..bag.lines.len()).step_by(5) {
            window.clear();
            window.extend(
                bag.lines[at..(at + 20).min(bag.lines.len())]
                    .iter()
                    .flatten(),
            );
            window.sort_unstable();
            window.dedup();
            s[57] = s[57].max(window.iter().map(|t| weights[usize::from(*t)]).sum());
        }
        s[13] = counts
            .iter()
            .map(|(t, _)| weights[usize::from(*t)])
            .fold(0.0, f32::max);
        let mut parts = clues.answers(&function.name);
        parts.sort_unstable();
        parts.dedup();
        let all = function.name.split('_').filter(|p| !p.is_empty());
        let all = all.flat_map(camel_parts).count().max(1);
        s[14] = parts.iter().map(|t| weights[usize::from(*t)]).sum();
        s[56] = if parts.len() >= all && all > 1 {
            s[14]
        } else {
            0.0
        };
        s[15] = (parts.len() as f32 / all as f32).min(1.0);
        s[16] = parts
            .iter()
            .filter(|t| clues.titled[usize::from(**t)])
            .map(|t| weights[usize::from(*t)])
            .sum();
        if let Some(class) = &function.container {
            let mut parts = clues.answers(class);
            parts.sort_unstable();
            parts.dedup();
            s[22] = parts.iter().map(|t| weights[usize::from(*t)]).sum();
        }
        let (folder, file) = function
            .path
            .rsplit_once('/')
            .unwrap_or(("", &function.path));
        let stem = file.split('.').next().unwrap_or(file);
        let known = |text: &str| {
            let all: Vec<&str> = tokens(text).collect();
            let mut found: Vec<u16> = all.iter().flat_map(|t| clues.answers(t)).collect();
            found.sort_unstable();
            found.dedup();
            let parts = all.iter().flat_map(|t| t.split('_')).flat_map(camel_parts);
            let sum: f32 = found.iter().map(|t| weights[usize::from(*t)]).sum();
            (sum, found.len() as f32 / parts.count().max(1) as f32)
        };
        (s[46], s[47]) = known(stem);
        s[48] = known(folder.rsplit('/').next().unwrap_or_default()).0;
        s[23] = namesakes[&function.name].ln();
        // A name of the report used in the body, unless everybody uses it.
        let mut used: Vec<u32> = bag.names.iter().copied().collect();
        used.sort_unstable();
        for name in used {
            let word = names[name as usize];
            if *word == function.name || super::squashed(word).len() < 3 {
                continue;
            }
            let rare = rarity(users[&name]);
            s[28] += rare * clues.written[word].ln_1p();
            s[29] += rare * clues.code.get(word).copied().unwrap_or(0.0).ln_1p();
        }
    }
    for file in files {
        let best = file
            .functions
            .iter()
            .map(|f| functions[*f].signals[7])
            .fold(0.0, f32::max);
        let mut order = file.functions.clone();
        order.sort_by(|a, b| {
            functions[*b].signals[7]
                .total_cmp(&functions[*a].signals[7])
                .then(a.cmp(b))
        });
        for (place, index) in order.iter().enumerate() {
            let s = &mut functions[*index].signals;
            s[5] = (file.functions.len() as f32).ln();
            s[11] = share(s[7], best);
            s[12] = 1.0 / (1.0 + place as f32);
        }
        let mut classes: HashMap<Option<String>, f32> = HashMap::new();
        for index in &file.functions {
            let f = &functions[*index];
            let known = classes.entry(f.container.clone()).or_default();
            *known = known.max(f.signals[7]);
        }
        for (at, index) in file.functions.iter().enumerate() {
            let near = |other: Option<usize>| {
                other
                    .and_then(|o| file.functions.get(o))
                    .map_or(0.0, |f| functions[*f].signals[7])
            };
            let beside = near(at.checked_sub(1)).max(near(Some(at + 1)));
            let class = classes[&functions[*index].container];
            let s = &mut functions[*index].signals;
            s[55] = best;
            s[37] = class;
            s[38] = beside;
        }
        debug_assert!(file
            .functions
            .iter()
            .all(|f| functions[*f].path == file.path));
    }
    // Sums over the report's words mean something next to the best function only.
    for index in [
        6, 7, 9, 10, 13, 14, 16, 22, 28, 29, 37, 38, 39, 40, 41, 42, 46, 48, 55, 56, 57,
    ] {
        let best = functions
            .iter()
            .map(|f| f.signals[index])
            .fold(0.0, f32::max);
        for f in functions.iter_mut() {
            f.signals[index] = share(f.signals[index], best);
        }
    }
}

/// The stems of a report with their weight in it, times a hundred.
pub(crate) fn asked(task: &str) -> Vec<(String, u32)> {
    let read = report::parse(task);
    let query = Query {
        report: Some(read),
        ..Query::parse("")
    };
    let clues = Clues::read(task, &query);
    let mut all: Vec<_> = clues.stems.into_iter().collect();
    all.sort_by_key(|(_, index)| *index);
    all.into_iter()
        .map(|(stem, index)| (stem, (clues.weights[index] * 100.0) as u32))
        .collect()
}

/// Words of some functions, for offline fitting: the stems of every span with their counts.
pub(crate) fn words(
    conn: &Connection,
    spans: &[(String, usize, usize)],
) -> Result<Vec<Vec<(String, u32)>>> {
    let mut body = conn.prepare(
        "SELECT d.body FROM docs AS d JOIN files AS f ON f.id = d.rowid WHERE f.path = ?1",
    )?;
    let mut open: (String, String) = Default::default();
    let mut out = Vec::new();
    for (path, first, last) in spans {
        if open.0 != *path {
            open = (path.clone(), body.query_row([path], |row| row.get(0))?);
        }
        let mut order: Vec<(String, u32)> = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        let lines = open.1.lines().skip(first - 1).take(last + 1 - first);
        for stem in lines.flat_map(super::stems) {
            let next = order.len();
            let at = *seen.entry(stem.clone()).or_insert(next);
            if at == next {
                order.push((stem, 0));
            }
            order[at].1 += 1;
        }
        out.push(order);
    }
    Ok(out)
}

/// Functions with their scores, likeliest first.
pub(crate) fn ranked(
    conn: &Connection,
    ranking: &Ranking,
    task: &str,
) -> Result<Vec<(f32, Function)>> {
    let all = candidates(conn, ranking, task)?;
    let mut all: Vec<_> = all.into_iter().map(|f| (score(&f.signals), f)).collect();
    all.sort_by(|(a, f), (b, g)| {
        b.total_cmp(a)
            .then_with(|| f.path.cmp(&g.path))
            .then_with(|| f.first.cmp(&g.first))
    });
    Ok(all)
}

fn score(signals: &FunctionSignals) -> f32 {
    signals.iter().zip(&WEIGHTS).map(|(s, w)| s * w).sum()
}

/// What speaks for a function, strongest kind of evidence first.
pub(crate) fn reasons(function: &Function) -> Vec<String> {
    let s = &function.signals;
    let mut out = Vec::new();
    let mut say = |on: bool, text: &str| {
        if on && out.len() < 4 {
            out.push(text.to_owned());
        }
    };
    say(s[24] >= 0.3, "in the stack trace");
    say(s[20] > 0.0, "named with its class");
    say(s[44] > 0.0, "named in the title");
    say(s[44] == 0.0 && s[17] > 0.0, "named in the report");
    say(s[21] > 0.0, "its class is named");
    say(s[3] > 0.0, "the report points at its file");
    say(s[26] >= 0.5, "holds a phrase of the report");
    say(
        s[17] == 0.0 && s[15] >= 0.5 && s[14] >= 0.3,
        "its name says what the report says",
    );
    say(s[29] >= 0.4, "uses names of the report");
    say(s[7] >= 0.6, "among the closest in words");
    say(s[2] >= 0.3, "in the likeliest file");
    drop(say);
    if out.is_empty() {
        out.push("shares words with the report".to_owned());
    }
    out
}
