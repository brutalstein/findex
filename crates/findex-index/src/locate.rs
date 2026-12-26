//! Which functions a problem report most likely wants changed, and what speaks for each.
//!
//! The order comes from `ranker::functions`. This module checks the sources, words the reasons
//! and adds how the leading functions use each other, from the static analysis of
//! `findex-semantics`. A suspect is a place to look at first, not a proven cause.

use crate::ranker::links::{self, Links, Use};
use crate::ranker::{self, functions};
use crate::{live_source, Result};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

const MAX_RELATIONS: usize = 4;
/// In an answer with a budget, functions this far behind the first leave their room to source. Ten functions held a changed
/// one for 82.8% of the reports the order was fitted on; the six this leaves on average, for 78.5%.
const FAR: f32 = 2.5;
const SURE: usize = 1;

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
    located(project, &database, &conn, &ranking, report, limit, None)
}

/// A function that a question in plain words may be about, with the file's hash when it was indexed.
#[derive(Debug, Clone)]
pub struct Likely {
    pub path: String,
    pub name: String,
    pub first: usize,
    pub last: usize,
    /// 0 for the first and lower for the others.
    pub score: f32,
}

/// The likeliest functions for a question, from an index that is up to date. Their files are not read again here.
pub fn likely(database: &Path, question: &str, limit: usize) -> Result<Vec<Likely>> {
    Ok(likely_places(database, question, limit)?.0)
}

/// The likeliest functions, and the paths of the files they were looked for in, likeliest first.
pub(crate) fn likely_places(
    database: &Path,
    question: &str,
    limit: usize,
) -> Result<(Vec<Likely>, Vec<String>)> {
    let conn = crate::connect(database)?;
    let ranking = ranker::rank_report(&conn, question)?;
    let verdict = functions::ranked(&conn, &ranking, question)?;
    let best = verdict.order.first().map_or(0.0, |i| verdict.scores[*i]);
    let all = verdict.order.iter().take(limit).map(|i| {
        let f = &verdict.functions[*i];
        Likely {
            path: f.path.clone(),
            name: match &f.container {
                Some(container) => format!("{container}.{}", f.name),
                None => f.name.clone(),
            },
            first: f.first,
            last: f.last,
            score: verdict.scores[*i] - best,
        }
    });
    let files = ranking.files.iter().map(|f| f.path.clone()).collect();
    Ok((all.collect(), files))
}

/// What a text costs, by the same estimate every budget of Findex uses.
#[must_use]
pub fn estimated_tokens(text: &str) -> usize {
    crate::context::estimate(text)
}

/// `room` is what the short form of the list may take, in tokens.
pub(crate) fn located(
    project: &Path,
    database: &Path,
    conn: &Connection,
    ranking: &ranker::Ranking,
    report: &str,
    limit: usize,
    room: Option<usize>,
) -> Result<Located> {
    let root = project.canonicalize()?;
    let verdict = functions::ranked(conn, ranking, report)?;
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
    let mut listed: Vec<usize> = Vec::new();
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
        let suspect = Suspect {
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
        };
        out.functions.push(suspect);
        if room.is_some_and(|room| {
            let far = out.functions.len() > SURE && score - best < -FAR;
            far || crate::context::estimate(&brief(&out.functions)) > room
        }) {
            out.functions.pop();
            break;
        }
        shown.insert(*index, out.functions.len() - 1);
        listed.push(*index);
    }
    // One function has nobody in the list to be related to.
    if listed.len() > 1 {
        let links = links::between(project, database, &verdict.functions, &listed)?;
        relate(&links, &shown, &mut out.functions);
    }
    if let Some(room) = room {
        for index in (0..out.functions.len()).rev() {
            if crate::context::estimate(&brief(&out.functions)) <= room {
                break;
            }
            out.functions[index].relations.clear();
        }
    }
    Ok(out)
}

/// The list in few words, for an answer with a budget: one reason and one relation each, and a
/// path in full only the first time.
pub(crate) fn brief(suspects: &[Suspect]) -> String {
    let mut out = String::new();
    let mut said: HashSet<&str> = HashSet::new();
    let file = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
    for (index, suspect) in suspects.iter().enumerate() {
        let same = suspects.iter().filter(|s| s.path != suspect.path);
        let clear = !same.clone().any(|s| file(&s.path) == file(&suspect.path));
        let path = match said.insert(&suspect.path) || !clear {
            true => suspect.path.clone(),
            false => file(&suspect.path),
        };
        let relation = suspect.relations.first();
        let relation = relation.map(|r| format!("{} #{}", r.relation, r.rank));
        let more: Vec<String> = suspect
            .reasons
            .iter()
            .take(1)
            .cloned()
            .chain(relation)
            .collect();
        out.push_str(&format!(
            "{}. {path}:{}-{} {} - {}\n",
            index + 1,
            suspect.start_line,
            suspect.end_line,
            suspect.name,
            more.join("; ")
        ));
    }
    out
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
            out.push_str(&suspect.line(index + 1));
        }
        out.push_str(&format!(
            "considered {} functions of {} files; {} stale results discarded\n",
            self.functions_considered, self.files_considered, self.stale_results_discarded
        ));
        out
    }
}

impl Suspect {
    fn line(&self, place: usize) -> String {
        let relations = self.relations.iter();
        let relations = relations.map(|r| format!("{} #{} {}", r.relation, r.rank, r.name));
        let more = self.reasons.iter().cloned().chain(relations);
        let more: Vec<String> = more.chain(self.uncertain.iter().cloned()).collect();
        format!(
            "{place}. {}:{}-{} {} - {}\n",
            self.path,
            self.start_line,
            self.end_line,
            self.name,
            more.join("; ")
        )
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
        located(root, &database, &conn, &ranking, report, 10, None).expect("located")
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
        let found =
            located(root.path(), &database, &conn, &ranking, REPORT, 10, None).expect("located");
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
        let list: usize = brief(&report.suspects).len();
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

    #[test]
    fn the_short_list_names_a_file_in_full_once_unless_two_share_its_name() {
        let root = project();
        let mut found = find(root.path(), REPORT).functions;
        found.truncate(3);
        for (suspect, path) in found.iter_mut().zip(["a/x.py", "a/x.py", "b/y.py"]) {
            suspect.path = path.to_owned();
        }
        let list = brief(&found);
        let starts: Vec<&str> = list.lines().filter_map(|l| l.split(':').next()).collect();
        assert_eq!(starts, ["1. a/x.py", "2. x.py", "3. b/y.py"]);
        found[2].path = "b/x.py".to_owned();
        let list = brief(&found);
        assert!(list.contains("\n2. a/x.py:") && list.contains("\n3. b/x.py:"));
    }
}
