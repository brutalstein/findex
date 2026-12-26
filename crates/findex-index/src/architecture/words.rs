//! What the project's own documents say about its folders and files. Quoted with the line, never taken as fact.

use std::collections::{BTreeMap, BTreeSet};

use findex_semantics::project::join;
use rusqlite::Connection;

use super::graph::{body, Graph};

const MAX_WORDS: usize = 160;
const MAX_DOCUMENTS: usize = 400;

/// A sentence about a place, and where it is written.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Statement {
    pub text: String,
    pub path: String,
    pub line: u32,
}

#[derive(Debug, Default)]
pub(super) struct Words {
    /// Folder or file, to what documents say of it, the best source first.
    pub about: BTreeMap<String, Vec<Statement>>,
    /// Decision records: title and place.
    pub decisions: Vec<Statement>,
}

fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    // `[words](link)` keeps its words.
    while let Some((before, after)) = rest.split_once('[') {
        out.push_str(before);
        match after
            .split_once("](")
            .and_then(|(t, r)| Some((t, r.split_once(')')?.1)))
        {
            Some((words, tail)) => {
                out.push_str(words);
                rest = tail;
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    let out = out.replace("**", "").replace('`', "");
    let out = out
        .trim()
        .trim_start_matches(|c: char| !c.is_alphanumeric() && c != '(')
        .trim();
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let out = findex_core::redact_secrets(&out).into_owned();
    match out.char_indices().nth(MAX_WORDS) {
        Some((cut, _)) => format!("{}…", out[..cut].trim_end()),
        None => out,
    }
}

fn says_something(text: &str) -> bool {
    text.split_whitespace()
        .filter(|w| w.chars().any(char::is_alphabetic))
        .count()
        >= 3
}

/// The first prose of a README or of the comment that opens a file.
pub(super) fn opening(path: &str, text: &str) -> Option<Statement> {
    let markdown = path.to_ascii_lowercase().ends_with(".md");
    let (mut fence, mut comment) = (false, false);
    for (at, line) in text
        .lines()
        .enumerate()
        .take(if markdown { 60 } else { 25 })
    {
        let line = line.trim();
        let said = if markdown {
            fence ^= line.starts_with("```");
            let markup = [
                "#", "<", "!", "|", "[!", "[", "```", "---", "===", ">", "- ", "* ", "1.",
            ];
            (!fence && !markup.iter().any(|m| line.starts_with(m))).then_some(line)
        } else if path.ends_with(".rs") {
            line.strip_prefix("//!")
        } else if path.ends_with(".py") {
            let opened = line
                .strip_prefix("\"\"\"")
                .or_else(|| line.strip_prefix("r\"\"\""));
            let inside = comment;
            comment |= opened.is_some();
            if inside && line.starts_with("\"\"\"") {
                return None;
            }
            match (opened, inside) {
                (None, false) if !line.is_empty() && !line.starts_with('#') => return None,
                (found, true) => found.or(Some(line)),
                (found, false) => found,
            }
        } else {
            let opened = line.strip_prefix("/**");
            let inside = comment;
            comment = (comment || opened.is_some()) && !line.contains("*/");
            let plain = !line.is_empty()
                && !line.starts_with("//")
                && !line.starts_with("/*")
                && !line.starts_with(['\'', '"']);
            if plain && !inside {
                return None;
            }
            opened.or_else(|| inside.then(|| line.trim_start_matches('*')))
        };
        let Some(said) = said else { continue };
        let words = clean(said.trim_end_matches("*/").trim_end_matches("\"\"\""));
        let license = [
            "copyright",
            "license",
            "@ts-",
            "eslint",
            "spdx",
            "generated",
        ];
        if says_something(&words)
            && !words.starts_with('@')
            && !license.iter().any(|w| words.to_lowercase().contains(w))
        {
            return Some(Statement {
                text: words,
                path: path.to_owned(),
                line: at as u32 + 1,
            });
        }
    }
    None
}

fn is_guide(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let named = [
        "readme",
        "architecture",
        "agents.",
        "claude.",
        "contributing",
        "development",
        "structure",
        "design",
        "overview",
        "hacking",
    ];
    (lower.ends_with(".md") || lower.ends_with(".mdx") || lower.ends_with(".rst"))
        && !lower.contains("node_modules/")
        && named.iter().any(|n| {
            name.starts_with(n)
                || lower.contains("/docs/") && name.contains(n)
                || lower.starts_with("docs/") && name.contains(n)
        })
}

fn is_decision(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let dir = lower.rsplit_once('/').map_or("", |(dir, _)| dir);
    let kept = ["adr", "adrs", "decisions", "rfc", "rfcs"];
    lower.ends_with(".md")
        && dir.split('/').any(|part| kept.contains(&part))
        && !lower.ends_with("readme.md")
        && !lower.contains("template")
}

/// Paths of folders and files that a line names: in back quotes, as a link, or in a drawn tree.
fn named<'a>(line: &'a str) -> Vec<&'a str> {
    let mut out: Vec<&'a str> = line.split('`').skip(1).step_by(2).collect();
    out.extend(
        line.split("](")
            .skip(1)
            .filter_map(|rest| rest.split([')', '#']).next()),
    );
    out
}

impl Words {
    pub fn read(conn: &Connection, graph: &Graph, folders: &BTreeSet<&str>) -> crate::Result<Self> {
        let mut words = Words::default();
        let mut stmt = conn.prepare("SELECT path FROM files WHERE path LIKE '%.md' OR path LIKE '%.mdx' OR path LIKE '%.rst' ORDER BY length(path) - length(replace(path, '/', '')), path")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let paths = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        let files: BTreeSet<&str> = graph.files.iter().map(String::as_str).collect();
        let place = |base: &str, written: &str| -> Option<String> {
            let written = written
                .trim()
                .trim_start_matches("./")
                .trim_end_matches(['/', '*'])
                .trim_end_matches('/');
            if written.is_empty()
                || written.contains([' ', '(', ':'])
                || written.starts_with(['/', '@', '-'])
            {
                return None;
            }
            let near = [join(base, written), join("", written)];
            near.into_iter().flatten().find(|p| {
                !p.is_empty() && (folders.contains(p.as_str()) || files.contains(p.as_str()))
            })
        };
        for path in paths
            .iter()
            .filter(|p| is_guide(p) || is_decision(p))
            .take(MAX_DOCUMENTS)
        {
            let Some(text) = body(conn, path) else {
                continue;
            };
            if is_decision(path) {
                let title = text.lines().enumerate().find(|(_, l)| l.starts_with("# "));
                if let Some((at, line)) = title {
                    words.decisions.push(Statement {
                        text: clean(&line[2..]),
                        path: path.clone(),
                        line: at as u32 + 1,
                    });
                }
                continue;
            }
            let base = path.rsplit_once('/').map_or("", |(dir, _)| dir);
            // Folders of a drawn tree, by depth.
            let mut above: Vec<(usize, String)> = Vec::new();
            for (at, line) in text.lines().enumerate().take(4_000) {
                let line_number = at as u32 + 1;
                let drawn = line.find("── ").or_else(|| {
                    line.find("-- ")
                        .filter(|_| line.contains("|--") || line.contains("`--"))
                });
                if let Some(branch) = drawn {
                    let depth = line[..branch].chars().count();
                    above.retain(|(d, _)| *d < depth);
                    let rest = line[branch..].trim_start_matches(['─', '-', ' ']);
                    let (name, said) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                    let parent = above.last().map_or("", |(_, dir)| dir.as_str());
                    let whole = join(parent, name.trim_end_matches('/')).unwrap_or_default();
                    if let Some(found) = place(base, &whole) {
                        words.add(found, said, path, line_number);
                    }
                    above.push((depth, whole));
                    continue;
                }
                let found: Vec<(String, &str)> = named(line)
                    .into_iter()
                    .filter_map(|w| Some((place(base, w)?, w)))
                    .collect();
                let mut distinct: Vec<&String> = found.iter().map(|(p, _)| p).collect();
                distinct.dedup();
                // A line that lists several places describes none of them.
                if let ([_], Some((target, written))) = (distinct.as_slice(), found.first()) {
                    let after = line.split_once(*written).map_or("", |(_, rest)| rest);
                    let after = after.trim_start_matches([
                        '`', ')', ']', '/', '*', ':', '|', '-', '–', '—', ' ',
                    ]);
                    let said = if says_something(&clean(after)) {
                        after
                    } else {
                        line
                    };
                    words.add(target.clone(), said, path, line_number);
                }
            }
        }
        Ok(words)
    }

    fn add(&mut self, place: String, said: &str, path: &str, line: u32) {
        let text = clean(
            said.trim_end_matches('|')
                .split(" | ")
                .next()
                .unwrap_or(said),
        );
        let known = self.about.entry(place).or_default();
        if says_something(&text) && known.len() < 4 {
            known.push(Statement {
                text,
                path: path.to_owned(),
                line,
            });
        }
    }
}
