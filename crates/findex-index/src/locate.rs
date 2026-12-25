//! Which functions a problem report most likely wants changed, and what speaks for each.
//!
//! The order comes from `ranker::functions`. This module checks the sources, words the reasons
//! and adds how the leading functions use each other, from the static analysis of
//! `findex-semantics`. A suspect is a place to look at first, not a proven cause.

use crate::ranker::links::{Links, Use};
use crate::ranker::{self, functions};
use crate::{live_source, Result};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

const MAX_RELATIONS: usize = 4;

/// How a suspect uses, or is used by, another one of the list.
#[derive(Debug, Clone, Serialize)]
pub struct Relation {
    /// calls | called by | refers to | referred to by | overrides | overridden by
    pub relation: &'static str,
    /// Place of the other suspect in the list, from 1, and its name.
    pub rank: usize,
    pub name: String,
    /// Where the use is written.
    pub line: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Suspect {
    pub path: String,
    /// With the class or function around it: `Store.load`.
    pub name: String,
    pub kind: String,
    pub start_line: usize,
    pub end_line: usize,
    /// Ranking score, 0 for the first and lower for the others. Not a probability.
    pub score: f32,
    /// What in the report points here.
    pub reasons: Vec<String>,
    /// Bound by static analysis of the source, not by name.
    pub relations: Vec<Relation>,
    /// What stays open: namesakes the report may mean, calls that may land elsewhere.
    pub uncertain: Vec<String>,
    /// BLAKE3 digest of the file when it was read.
    pub digest: String,
}

#[derive(Debug, Serialize)]
pub struct Located {
    pub functions: Vec<Suspect>,
    pub functions_considered: usize,
    pub files_considered: usize,
    pub stale_results_discarded: usize,
    pub scope: &'static str,
}

pub(crate) const SCOPE: &str = "functions and methods of admitted indexed files, ranked by the report's words, names and trace; BLAKE3 verified when read; suspects to inspect first, not a confirmed cause; scores order them and are not probabilities";

/// Reconciles the project, then ranks its functions for a report.
pub fn locate(project: &Path, report: &str, limit: usize) -> Result<Located> {
    crate::synchronize(project)?;
    let database = findex_core::storage_dir(project)?.join("index.sqlite3");
    let conn = crate::connect(&database)?;
    let ranking = ranker::rank_report(&conn, report)?;
    located(project, &database, &conn, &ranking, report, limit)
}

pub(crate) fn located(
    project: &Path,
    database: &Path,
    conn: &Connection,
    ranking: &ranker::Ranking,
    report: &str,
    limit: usize,
) -> Result<Located> {
    let root = project.canonicalize()?;
    let verdict = functions::ranked(&root, database, conn, ranking, report)?;
    let best = verdict.order.first().map_or(0.0, |i| verdict.scores[*i]);
    let mut files: Vec<&str> = verdict.functions.iter().map(|f| f.path.as_str()).collect();
    files.sort_unstable();
    files.dedup();
    let mut out = Located {
        functions_considered: verdict.functions.len(),
        files_considered: files.len(),
        functions: Vec::new(),
        stale_results_discarded: 0,
        scope: SCOPE,
    };
    let mut live: HashMap<&str, bool> = HashMap::new();
    let mut shown: HashMap<usize, usize> = HashMap::new();
    for index in &verdict.order {
        let (function, score) = (&verdict.functions[*index], verdict.scores[*index]);
        if out.functions.len() >= limit {
            break;
        }
        let digest = &function.hash;
        let live = live
            .entry(&function.path)
            .or_insert_with(|| live_source(&root, &function.path, digest).is_some());
        if !*live {
            out.stale_results_discarded += 1;
            continue;
        }
        shown.insert(*index, out.functions.len());
        let mut uncertain = Vec::new();
        if function.signals[functions::own::NAME_WRITTEN] > 0.0
            && function.signals[functions::own::NAMESAKES] > 0.0
        {
            let same = function.signals[functions::own::NAMESAKES].exp().round() as usize - 1;
            uncertain.push(format!(
                "the report names `{}`, which {same} other function{} also called",
                function.name,
                if same == 1 { " is" } else { "s are" }
            ));
        }
        out.functions.push(Suspect {
            path: function.path.clone(),
            name: match &function.container {
                Some(container) => format!("{container}.{}", function.name),
                None => function.name.clone(),
            },
            kind: function.kind.clone(),
            start_line: function.first,
            end_line: function.last,
            score: ((score - best) * 1000.0).round() / 1000.0,
            reasons: functions::reasons(function),
            relations: Vec::new(),
            uncertain,
            digest: digest.clone(),
        });
    }
    relate(&verdict.links, &shown, &mut out.functions);
    Ok(out)
}

/// Notes which suspects call, name or replace each other. `shown` maps functions to places.
fn relate(links: &Links, shown: &HashMap<usize, usize>, suspects: &mut [Suspect]) {
    type Verbs = (&'static str, &'static str, u32);
    let mut found: BTreeMap<(usize, usize), Verbs> = BTreeMap::new();
    for edge in &links.edges {
        let (Some(from), Some(to)) = (shown.get(&edge.from), shown.get(&edge.to)) else {
            continue;
        };
        let (does, done) = match edge.kind {
            Use::Call => ("calls", "called by"),
            Use::Reference => ("refers to", "referred to by"),
            Use::Override => ("overrides", "overridden by"),
            Use::Type => continue,
        };
        let said = found.entry((*from, *to)).or_insert((does, done, edge.line));
        if edge.kind == Use::Call {
            *said = (does, done, edge.line);
        }
    }
    let names: Vec<String> = suspects.iter().map(|s| s.name.clone()).collect();
    for ((from, to), (does, done, line)) in found {
        for (one, other, relation) in [(from, to, does), (to, from, done)] {
            let relations = &mut suspects[one].relations;
            if relations.len() < MAX_RELATIONS {
                relations.push(Relation {
                    relation,
                    rank: other + 1,
                    name: names[other].clone(),
                    line,
                });
            }
        }
    }
    let last = |name: &str| name.rsplit('.').next().unwrap_or(name).to_owned();
    let known: HashSet<String> = names.iter().map(|n| last(n)).collect();
    let mut open: BTreeMap<usize, usize> = BTreeMap::new();
    for (from, name) in &links.open {
        if let Some(from) = shown.get(from).filter(|_| known.contains(name)) {
            *open.entry(*from).or_default() += 1;
        }
    }
    for (index, count) in open {
        suspects[index].uncertain.push(format!(
            "{count} call{} in it by the name of a suspect could not be resolved",
            if count == 1 { "" } else { "s" }
        ));
    }
}

impl Located {
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = format!(
            "suspect functions, likeliest first; scope: {}\n",
            self.scope
        );
        for (index, suspect) in self.functions.iter().enumerate() {
            out.push_str(&suspect.line(index + 1, false));
        }
        out.push_str(&format!(
            "considered {} functions of {} files; {} stale results discarded\n",
            self.functions_considered, self.files_considered, self.stale_results_discarded
        ));
        out
    }
}

impl Suspect {
    /// One line; `brief` keeps the strongest reasons and one relation.
    pub(crate) fn line(&self, place: usize, brief: bool) -> String {
        let mut out = format!(
            "{place}. {}:{}-{} {}",
            self.path, self.start_line, self.end_line, self.name
        );
        let relations = self.relations.iter();
        let relations = relations.map(|r| format!("{} #{} {}", r.relation, r.rank, r.name));
        let all: [(Vec<String>, usize); 3] = [
            (self.reasons.clone(), 2),
            (relations.collect(), 1),
            (self.uncertain.clone(), 1),
        ];
        let more = all.into_iter().flat_map(|(list, few)| {
            let most = if brief { few } else { list.len() };
            list.into_iter().take(most)
        });
        let more: Vec<String> = more.collect();
        if !more.is_empty() {
            out.push_str(" - ");
            out.push_str(&more.join("; "));
        }
        out.push('\n');
        out
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::{context_in_db, synchronize_into};
    use std::fs;

    const REPORT: &str = "Loading a store from a missing file crashes\n\nWhen the settings file does not exist, `open_store` raises instead of falling back to the defaults.\n\n```\nTraceback (most recent call last):\n  File \"app/cli.py\", line 4, in main\n    open_store(path)\n  File \"app/store.py\", line 9, in open_store\n    return Store(read_settings(path))\nFileNotFoundError: settings.json\n```\n\nI expected an empty store with the default settings, as the documentation says.";

    fn project() -> tempfile::TempDir {
        let root = tempfile::tempdir().expect("root");
        let files = [
            ("app/store.py", "class Store:\n    def __init__(self, settings):\n        self.settings = settings\n\n    def close(self):\n        self.settings = None\n\ndef open_store(path):\n    return Store(read_settings(path))\n\n@cached\ndef read_settings(path):\n    with open(path) as file:\n        return parse(file.read())\n\ndef parse(text):\n    return dict(line.split('=') for line in text.splitlines())\n"),
            ("app/cli.py", "from app.store import open_store\n\ndef main(path):\n    open_store(path)\n"),
            ("app/paint.py", "def blend(a, b):\n    return a + b\n"),
            ("tests/test_store.py", "from app.store import open_store\n\ndef test_open_store_missing_file():\n    open_store('settings.json')\n"),
            ("private/notes.py", "def open_store(settings):\n    return 'missing file settings'\n"),
            (".gitignore", "private/\n"),
        ];
        for (path, text) in files {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().expect("parent")).expect("dir");
            fs::write(path, text).expect("write");
        }
        root
    }

    fn find(root: &Path, report: &str) -> Located {
        // Outside the project, or the next index would count the database among its files.
        let place = tempfile::tempdir().expect("place");
        let database = place.path().join("index.sqlite3");
        synchronize_into(root, &database).expect("index");
        let conn = crate::connect(&database).expect("connect");
        let ranking = ranker::rank_report(&conn, report).expect("rank");
        located(root, &database, &conn, &ranking, report, 10).expect("located")
    }

    #[test]
    fn a_report_leads_to_functions_with_spans_reasons_and_relations() {
        let root = project();
        let found = find(root.path(), REPORT);
        let first = &found.functions[0];
        assert_eq!(
            (first.path.as_str(), first.name.as_str()),
            ("app/store.py", "open_store")
        );
        assert_eq!((first.start_line, first.end_line, first.score), (8, 9, 0.0));
        assert!(
            first.reasons.iter().any(|r| r == "in the stack trace"),
            "{first:?}"
        );
        let calls = first.relations.iter().filter(|r| r.relation == "calls");
        assert!(
            calls.clone().any(|r| r.name == "read_settings"),
            "{first:?}"
        );
        for relation in &first.relations {
            assert_eq!(found.functions[relation.rank - 1].name, relation.name);
        }
        assert!(found.functions.windows(2).all(|w| w[0].score >= w[1].score));
    }

    #[test]
    fn ignored_files_and_tests_are_no_suspects_but_unmatched_source_is() {
        let root = project();
        let found = find(root.path(), REPORT);
        let paths: Vec<&str> = found.functions.iter().map(|f| f.path.as_str()).collect();
        assert!(!paths
            .iter()
            .any(|p| p.starts_with("private/") || p.starts_with("tests/")));
        // Nothing in the report describes it; it still competes, last.
        assert_eq!(paths.last(), Some(&"app/paint.py"));
    }

    #[test]
    fn a_function_whose_file_changed_since_it_was_indexed_is_not_shown() {
        let root = project();
        let database = root.path().join("index.sqlite3");
        synchronize_into(root.path(), &database).expect("index");
        fs::write(
            root.path().join("app/store.py"),
            "def open_store():\n    pass\n",
        )
        .expect("write");
        let conn = crate::connect(&database).expect("connect");
        let ranking = ranker::rank_report(&conn, REPORT).expect("rank");
        let found = located(root.path(), &database, &conn, &ranking, REPORT, 10).expect("located");
        assert!(found.functions.iter().all(|f| f.path != "app/store.py"));
        assert!(found.stale_results_discarded > 0);
    }

    #[test]
    fn the_same_question_gets_the_same_scores() {
        let root = project();
        // Names of many different weights used in one body, so that the order of a sum shows.
        let names: Vec<String> = (0..40).map(|i| format!("setting_{i}")).collect();
        let mut body = String::new();
        for from in 0..40 {
            let used = names[from..].join(", ");
            body.push_str(&format!("def merge_{from}(path):\n    return [{used}]\n\n"));
        }
        fs::write(root.path().join("app/merge.py"), body).expect("write");
        let mut report = String::from("Settings are lost when merged\n\n");
        for (i, name) in names.iter().enumerate() {
            report.push_str(&format!("{name} ").repeat(1 + i % 7));
        }
        let scores = |found: Located| -> Vec<(String, u32)> {
            let all = found.functions.into_iter();
            all.map(|s| (s.name, s.score.to_bits())).collect()
        };
        let first = scores(find(root.path(), &report));
        for _ in 0..8 {
            assert_eq!(scores(find(root.path(), &report)), first);
        }
    }

    #[test]
    fn a_short_report_is_read_as_a_report() {
        let root = project();
        let found = find(root.path(), "open_store crashes when settings are missing");
        assert_eq!(found.functions[0].name, "open_store");
    }

    #[test]
    fn a_pasted_report_lists_functions_and_keeps_most_of_the_budget_for_lines() {
        let root = project();
        let database = root.path().join("index.sqlite3");
        let sync = synchronize_into(root.path(), &database).expect("index");
        let long = format!(
            "{REPORT}\n{}",
            "It happens on every start of the program. ".repeat(6)
        );
        let report = context_in_db(root.path(), &database, &long, 1200, sync).expect("context");
        assert_eq!(report.intent, "report");
        assert_eq!(report.suspects[0].name, "open_store");
        let listed = report.suspects.len();
        let related = report.suspects.iter().flat_map(|s| &s.relations);
        assert!(related.clone().all(|r| r.rank <= listed));
        let text = report.render();
        assert!(
            text.contains("\n1. app/store.py:8-9 open_store - "),
            "{text}"
        );
        assert!(report.used_tokens <= 1200);
        let list: usize = report.suspects.iter().map(|s| s.line(1, true).len()).sum();
        let lines: usize = report.evidence.iter().map(|e| e.text.len()).sum();
        assert!(
            !report.evidence.is_empty() && list < 1200 * 4 * 15 / 100 + 100,
            "{text}"
        );
        assert!(lines > 0);
        // A suspect's file is not listed a second time.
        assert!(!text.contains("other ranked files, most likely first: app/store.py"));
        let question = context_in_db(
            root.path(),
            &database,
            "callers of open_store",
            1200,
            crate::SyncStats::default(),
        )
        .expect("context");
        assert!(question.suspects.is_empty());
    }
}
