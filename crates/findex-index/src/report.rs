//! What a problem report says about the program: its words, the names it writes as code, and
//! the files its stack traces, module paths and links point at.
//!
//! A report is a document, not a question. Its first words are a title, most of the rest is a
//! story, and the strongest hints are small: one frame of a trace, one dotted module path.

use std::collections::HashMap;

/// Shorter texts are questions; the ranker reads those word by word.
const MIN_WORDS: usize = 40;
const TITLE: f32 = 2.0;
const PROSE: f32 = 1.0;
/// Snippets show how the reporter calls the program and repeat a lot.
const SNIPPET: f32 = 0.5;

/// A file the report points at, as lower-case path components without an extension.
#[derive(Debug, PartialEq)]
pub(crate) struct Place {
    pub components: Vec<String>,
    /// Position from the innermost frame of a trace, `None` outside a trace.
    pub frame: Option<usize>,
    /// The line it names there, in the reporter's version of the file.
    pub line: Option<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct Report {
    pub title: String,
    /// The report without markup, links and version tables.
    pub prose: String,
    /// Every word as written, with its accumulated weight, in order of appearance.
    pub words: Vec<(String, f32)>,
    /// Names written as code, with their accumulated weight.
    pub names: Vec<(String, f32)>,
    pub places: Vec<Place>,
}

struct Tally {
    order: Vec<(String, f32)>,
    seen: HashMap<String, usize>,
}

impl Tally {
    fn new() -> Self {
        Self {
            order: Vec::new(),
            seen: HashMap::new(),
        }
    }

    fn add(&mut self, word: &str, weight: f32) {
        if let Some(index) = self.seen.get(word) {
            self.order[*index].1 += weight;
        } else {
            self.seen.insert(word.to_owned(), self.order.len());
            self.order.push((word.to_owned(), weight));
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `parse_url`, `parseUrl`, `ParseURL`, `MAX_SIZE`; not `Word`, `HTTP` or `42`.
fn written_as_code(token: &str) -> bool {
    let letters = token.chars().any(char::is_alphabetic);
    let step = token
        .chars()
        .zip(token.chars().skip(1))
        .any(|(a, b)| a.is_lowercase() && b.is_uppercase());
    letters && (step || token.trim_matches('_').contains('_'))
}

/// Digits, hashes and addresses name nothing in the source.
fn is_noise(token: &str) -> bool {
    let digits = token.chars().filter(char::is_ascii_digit).count();
    token.len() < 2
        || digits == token.len()
        || token.starts_with("0x")
        || (token.len() >= 7 && digits > 0 && token.chars().all(|c| c.is_ascii_hexdigit()))
}

/// A path with a source extension, as components without that extension.
fn source_path(token: &str) -> Option<Vec<String>> {
    let token = token.replace('\\', "/");
    let mut token = token.as_str();
    // `path:line[:column]`
    while let Some((path, number)) = token.rsplit_once(':') {
        if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
            break;
        }
        token = path;
    }
    let token = token.split(['#', '?']).next().unwrap_or(token);
    if !crate::context::is_code_path(token) {
        return None;
    }
    let (stem, _) = token.rsplit_once('.')?;
    components(stem.split('/'))
}

/// The line a location names: `file.rs:12`, `file.rs#L12`, `File "file.py", line 12`.
fn named_line(token: &str, text: &str) -> Option<usize> {
    let number = |rest: &str| -> Option<usize> {
        let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
        digits.parse().ok().filter(|line| *line > 0)
    };
    let (_, name) = token.rsplit_once(['/', '\\']).unwrap_or(("", token));
    let marked = |mark: &str| name.split_once(mark).and_then(|(_, rest)| number(rest));
    marked("#L")
        .or_else(|| marked(":"))
        .or_else(|| text.split_once("line ").and_then(|(_, rest)| number(rest)))
}

fn components<'a>(parts: impl Iterator<Item = &'a str>) -> Option<Vec<String>> {
    let parts: Vec<String> = parts
        .filter(|part| !matches!(*part, "" | "." | ".."))
        .map(str::to_lowercase)
        .collect();
    (!parts.is_empty()).then_some(parts)
}

/// `django.db.migrations.Autodetector`: a module path, which may end in a name.
fn module_path(token: &str) -> Option<Vec<String>> {
    let parts: Vec<&str> = token.split("::").flat_map(|part| part.split('.')).collect();
    let named = |part: &str| {
        part.starts_with(|c: char| c.is_alphabetic() || c == '_') && part.chars().all(is_word)
    };
    if parts.len() < 2 || !parts.iter().all(|part| named(part)) {
        return None;
    }
    components(parts.into_iter())
}

/// Lines that belong to a stack trace name a file and a line of it.
pub(crate) fn is_frame(line: &str) -> bool {
    let line = line.trim_start();
    let numbered = |separator: &str| {
        line.split(separator)
            .skip(1)
            .any(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    };
    // Log collectors write their own prefix before a frame.
    line.contains("File \"") && line.contains("\", line ")
        || line.starts_with("at ") && numbered(":")
        || line.starts_with('#') && numbered("(")
        || line.starts_with("from ") && numbered(":")
}

/// A pasted report has several lines or goes on for long; one short paragraph may still ask for
/// the callers or tests of a name.
pub(crate) fn is_pasted(task: &str) -> bool {
    let words = task.split_whitespace().count();
    words >= 2 * MIN_WORDS || words >= MIN_WORDS && task.trim().lines().count() > 1
}

/// The report in `task`, or `None` when it is a question or a lookup.
pub(crate) fn read(task: &str) -> Option<Report> {
    (task.split_whitespace().count() >= MIN_WORDS).then(|| parse(task))
}

/// Reads a text that is known to be a report, however short.
pub(crate) fn parse(task: &str) -> Report {
    let mut report = Report::default();
    let (mut words, mut names) = (Tally::new(), Tally::new());
    let (mut fenced, mut comment) = (false, false);
    let mut frames: Vec<Place> = Vec::new();
    let mut frames_innermost_last = false;
    for line in task.lines() {
        // Issue forms explain themselves in comments nobody sees.
        if line.contains("<!--") || comment {
            comment = !line.contains("-->");
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        let snippet = fenced || line.starts_with("    ") || line.starts_with('\t');
        let weight = if report.title.is_empty() {
            report.title = trimmed.trim_start_matches(['#', ' ']).to_owned();
            TITLE
        } else if snippet {
            SNIPPET
        } else {
            PROSE
        };
        let frame = is_frame(line);
        frames_innermost_last |= line.contains("most recent call last");
        for token in line.split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\''
                        | '`'
                        | '('
                        | ')'
                        | '<'
                        | '>'
                        | ','
                        | ';'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '='
                        | '|'
                        | '*'
                )
        }) {
            let token = token.trim_matches(['.', ':', '!', '?', '/']);
            let linked = token.contains("://");
            if let Some(components) = source_path(token) {
                let line = named_line(token, if frame { line } else { "" });
                let places = if frame {
                    &mut frames
                } else {
                    &mut report.places
                };
                places.push(Place {
                    components,
                    frame: frame.then_some(0),
                    line,
                });
                if linked || frame {
                    continue;
                }
            } else if linked {
                continue;
            } else if let Some(components) = module_path(token) {
                report.places.push(Place {
                    components,
                    frame: None,
                    line: None,
                });
            }
            for word in token.split(|c| !is_word(c)).filter(|word| !is_noise(word)) {
                words.add(word, weight);
                // A frame names the function it was in: `line 12, in save`, `at Store.save (`.
                if written_as_code(word) || frame && !matches!(word, "File" | "line" | "in" | "at")
                {
                    names.add(word, weight);
                }
            }
        }
        // Names called or quoted as code, whatever their shape: `run()`, `flush`.
        for (index, part) in line.split('`').enumerate() {
            let part = part.trim().trim_end_matches("()");
            if index % 2 == 1 && !part.is_empty() && !part.contains(char::is_whitespace) {
                let name = part.rsplit(['.', ':']).next().unwrap_or(part);
                if name.chars().all(is_word) && !is_noise(name) && !written_as_code(name) {
                    names.add(name, weight);
                }
            }
        }
        if !snippet {
            report.prose.push_str(trimmed);
            report.prose.push('\n');
        }
    }
    if frames_innermost_last {
        frames.reverse();
    }
    for (index, place) in frames.iter_mut().enumerate() {
        place.frame = Some(index);
    }
    report.places.extend(frames);
    report.words = words.order;
    report.names = names.order;
    report
}

/// How strongly a report points at a file, by naming it or by a trace that runs through it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Pointed {
    pub share: f32,
    /// Lines it names there, strongest first; the reporter's version may differ.
    pub lines: Vec<usize>,
}

/// Longest ending shared by two component lists.
fn shared(a: &[String], b: &[String]) -> usize {
    let pairs = a.iter().rev().zip(b.iter().rev());
    pairs.take_while(|(a, b)| a == b).count()
}

/// The project files the report points at. A location that fits many files says little of each.
pub(crate) fn pointed_at(places: &[Place], files: &[(i64, String)]) -> HashMap<i64, Pointed> {
    let mut by_name: HashMap<String, Vec<(i64, Vec<String>)>> = HashMap::new();
    if places.is_empty() {
        return HashMap::new();
    }
    for (id, path) in files
        .iter()
        .filter(|(_, path)| crate::context::is_code_path(path))
    {
        let stem = path
            .rsplit_once('.')
            .map_or(path.as_str(), |(stem, _)| stem);
        // A package is imported by the name of its directory.
        let stem = stem.strip_suffix("/__init__").unwrap_or(stem);
        if let Some(parts) = components(stem.split('/')) {
            if let Some(name) = parts.last() {
                by_name.entry(name.clone()).or_default().push((*id, parts));
            }
        }
    }
    let find = |components: &[String]| -> (usize, Vec<i64>) {
        let same = components.last().and_then(|name| by_name.get(name));
        let same = same.map_or(&[][..], Vec::as_slice);
        let ends = same
            .iter()
            .map(|(id, parts)| (shared(parts, components), parts.len(), *id));
        let ends: Vec<_> = ends
            .filter(|(ending, length, _)| {
                *ending > 1 || components.len() == 1 || *ending == *length
            })
            .collect();
        let best = ends.iter().map(|(ending, ..)| *ending).max().unwrap_or(0);
        let ids = ends.iter().filter(|(ending, ..)| *ending == best);
        (best, ids.map(|(.., id)| *id).collect())
    };
    let mut pointed: HashMap<i64, Pointed> = HashMap::new();
    let mut depth = 0;
    for place in places {
        let mut components = place.components.as_slice();
        let (mut ending, mut ids) = find(components);
        // `package.module.Class.method`: the file is what comes before the names.
        while place.frame.is_none() && ids.is_empty() && components.len() > 2 {
            components = &components[..components.len() - 1];
            (ending, ids) = find(components);
        }
        if ids.is_empty() {
            continue;
        }
        let share = if ending > 1 { 1.0 } else { 0.6 } / ids.len() as f32;
        let near = if place.frame.is_some() {
            depth += 1;
            0.8_f32.powi(depth - 1)
        } else {
            1.0
        };
        for id in ids {
            let known = pointed.entry(id).or_default();
            known.share = known.share.max(share * near);
            known.lines.extend(place.line);
        }
    }
    pointed
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    const FILLER: &str = "It happens every time on a clean checkout and the documentation does not mention any limit so I expected the call to finish and return the same value that the previous release returned for this input before the upgrade last week.";

    fn files(paths: &[&str]) -> Vec<(i64, String)> {
        (1..)
            .zip(paths.iter().map(|path| (*path).to_owned()))
            .collect()
    }

    fn pointed(task: &str, paths: &[&str]) -> Vec<(String, Pointed)> {
        let files = files(paths);
        let report = read(&format!("{task}\n\n{FILLER}")).expect("a report");
        let found = pointed_at(&report.places, &files);
        let hit = |(id, path): &(i64, String)| Some((path.clone(), found.get(id)?.clone()));
        files.iter().filter_map(hit).collect()
    }

    #[test]
    fn a_question_is_no_report() {
        assert!(
            read("Find the code responsible for session cookies. I need to modify it.").is_none()
        );
    }

    #[test]
    fn the_innermost_project_frame_of_a_trace_counts_most() {
        let trace = "Crash on save\nTraceback (most recent call last):\n  File \"/usr/lib/python3/site-packages/app/web/views.py\", line 10, in save\n  File \"/usr/lib/python3/site-packages/app/db/store.py\", line 20, in put\n  File \"/usr/lib/python3/json/encoder.py\", line 5, in encode";
        let found = pointed(
            trace,
            &[
                "app/web/views.py",
                "app/db/store.py",
                "app/io/encoder.py",
                "app/other.py",
            ],
        );
        let traced: Vec<_> = found
            .iter()
            .map(|(path, p)| (path.as_str(), p.share))
            .collect();
        assert_eq!(
            traced,
            [("app/web/views.py", 0.8), ("app/db/store.py", 1.0)]
        );
        assert_eq!(found[1].1.lines, [20]);
    }

    #[test]
    fn module_paths_and_links_name_files() {
        let text = "`app.db.store.Store.put` is slow\nSee https://github.com/o/app/blob/main/app/web/views.py#L10-L20 for the caller.";
        let found = pointed(
            text,
            &["app/db/store.py", "app/web/views.py", "lib/store.py"],
        );
        let named: Vec<_> = found
            .iter()
            .map(|(path, p)| (path.as_str(), p.share))
            .collect();
        assert_eq!(named, [("app/db/store.py", 1.0), ("app/web/views.py", 1.0)]);
        assert_eq!(found[1].1.lines, [10]);
    }

    #[test]
    fn a_name_shared_by_many_files_is_weak_evidence() {
        let found = pointed("utils.py fails", &["a/utils.py", "b/utils.py", "c/main.py"]);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|(_, p)| (p.share - 0.3).abs() < 1e-6));
    }

    #[test]
    fn titles_outweigh_snippets_and_noise_is_dropped() {
        let text = "Cookie jar loses domain\n<!-- cookie cookie -->\n```\njar.set_cookie(0xdeadbeef, 12345)\n```\nThe jar";
        let report = read(&format!("{text}\n{FILLER}")).expect("a report");
        let weight = |word: &str| {
            report
                .words
                .iter()
                .find(|(w, _)| w == word)
                .map(|(_, w)| *w)
        };
        assert_eq!(report.title, "Cookie jar loses domain");
        assert_eq!(weight("Cookie"), Some(TITLE));
        assert_eq!(weight("jar"), Some(TITLE + SNIPPET + PROSE));
        assert_eq!(weight("12345"), None);
        assert_eq!(report.names, [("set_cookie".to_owned(), SNIPPET)]);
    }
}
