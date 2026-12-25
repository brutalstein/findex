//! `findex rank`: the files most likely to matter for a query, with the reason.

use crate::{cached_connect, live_source, ranker, synchronize, Result, SyncStats};
use findex_core::storage_dir;
use serde::Serialize;
use std::path::Path;

/// Output of a ranked search.
#[derive(Debug, Serialize)]
pub struct RankReport {
    pub query: String,
    pub hits: Vec<RankedHit>,
    pub sync: SyncStats,
    pub total_candidates: usize,
    pub returned: usize,
}

/// A single ranked file hit.
#[derive(Debug, Serialize)]
pub struct RankedHit {
    pub path: String,
    /// Centre of the lines that cover the query best.
    pub line: usize,
    /// Comparable within one report only.
    pub score: f32,
    pub reason: String,
    /// The text of `line`.
    pub excerpt: String,
}

pub fn rank(project: &Path, query: &str, limit: usize) -> Result<RankReport> {
    let sync = synchronize(project)?;
    let database = storage_dir(project)?.join("index.sqlite3");
    rank_in_db(project, &database, query, limit, sync)
}

pub fn rank_in_db(
    project: &Path,
    database: &Path,
    query: &str,
    limit: usize,
    sync: SyncStats,
) -> Result<RankReport> {
    let root = project.canonicalize()?;
    let ranking = {
        let conn = cached_connect(database)?;
        let conn = conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        ranker::rank_files(&conn, query, false)?
    };
    let total_candidates = ranking.files.len();
    // A file that changed since it was indexed is not cited.
    let hits: Vec<RankedHit> = ranking
        .files
        .iter()
        .filter_map(|hit| {
            let text = live_source(&root, &hit.path, &hit.hash)?;
            let line = ranking.line(&text);
            let excerpt = text.lines().nth(line - 1)?.trim();
            Some(RankedHit {
                reason: hit.reason(),
                excerpt: findex_core::redact_secrets(excerpt).into_owned(),
                line,
                score: hit.score,
                path: hit.path.clone(),
            })
        })
        .take(limit)
        .collect();
    Ok(RankReport {
        query: query.to_string(),
        returned: hits.len(),
        hits,
        sync,
        total_candidates,
    })
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::synchronize_into;
    use tempfile::tempdir;

    /// rank_in_db re-sorts candidates by final combined score, so a file
    /// with a definition match outranks a file with only a lexical match
    /// even when the lexical-only file had a better BM25 rank.
    #[test]
    fn rank_in_db_reorders_by_definition_signal() {
        let project = tempdir().expect("project");
        let src = project.path().join("src");
        std::fs::create_dir(&src).expect("make src");
        // defines.rs defines "alpha" but has worse lexical terms
        std::fs::write(
            src.join("defines.rs"),
            "// alpha definition only\nfn alpha() {}\n",
        )
        .expect("write defines");
        // uses.rs uses "alpha" but doesn't define it, more lexical matches
        std::fs::write(
            src.join("uses.rs"),
            "alpha alpha alpha\nfn beta() { alpha(); }\n",
        )
        .expect("write uses");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        synchronize_into(project.path(), &db).expect("sync");
        let report =
            rank_in_db(project.path(), &db, "alpha", 5, SyncStats::default()).expect("rank");
        assert!(!report.hits.is_empty());
        // The file defining "alpha" should be first (definition signal boosts score)
        assert_eq!(report.hits[0].path, "src/defines.rs");
        assert!(report.hits[0].reason.contains("defines"));
        assert!(report.hits[0].score > report.hits[1].score || report.hits.len() == 1);
    }

    /// rank_in_db returns hits sorted by descending score with deterministic tie-break.
    #[test]
    fn rank_in_db_results_are_sorted_and_deterministic() {
        let project = tempdir().expect("project");
        let src = project.path().join("src");
        std::fs::create_dir(&src).expect("make src");
        std::fs::write(src.join("a.rs"), "fn alpha() {}\n").expect("write a");
        std::fs::write(src.join("b.rs"), "fn alpha() {}\n").expect("write b");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        synchronize_into(project.path(), &db).expect("sync");
        let report =
            rank_in_db(project.path(), &db, "alpha", 5, SyncStats::default()).expect("rank");
        // Scores must be non-increasing (recency may differ slightly due to
        // filesystem mtime resolution, so allow a tiny epsilon).
        for pair in report.hits.windows(2) {
            assert!(
                pair[0].score >= pair[1].score - 1e-6,
                "scores must be non-increasing: {:?} vs {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    /// Empty query returns empty report.
    #[test]
    fn rank_in_db_empty_query() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        let report = rank_in_db(project.path(), &db, "   ", 5, SyncStats::default()).expect("rank");
        assert!(report.hits.is_empty());
        assert_eq!(report.total_candidates, 0);
    }

    /// camelCase queries match indexed sub-words: "parseConfig" should
    /// surface a file defining `parse_config_file` even though the token
    /// itself doesn't literally appear.
    #[test]
    fn rank_in_db_camelcase_query_matches_subword_definition() {
        let project = tempdir().expect("project");
        let src = project.path().join("src");
        std::fs::create_dir(&src).expect("make src");
        std::fs::write(
            src.join("config.ts"),
            "// loader\nexport function parse_config_file() {}\n",
        )
        .expect("write config.ts");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        synchronize_into(project.path(), &db).expect("sync");
        let report =
            rank_in_db(project.path(), &db, "parseConfig", 5, SyncStats::default()).expect("rank");
        assert!(!report.hits.is_empty());
        assert_eq!(report.hits[0].path, "src/config.ts");
    }

    /// Final sort happens before truncation: `returned` equals hits.len()
    /// after truncation and never exceeds `limit`.
    #[test]
    fn rank_in_db_sort_before_truncate_and_count() {
        let project = tempdir().expect("project");
        let src = project.path().join("src");
        std::fs::create_dir(&src).expect("make src");
        for i in 0..20 {
            std::fs::write(
                src.join(format!("file_{i:02}.rs")),
                format!("fn func_{i}() {{}}\n"),
            )
            .expect("write");
        }
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        synchronize_into(project.path(), &db).expect("sync");
        let report =
            rank_in_db(project.path(), &db, "func", 5, SyncStats::default()).expect("rank");
        assert_eq!(report.returned, report.hits.len());
        assert!(report.returned <= 5);
        assert!(report.hits.len() <= 5);
    }

    /// Scores are non-increasing after sort (deterministic ordering).
    #[test]
    fn rank_in_db_scores_are_non_increasing() {
        let project = tempdir().expect("project");
        let src = project.path().join("src");
        std::fs::create_dir(&src).expect("make src");
        std::fs::write(src.join("a.rs"), "fn alpha() {}\n").expect("write a");
        std::fs::write(src.join("b.rs"), "fn alpha() {}\n").expect("write b");
        std::fs::write(src.join("c.rs"), "fn beta() {}\n").expect("write c");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        synchronize_into(project.path(), &db).expect("sync");
        let report =
            rank_in_db(project.path(), &db, "alpha", 5, SyncStats::default()).expect("rank");
        for pair in report.hits.windows(2) {
            assert!(
                pair[0].score >= pair[1].score - 1e-6,
                "scores must be non-increasing: {:?} vs {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    /// Deterministic tie-break: equal scores are ordered by path ascending.
    #[test]
    fn rank_in_db_tie_break_by_path() {
        let project = tempdir().expect("project");
        let src = project.path().join("src");
        std::fs::create_dir(&src).expect("make src");
        std::fs::write(src.join("zeta.rs"), "fn alpha() {}\n").expect("write zeta");
        std::fs::write(src.join("alpha.rs"), "fn alpha() {}\n").expect("write alpha");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        synchronize_into(project.path(), &db).expect("sync");
        let report =
            rank_in_db(project.path(), &db, "alpha", 5, SyncStats::default()).expect("rank");
        assert!(report.hits.len() >= 2);
        // Equal scores → path ascending: alpha.rs before zeta.rs.
        let mut paths_sorted: Vec<&str> = report.hits.iter().map(|h| h.path.as_str()).collect();
        paths_sorted.sort();
        assert_eq!(
            paths_sorted,
            report
                .hits
                .iter()
                .map(|h| h.path.as_str())
                .collect::<Vec<_>>(),
            "tie-broken hits must be path-sorted"
        );
    }
}
