//! Ranks the functions and methods a problem report most likely wants changed.
//!
//! Every function of the files the report leads to is a document of its own: its words, its name
//! and class, the phrases it shares with the report, the trace that runs through it. The best of
//! them get a closer look (`closer`).
//!
//! The model is fitted offline (`validation/harness/fit_functions.py`) on issues of the `train`
//! repositories of `validation/golden/fault_corpus.json`, from the signals computed here.

use super::closer::{self, CloserSignals};
use super::function_weights::{ALONE, LEAVES, NODES, ROOTS};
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
/// Places in the signals of a file: it is a test, a sample or generated; the report points at it.
const NOT_SOURCE: usize = 10;
const POINTED: usize = 20;
/// Words of a phrase shared with the report.
const PHRASE: usize = 3;

/// Signals of a function by itself, in the order of the weights.
pub(crate) mod own {
    crate::ranker::signals! { ALL:
        FILE_SCORE,
        FILE_PLACE,
        FILE_SHARE,
        FILE_POINTED,
        AUXILIARY,
        FILE_FUNCTIONS,
        TEXT,
        OWN_TEXT,
        COVERAGE,
        TITLE_TEXT,
        WINDOW,
        SHARE_IN_FILE,
        PLACE_IN_FILE,
        RAREST,
        NAME_WEIGHT,
        NAME_PRECISION,
        NAME_TITLE,
        NAME_WRITTEN,
        NAME_CODE,
        QUALIFIED,
        CLASS_WRITTEN,
        CLASS_WEIGHT,
        NAMESAKES,
        IN_FRAME,
        NAMED_LINE,
        PHRASE,
        USES_NAMES,
        USES_CODE,
        LINES,
        METHOD,
        PRIVATE,
        UNMATCHED,
        CLASS_TEXT,
        NEIGHBOUR_TEXT,
        PROSE_TEXT,
        PAIRS,
        NAME_IN_TITLE,
        CLASS_IN_TITLE,
        STEM_WEIGHT,
        STEM_PRECISION,
        FOLDER_WEIGHT,
        ROLE_SAMPLE,
        ROLE_BUILT,
        ROLE_TOOLING,
        ROLE_DECLARED,
        OWN_SHARE,
        BEST_OF_FILE,
        WIDE_WINDOW,
    }
}
pub type FunctionSignals = [f32; own::ALL.len()];

pub struct Function {
    pub path: String,
    pub hash: String,
    pub file_bytes: usize,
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
    title_names: HashSet<String>,
    /// Every word as written, with its weight.
    written: HashMap<String, f32>,
    code: HashMap<String, f32>,
    /// `Store.load`, `Store::load`, `Store#load`: last two parts.
    qualified: HashSet<(String, String)>,
    /// Function names of trace frames, by their place in the trace.
    frames: HashMap<String, usize>,
    phrases: HashSet<u64>,
}

pub(super) fn tokens(line: &str) -> impl Iterator<Item = &str> {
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
            title_names: tokens(&read.title).map(str::to_owned).collect(),
            written: HashMap::new(),
            code: HashMap::new(),
            qualified: HashSet::new(),
            frames: HashMap::new(),
            phrases: HashSet::new(),
        };
        let prose: HashSet<String> = super::stems(&read.prose).collect();
        for (word, weight) in &read.words {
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
    longest: usize,
    lines: Vec<Vec<u16>>,
    pairs: HashMap<(u16, u16), f32>,
}

struct Line {
    terms: Vec<u16>,
    words: f32,
    /// Names of the report used here, by index into `Clues` order.
    names: Vec<u32>,
    longest: usize,
}

struct File {
    path: String,
    functions: Vec<usize>,
}

/// What a file is for, from where it lies: a sample, a build product, tooling, a declaration file.
fn role_of(path: &str) -> [f32; 4] {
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
fn candidates(conn: &Connection, ranking: &Ranking, clues: &Clues) -> Result<Vec<Function>> {
    // In order, so that sums over them do not change from run to run.
    let mut names: Vec<&String> = clues.written.keys().collect();
    names.sort_unstable();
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
                let mut out = Line {
                    terms: Vec::new(),
                    words: 0.0,
                    names: Vec::new(),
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
        let role = file.signals[NOT_SOURCE];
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
                    bag.longest = bag.longest.max(line.longest);
                }
                bag.lines
                    .push(if own { line.terms.clone() } else { Vec::new() });
            }
            let container = around.last().map(|o| o.name.clone());
            let name = last_segment(&span.name).to_owned();
            let flag = |on: bool| f32::from(u8::from(on));
            let mut signals = [0.0; own::ALL.len()];
            signals[own::FILE_SCORE] = file.score - best;
            signals[own::FILE_PLACE] = (1.0 + place as f32).ln();
            signals[own::FILE_SHARE] = (file.score - best).exp() / total;
            signals[own::FILE_POINTED] = file.signals[POINTED];
            signals[own::AUXILIARY] = role;
            let written = clues.written.get(&name).copied().unwrap_or(0.0);
            let long = squashed(&name).len() > 2;
            signals[own::NAME_WRITTEN] = if long { written.ln_1p() } else { 0.0 };
            signals[own::NAME_CODE] = clues.code.get(&name).copied().unwrap_or(0.0).ln_1p();
            signals[own::QUALIFIED] = flag(
                container
                    .as_ref()
                    .is_some_and(|c| clues.qualified.contains(&(c.clone(), name.clone()))),
            );
            let class = container.as_ref().filter(|c| squashed(c).len() > 2);
            signals[own::CLASS_WRITTEN] = class.map_or(0.0, |c| {
                clues.written.get(c).copied().unwrap_or(0.0).ln_1p()
            });
            let inside = |line: &usize| (first..=last).contains(line);
            signals[own::NAMED_LINE] = file
                .lines
                .iter()
                .position(inside)
                .map_or(0.0, |at| 1.0 / (1.0 + at as f32));
            signals[own::IN_FRAME] = clues.frames.get(&name).map_or(0.0, |at| {
                let sure = if file.signals[POINTED] > 0.0 {
                    1.0
                } else {
                    0.3
                };
                sure / *at as f32
            });
            signals[own::PHRASE] = (bag.longest.min(8) as f32) / 8.0;
            signals[own::LINES] = ((last + 1 - first) as f32).ln();
            signals[own::METHOD] = flag(span.kind == "method");
            signals[own::PRIVATE] = flag(name.starts_with('_') || name.starts_with('#'));
            signals[own::UNMATCHED] = flag(index >= ranking.files.len());
            signals[own::NAME_IN_TITLE] = flag(long && clues.title_names.contains(&name));
            signals[own::CLASS_IN_TITLE] =
                flag(class.is_some_and(|c| clues.title_names.contains(c)));
            signals[own::ROLE_SAMPLE..=own::ROLE_DECLARED].copy_from_slice(&role_of(&file.path));
            signals[own::OWN_SHARE] = share(bag.own_length, bag.length);
            group.functions.push(functions.len());
            functions.push(Function {
                path: file.path.clone(),
                hash: file.hash.clone(),
                file_bytes: text.len(),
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
    weigh(clues, &names, &mut functions, &bags, &files);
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
        s[own::TEXT] = score(&counts, bag.length, length, &|_| true);
        let own = sorted(&bag.own);
        s[own::OWN_TEXT] = score(&own, bag.own_length, own_length, &|_| true);
        s[own::PROSE_TEXT] = score(&own, bag.own_length, own_length, &|t| clues.prose[t]);
        s[own::COVERAGE] = counts
            .iter()
            .map(|(t, _)| weights[usize::from(*t)])
            .sum::<f32>()
            / total;
        s[own::TITLE_TEXT] = score(&counts, bag.length, length, &|t| clues.titled[t]);
        let mut pairs: Vec<_> = bag.pairs.iter().collect();
        pairs.sort_unstable_by_key(|(key, _)| **key);
        s[own::PAIRS] = pairs
            .iter()
            .map(|(key, c)| rarity(paired[*key]) * saturate(**c, bag.own_length, own_length))
            .sum();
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
            s[own::WINDOW] =
                s[own::WINDOW].max(window.iter().map(|t| weights[usize::from(*t)]).sum());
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
            s[own::WIDE_WINDOW] =
                s[own::WIDE_WINDOW].max(window.iter().map(|t| weights[usize::from(*t)]).sum());
        }
        s[own::RAREST] = counts
            .iter()
            .map(|(t, _)| weights[usize::from(*t)])
            .fold(0.0, f32::max);
        let mut parts = clues.answers(&function.name);
        parts.sort_unstable();
        parts.dedup();
        let all = function.name.split('_').filter(|p| !p.is_empty());
        let all = all.flat_map(camel_parts).count().max(1);
        s[own::NAME_WEIGHT] = parts.iter().map(|t| weights[usize::from(*t)]).sum();
        s[own::NAME_PRECISION] = (parts.len() as f32 / all as f32).min(1.0);
        s[own::NAME_TITLE] = parts
            .iter()
            .filter(|t| clues.titled[usize::from(**t)])
            .map(|t| weights[usize::from(*t)])
            .sum();
        if let Some(class) = &function.container {
            let mut parts = clues.answers(class);
            parts.sort_unstable();
            parts.dedup();
            s[own::CLASS_WEIGHT] = parts.iter().map(|t| weights[usize::from(*t)]).sum();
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
        (s[own::STEM_WEIGHT], s[own::STEM_PRECISION]) = known(stem);
        s[own::FOLDER_WEIGHT] = known(folder.rsplit('/').next().unwrap_or_default()).0;
        s[own::NAMESAKES] = namesakes[&function.name].ln();
        // A name of the report used in the body, unless everybody uses it.
        let mut used: Vec<u32> = bag.names.iter().copied().collect();
        used.sort_unstable();
        for name in used {
            let word = names[name as usize];
            if *word == function.name || super::squashed(word).len() < 3 {
                continue;
            }
            let rare = rarity(users[&name]);
            s[own::USES_NAMES] += rare * clues.written[word].ln_1p();
            s[own::USES_CODE] += rare * clues.code.get(word).copied().unwrap_or(0.0).ln_1p();
        }
    }
    for file in files {
        let best = file
            .functions
            .iter()
            .map(|f| functions[*f].signals[own::OWN_TEXT])
            .fold(0.0, f32::max);
        let mut order = file.functions.clone();
        order.sort_by(|a, b| {
            functions[*b].signals[own::OWN_TEXT]
                .total_cmp(&functions[*a].signals[own::OWN_TEXT])
                .then(a.cmp(b))
        });
        for (place, index) in order.iter().enumerate() {
            let s = &mut functions[*index].signals;
            s[own::FILE_FUNCTIONS] = (file.functions.len() as f32).ln();
            s[own::SHARE_IN_FILE] = share(s[own::OWN_TEXT], best);
            s[own::PLACE_IN_FILE] = 1.0 / (1.0 + place as f32);
        }
        let mut classes: HashMap<Option<String>, f32> = HashMap::new();
        for index in &file.functions {
            let f = &functions[*index];
            let known = classes.entry(f.container.clone()).or_default();
            *known = known.max(f.signals[own::OWN_TEXT]);
        }
        for (at, index) in file.functions.iter().enumerate() {
            let near = |other: Option<usize>| {
                other
                    .and_then(|o| file.functions.get(o))
                    .map_or(0.0, |f| functions[*f].signals[own::OWN_TEXT])
            };
            let beside = near(at.checked_sub(1)).max(near(Some(at + 1)));
            let class = classes[&functions[*index].container];
            let s = &mut functions[*index].signals;
            s[own::BEST_OF_FILE] = best;
            s[own::CLASS_TEXT] = class;
            s[own::NEIGHBOUR_TEXT] = beside;
        }
        debug_assert!(file
            .functions
            .iter()
            .all(|f| functions[*f].path == file.path));
    }
    // Sums over the report's words mean something next to the best function only.
    for index in [
        own::TEXT,
        own::OWN_TEXT,
        own::TITLE_TEXT,
        own::WINDOW,
        own::RAREST,
        own::NAME_WEIGHT,
        own::NAME_TITLE,
        own::CLASS_WEIGHT,
        own::USES_NAMES,
        own::USES_CODE,
        own::CLASS_TEXT,
        own::NEIGHBOUR_TEXT,
        own::PROSE_TEXT,
        own::PAIRS,
        own::STEM_WEIGHT,
        own::FOLDER_WEIGHT,
        own::BEST_OF_FILE,
        own::WIDE_WINDOW,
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

/// Functions that get a closer look.
const CLOSER: usize = 100;

/// The functions that compete, in file and line order.
pub(crate) struct Verdict {
    pub functions: Vec<Function>,
    pub scores: Vec<f32>,
    /// Indexes of the functions, likeliest first.
    pub order: Vec<usize>,
}

/// Scores every function by itself, then the likeliest ones again after a closer look.
pub(crate) fn ranked(conn: &Connection, ranking: &Ranking, task: &str) -> Result<Verdict> {
    Ok(examined(conn, ranking, task)?.0)
}

/// Indexes and signals of the functions that got a closer look, in the order before it.
pub(crate) type Closer = Vec<(usize, CloserSignals)>;

/// `ranked`, with the signals of the closer look for fitting.
pub(crate) fn examined(
    conn: &Connection,
    ranking: &Ranking,
    task: &str,
) -> Result<(Verdict, Closer)> {
    let clues = Clues::read(task, &ranking.query);
    let functions = candidates(conn, ranking, &clues)?;
    let alone = functions.iter().map(|f| dot(&f.signals, &ALONE));
    let mut scores: Vec<f32> = alone.collect();
    let place = |i: &usize| (&functions[*i].path, functions[*i].first);
    let by = |scores: &[f32], a: &usize, b: &usize| {
        let better = scores[*b].total_cmp(&scores[*a]);
        better.then_with(|| place(a).cmp(&place(b)))
    };
    let mut order: Vec<usize> = (0..functions.len()).collect();
    order.sort_by(|a, b| by(&scores, a, b));
    let leading = &order[..order.len().min(CLOSER)];
    let looked = closer::signals(conn, task, &functions, &scores, leading)?;
    let looked: Closer = leading.iter().copied().zip(looked).collect();
    let after = looked
        .iter()
        .map(|(i, s)| (*i, grown(&functions[*i].signals, s)));
    let after: Vec<(usize, f32)> = after.collect();
    let lowest = after.iter().map(|(_, s)| *s).fold(f32::INFINITY, f32::min);
    if let Some(first) = order.get(CLOSER) {
        // The others keep their order, below those.
        let down = scores[*first] - lowest + 1.0;
        order[CLOSER..].iter().for_each(|i| scores[*i] -= down);
    }
    for (index, score) in after {
        scores[index] = score;
    }
    order.sort_by(|a, b| by(&scores, a, b));
    let verdict = Verdict {
        functions,
        scores,
        order,
    };
    Ok((verdict, looked))
}

fn dot(signals: &[f32], weights: &[f32]) -> f32 {
    signals.iter().zip(weights).map(|(s, w)| s * w).sum()
}

/// The sum of the small decision trees.
fn grown(alone: &FunctionSignals, closer: &CloserSignals) -> f32 {
    let value = |feature: u8| {
        let feature = usize::from(feature);
        match alone.get(feature) {
            Some(value) => *value,
            None => closer[feature - alone.len()],
        }
    };
    let mut sum = 0.0;
    for root in ROOTS {
        let mut at = *root as usize;
        // Every step goes to a later node, so this ends.
        while let Some((feature, limit, low, high)) = NODES.get(at) {
            let next = if value(*feature) <= *limit {
                *low
            } else {
                *high
            };
            match usize::try_from(next) {
                Ok(node) => at = node,
                Err(_) => {
                    sum += LEAVES[!next as usize];
                    break;
                }
            }
        }
    }
    sum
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
    say(s[own::IN_FRAME] >= 0.3, "in the stack trace");
    say(s[own::QUALIFIED] > 0.0, "named with its class");
    say(s[own::NAME_IN_TITLE] > 0.0, "named in the title");
    say(
        s[own::NAME_IN_TITLE] == 0.0 && s[own::NAME_WRITTEN] > 0.0,
        "named in the report",
    );
    say(s[own::CLASS_WRITTEN] > 0.0, "its class is named");
    say(s[own::FILE_POINTED] > 0.0, "the report points at its file");
    say(s[own::PHRASE] >= 0.5, "holds a phrase of the report");
    say(
        s[own::NAME_WRITTEN] == 0.0 && s[own::NAME_PRECISION] >= 0.5 && s[own::NAME_WEIGHT] >= 0.3,
        "its name says what the report says",
    );
    say(s[own::USES_CODE] >= 0.4, "uses names of the report");
    say(s[own::OWN_TEXT] >= 0.6, "among the closest in words");
    say(s[own::FILE_SHARE] >= 0.3, "in the likeliest file");
    if out.is_empty() {
        out.push("shares words with the report".to_owned());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_of_a_tree_leads_on_or_to_a_leaf() {
        assert!(ROOTS.iter().all(|r| usize::from(*r) < NODES.len()));
        for (at, (feature, limit, low, high)) in NODES.iter().enumerate() {
            assert!(usize::from(*feature) < own::ALL.len() + closer::closer::ALL.len());
            assert!(limit.is_finite());
            for next in [*low, *high] {
                match usize::try_from(next) {
                    Ok(node) => assert!(node > at && node < NODES.len()),
                    Err(_) => assert!((!next as usize) < LEAVES.len()),
                }
            }
        }
    }
}
