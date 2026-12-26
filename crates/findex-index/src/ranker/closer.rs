//! A closer look at the functions that lead for a report: which part of the report meets the name
//! and the code of the function, its file and its folders, and what kind of code it is. Only
//! these few are read again, so it costs the same whatever the project's size.

use super::functions::{tokens, Function};
use super::stem;
use crate::context::{code_text, comment_style, Carry};
use crate::{camel_parts, Result};
use rusqlite::{Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};

/// Signals of the closer look, in the order of the weights.
#[allow(clippy::module_inception)]
pub(crate) mod closer {
    crate::ranker::signals! { ALL:
        FIRST_SCORE,
        TITLE_NAME,
        CODE_NAME,
        NAMES_NAME,
        STORY_NAME,
        TITLE_CODE,
        CODE_CODE,
        NAMES_CODE,
        STORY_CODE,
        TITLE_FILE,
        CODE_FILE,
        NAMES_FILE,
        STORY_FILE,
        TITLE_FOLDER,
        CODE_FOLDER,
        NAMES_FOLDER,
        STORY_FOLDER,
        THROWS,
        BRANCHES,
        RETURNS,
        CALLS,
        ASYNC,
        EXPORTED,
        CONSTRUCTOR,
    }
}
pub type CloserSignals = [f32; closer::ALL.len()];

/// Lines in which a word counts once towards how common it is.
const STRETCH: usize = 25;

/// Words that reports, or most code, are full of.
const COMMON: &[&str] = &[
    "the",
    "a",
    "an",
    "is",
    "are",
    "was",
    "were",
    "be",
    "been",
    "of",
    "to",
    "in",
    "on",
    "at",
    "by",
    "for",
    "from",
    "with",
    "and",
    "or",
    "not",
    "no",
    "if",
    "then",
    "else",
    "when",
    "this",
    "that",
    "these",
    "those",
    "it",
    "its",
    "as",
    "i",
    "we",
    "you",
    "my",
    "your",
    "our",
    "can",
    "could",
    "should",
    "would",
    "will",
    "do",
    "does",
    "did",
    "done",
    "have",
    "has",
    "had",
    "but",
    "so",
    "than",
    "there",
    "here",
    "what",
    "which",
    "who",
    "how",
    "why",
    "any",
    "all",
    "some",
    "also",
    "just",
    "only",
    "get",
    "got",
    "one",
    "two",
    "use",
    "used",
    "using",
    "bug",
    "issue",
    "error",
    "expected",
    "actual",
    "behavior",
    "behaviour",
    "describe",
    "steps",
    "reproduce",
    "version",
    "please",
    "see",
    "like",
    "want",
    "need",
    "make",
    "return",
    "self",
    "const",
    "let",
    "var",
    "function",
    "def",
    "class",
    "import",
    "new",
    "true",
    "false",
    "null",
    "none",
    "undefined",
];

/// Its title, its snippets, the names in it, and what happened in the reporter's words.
fn parts(task: &str) -> [String; 4] {
    let mut parts = [const { String::new() }; 4];
    let [title, code, names, story] = &mut parts;
    let (mut fenced, mut comment, mut aside) = (false, false, false);
    for line in task.lines() {
        if comment || line.contains("<!--") {
            comment = !line.contains("-->");
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            code.push_str(line);
            code.push('\n');
            continue;
        }
        let prose: Vec<&str> = line
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>'))
            .filter(|word| !word.contains("://"))
            .collect();
        let prose = prose.join(" ");
        let quoted = prose.split('`').skip(1).step_by(2);
        let written = tokens(&prose).filter(|w| written_as_name(w));
        for name in quoted.chain(written) {
            names.push_str(name);
            names.push(' ');
        }
        if title.is_empty() {
            title.push_str(&prose);
        } else if trimmed.starts_with('#') || trimmed.starts_with("**") {
            // What the reporter wants and what they run says little about where it goes wrong.
            let heading = trimmed.to_lowercase();
            aside = [
                "environ", "version", "system", "info", "config", "depend", "package", "expect",
                "should", "solution", "propos", "suggest", "fix", "cause",
            ]
            .iter()
            .any(|w| heading.contains(w));
        } else if !aside {
            story.push_str(&prose);
            story.push('\n');
        }
    }
    parts
}

/// `openStore`, `open_store`, `OpenStore`: not a word of prose.
fn written_as_name(word: &str) -> bool {
    let inner = word.as_bytes().windows(2);
    let mut inner = inner.map(|w| (w[0], w[1]));
    inner.any(|(a, b)| {
        a.is_ascii_lowercase() && b.is_ascii_uppercase() || a == b'_' && b.is_ascii_lowercase()
    })
}

/// The words of a report by number, and what each is worth in the title, the snippets, the names
/// and the story.
#[derive(Default)]
struct Words {
    numbers: HashMap<String, u16>,
    known: HashMap<String, Vec<u16>>,
    worth: [Vec<f32>; 4],
}

impl Words {
    fn read(task: &str) -> Self {
        let mut words = Self::default();
        for (part, text) in parts(task).iter().enumerate() {
            for word in tokens(text).flat_map(|t| t.split(['_', '$'])) {
                for word in camel_parts(word) {
                    if word.len() < 2 || COMMON.contains(&word.as_str()) {
                        continue;
                    }
                    let next = words.numbers.len().min(usize::from(u16::MAX)) as u16;
                    let number = *words.numbers.entry(stem(&word)).or_insert(next);
                    let counts = &mut words.worth[part];
                    counts.resize(counts.len().max(usize::from(number) + 1), 0.0);
                    counts[usize::from(number)] += 1.0;
                }
            }
        }
        for counts in &mut words.worth {
            counts.resize(words.numbers.len().max(1), 0.0);
            let seen = counts.iter_mut().filter(|c| **c > 0.0);
            seen.for_each(|c| *c = 1.0 + c.ln());
        }
        words
    }

    /// Numbers of the report's words that `text` is made of.
    fn find(&mut self, text: &str, out: &mut Vec<u16>) {
        for token in tokens(text) {
            if !self.known.contains_key(token) {
                let parts = token.split(['_', '$']).flat_map(camel_parts);
                let parts = parts.filter(|p| p.len() > 1);
                let found = parts.filter_map(|p| self.numbers.get(&stem(&p)).copied());
                let found = found.collect();
                self.known.insert(token.to_owned(), found);
            }
            out.extend(&self.known[token]);
        }
    }

    /// A word that occurs again adds less each time.
    fn meet(&self, mut found: Vec<u16>, rare: &[f32], out: &mut [f32]) {
        found.sort_unstable();
        for run in found.chunk_by(|a, b| a == b) {
            let (word, count) = (usize::from(run[0]), run.len() as f32);
            for (out, worth) in out.iter_mut().zip(&self.worth) {
                *out += worth[word] * rare[word] * count / (count + 1.0);
            }
        }
    }
}

pub(super) fn signals(
    conn: &Connection,
    task: &str,
    functions: &[Function],
    scores: &[f32],
    leading: &[usize],
) -> Result<Vec<CloserSignals>> {
    let mut out = vec![[0.0; closer::ALL.len()]; leading.len()];
    let best = leading.first().map_or(0.0, |i| scores[*i]);
    let mut words = Words::read(task);
    let mut texts: Vec<(&str, String)> = Vec::new();
    let mut body = conn.prepare_cached(
        "SELECT d.body FROM docs AS d JOIN files AS f ON f.id = d.rowid WHERE f.path = ?1",
    )?;
    for index in leading {
        let path = functions[*index].path.as_str();
        if texts.iter().all(|(known, _)| *known != path) {
            let text: Option<String> = body.query_row([path], |row| row.get(0)).optional()?;
            texts.push((path, text.unwrap_or_default()));
        }
    }
    let texts: Vec<(&str, Vec<&str>)> = texts
        .iter()
        .map(|(path, text)| (*path, text.lines().collect()))
        .collect();
    // How common a word is in these files, not in the project: they are what is to be told apart.
    let (mut held, mut stretches) = (vec![0.0_f32; words.numbers.len().max(1)], 0.0);
    for stretch in texts.iter().flat_map(|(_, lines)| lines.chunks(STRETCH)) {
        let mut found = Vec::new();
        stretch.iter().for_each(|l| words.find(l, &mut found));
        let found: HashSet<u16> = found.into_iter().collect();
        found
            .iter()
            .for_each(|word| held[usize::from(*word)] += 1.0);
        stretches += 1.0;
    }
    let rare = held
        .iter()
        .map(|held| (1.0 + (stretches - held + 0.5) / (held + 0.5)).ln());
    let rare: Vec<f32> = rare.collect();
    for (path, lines) in &texts {
        let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
        let file = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        let mut place = [0.0; closer::STORY_FOLDER + 1 - closer::TITLE_FILE];
        for (text, out) in [file, folder].into_iter().zip(place.chunks_mut(4)) {
            let mut found = Vec::new();
            words.find(text, &mut found);
            words.meet(found, &rare, out);
        }
        let style = comment_style(path);
        let here = leading.iter().zip(&mut out);
        for (index, s) in here.filter(|(i, _)| functions[**i].path == *path) {
            let f = &functions[*index];
            s[closer::FIRST_SCORE] = scores[*index] - best;
            s[closer::TITLE_FILE..=closer::STORY_FOLDER].copy_from_slice(&place);
            let mut found = Vec::new();
            words.find(&f.name, &mut found);
            words.meet(found, &rare, &mut s[closer::TITLE_NAME..]);
            let mut carry = Carry::default();
            carry.bare = true;
            let mut found = Vec::new();
            let own = lines.get(f.first - 1..f.last.min(lines.len()));
            for line in own.unwrap_or_default() {
                let code = code_text(line, style, &mut carry);
                words.find(&code, &mut found);
                let mut end = 0;
                for token in tokens(&code) {
                    match token {
                        "throw" | "raise" => s[closer::THROWS] += 1.0,
                        "return" => s[closer::RETURNS] += 1.0,
                        "if" | "elif" | "case" | "catch" | "except" | "for" | "while" => {
                            s[closer::BRANCHES] += 1.0;
                        }
                        _ => {}
                    }
                    // `tokens` hands out parts of `code`, in order.
                    end += code[end..].find(token).unwrap_or(0) + token.len();
                    s[closer::CALLS] += f32::from(u8::from(code[end..].starts_with('(')));
                }
                let choices = ["&&", "||", "??"].iter().map(|c| code.matches(c).count());
                s[closer::BRANCHES] += choices.sum::<usize>() as f32;
            }
            words.meet(found, &rare, &mut s[closer::TITLE_CODE..]);
            s[closer::CALLS] = s[closer::CALLS].ln_1p();
            let head = lines.get(f.first - 1).map_or("", |l| l.trim_start());
            let flag = |on: bool| f32::from(u8::from(on));
            s[closer::ASYNC] = flag(tokens(head).any(|t| t == "async"));
            s[closer::EXPORTED] = flag(head.starts_with("export"));
            s[closer::CONSTRUCTOR] = flag(matches!(f.name.as_str(), "constructor" | "__init__"));
        }
    }
    for index in closer::TITLE_NAME..=closer::STORY_FOLDER {
        let best = out.iter().map(|s| s[index]).fold(0.0, f32::max);
        if best > 0.0 {
            out.iter_mut().for_each(|s| s[index] /= best);
        }
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::ranker::functions;

    #[test]
    fn parts_of_the_report_meet_parts_of_the_function_and_comments_are_no_code() {
        let root = tempfile::tempdir().expect("root");
        let place = tempfile::tempdir().expect("place");
        std::fs::create_dir(root.path().join("payments")).expect("dir");
        std::fs::write(
            root.path().join("payments/refund.ts"),
            "export async function roundAmount(value: number) {\n  // throw if return\n  if (value < 0 || !value) throw new Error('negative');\n  const cut = () => { return trim(value); };\n  return cut();\n}\n\nfunction other() {\n  return 1;\n}\n",
        )
        .expect("write");
        let database = place.path().join("index.sqlite3");
        crate::synchronize_into(root.path(), &database).expect("index");
        let conn = crate::connect(&database).expect("connect");
        let report = "Amount is rounded wrongly for refunds\n\nPayments of customers come out one cent short.";
        let ranking = crate::ranker::rank_report(&conn, report).expect("rank");
        let (verdict, looked) = functions::examined(&conn, &ranking, report).expect("examined");
        let of = |name: &str| {
            let found = looked
                .iter()
                .find(|(i, _)| verdict.functions[*i].name == name);
            found.expect("looked at").1
        };
        let (round, other) = (of("roundAmount"), of("other"));
        assert_eq!(round[closer::TITLE_NAME], 1.0);
        assert_eq!(other[closer::TITLE_NAME], 0.0);
        assert_eq!(round[closer::THROWS], 1.0);
        assert_eq!(round[closer::RETURNS], 2.0);
        assert_eq!(round[closer::BRANCHES], 2.0);
        assert_eq!((round[closer::ASYNC], round[closer::EXPORTED]), (1.0, 1.0));
        assert_eq!((other[closer::ASYNC], other[closer::EXPORTED]), (0.0, 0.0));
        // The folder is named in the story and the file in the title, for both functions.
        assert!(round[closer::STORY_FOLDER] > 0.0 && round[closer::TITLE_FOLDER] == 0.0);
        assert!(round[closer::TITLE_FILE] > 0.0);
        assert!(looked.iter().all(|(_, s)| s.iter().all(|v| v.is_finite())));
    }

    #[test]
    fn functions_without_a_closer_look_stay_below_in_their_order() {
        let root = tempfile::tempdir().expect("root");
        let place = tempfile::tempdir().expect("place");
        let mut body = String::new();
        for i in 0..130 {
            let used = "store = settings\n    ".repeat(i % 9);
            body.push_str(&format!(
                "def step_{i}(settings):\n    {used}return {i}\n\n"
            ));
        }
        std::fs::write(root.path().join("steps.py"), body).expect("write");
        let database = place.path().join("index.sqlite3");
        crate::synchronize_into(root.path(), &database).expect("index");
        let conn = crate::connect(&database).expect("connect");
        let report = "The settings of a store are lost when a step runs";
        let ranking = crate::ranker::rank_report(&conn, report).expect("rank");
        let (verdict, looked) = functions::examined(&conn, &ranking, report).expect("examined");
        assert_eq!((verdict.order.len(), looked.len()), (130, 100));
        let looked: Vec<usize> = looked.iter().map(|(i, _)| *i).collect();
        assert!(verdict.order[..100].iter().all(|i| looked.contains(i)));
        let scores: Vec<f32> = verdict.order.iter().map(|i| verdict.scores[*i]).collect();
        assert!(scores.windows(2).all(|w| w[0] >= w[1]));
        assert!(scores[99] > scores[100]);
    }
}
