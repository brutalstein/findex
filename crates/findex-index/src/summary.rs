//! One file's words, counted once when it is indexed instead of once per question.
//!
//! A summary holds hashed word stems with their counts per passage, and the names the file
//! defines. It is derived from the indexed text: a missing or outdated row is recomputed.

use crate::ranker::{last_segment, outline, passages, squashed, stem, stems};
use crate::{camel_parts, is_busy, symbols, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

/// Raise when the format or the way words are split changes.
const REVISION: i64 = 3;
/// Source read into memory at once while catching up.
const MAX_BYTES_PER_BATCH: usize = 64 << 20;

fn revision() -> i64 {
    REVISION * 1000 + symbols::EXTRACTOR_REVISION
}

/// FNV-1a. A collision can only add a stray count to one signal of one file.
pub(crate) fn key(word: &str) -> u32 {
    word.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// Little-endian words: the section lengths and sizes, then the sections.
/// `names` and both key lists are sorted, so a lookup is a binary search.
pub(crate) struct Summary(Vec<u8>);

const HEADER: usize = 7;

impl Summary {
    fn at(&self, index: usize) -> u32 {
        let start = index * 4;
        self.0
            .get(start..start + 4)
            .and_then(|bytes| bytes.try_into().ok())
            .map_or(0, u32::from_le_bytes)
    }

    /// Distinct names defined.
    pub fn names(&self) -> usize {
        self.at(0) as usize
    }

    /// Words in those names.
    pub fn outline_words(&self) -> f32 {
        self.at(2) as f32
    }

    pub fn passages(&self) -> usize {
        self.at(3) as usize
    }

    /// Words in the whole file.
    pub fn words(&self) -> f32 {
        self.at(4) as f32
    }

    pub fn passage_words(&self, passage: usize) -> f32 {
        self.at(HEADER + self.names() + 2 * self.at(1) as usize + passage) as f32
    }

    /// Entries of `key` among `count` sorted entries of `width` words from `start`.
    fn entries(&self, start: usize, count: usize, width: usize, key: u32) -> (usize, usize) {
        let bound = |after: bool| {
            let (mut low, mut high) = (0, count);
            while low < high {
                let middle = (low + high) / 2;
                let found = self.at(start + middle * width);
                if found < key || (after && found == key) {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            low
        };
        (bound(false), bound(true))
    }

    pub fn defines(&self, name: &str) -> bool {
        let (first, end) = self.entries(HEADER, self.names(), 1, key(name));
        first < end
    }

    pub fn in_outline(&self, key: u32) -> f32 {
        let start = HEADER + self.names();
        let (first, end) = self.entries(start, self.at(1) as usize, 2, key);
        if first < end {
            self.at(start + first * 2 + 1) as f32
        } else {
            0.0
        }
    }

    /// Defined names of several words, by the key their uses have in other files.
    /// A one-word name is indistinguishable from the word itself.
    pub fn compound_names(&self) -> impl Iterator<Item = u32> + '_ {
        let start = HEADER
            + self.names()
            + 2 * self.at(1) as usize
            + self.passages()
            + 2 * self.at(5) as usize;
        (0..self.at(6) as usize).map(move |i| self.at(start + i))
    }

    /// Every distinct word of the file.
    pub fn vocabulary(&self) -> impl Iterator<Item = u32> + '_ {
        let start = HEADER + self.names() + 2 * self.at(1) as usize + self.passages();
        let keys = (0..self.at(5) as usize).map(move |i| self.at(start + i * 2));
        let mut last = None;
        keys.filter(move |key| last.replace(*key) != Some(*key))
    }

    /// Passages containing the word, with its count in each.
    pub fn occurrences(&self, key: u32) -> impl Iterator<Item = (usize, f32)> + '_ {
        let start = HEADER + self.names() + 2 * self.at(1) as usize + self.passages();
        let count = self.at(5) as usize;
        let (first, end) = self.entries(start, count, 2, key);
        (first..end).map(move |entry| {
            let packed = self.at(start + entry * 2 + 1);
            ((packed >> 12) as usize, (packed & 0xfff) as f32)
        })
    }
}

/// Keys of every word an identifier counts as.
fn token_keys(token: &str) -> Vec<u32> {
    let parts = token
        .split('_')
        .filter(|part| !part.is_empty())
        .flat_map(camel_parts);
    let mut keys: Vec<u32> = parts.map(|part| key(&stem(&part))).collect();
    // `fileSystem` also answers the query word `filesystem`.
    if keys.len() > 1 {
        keys.push(key(&stem(&squashed(token))));
    }
    keys
}

/// `known` remembers the identifiers of earlier files: source repeats itself.
fn summarize<'a>(
    text: &'a str,
    names: &[String],
    known: &mut HashMap<&'a str, Vec<u32>>,
) -> Summary {
    let mut lengths = Vec::new();
    let mut found: HashMap<(u32, u32), u32> = HashMap::new();
    for (passage, (range, _)) in passages(text).into_iter().enumerate() {
        let mut words = 0;
        for token in text[range]
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|token| !token.is_empty())
        {
            let keys = known.entry(token).or_insert_with(|| token_keys(token));
            words += keys.len() as u32;
            for key in keys.iter() {
                *found.entry((*key, passage as u32)).or_default() += 1;
            }
        }
        lengths.push(words);
    }
    let mut found: Vec<_> = found.into_iter().collect();
    found.sort_unstable();
    let mut defined: Vec<u32> = names.iter().map(|name| key(last_segment(name))).collect();
    defined.sort_unstable();
    let mut outline: HashMap<u32, u32> = HashMap::new();
    for word in names.iter().flat_map(|name| stems(name)) {
        *outline.entry(key(&word)).or_default() += 1;
    }
    let mut outline: Vec<_> = outline.into_iter().collect();
    outline.sort_unstable();

    let compound: Vec<u32> = names
        .iter()
        .map(|name| last_segment(name))
        .filter(|name| stems(name).nth(1).is_some())
        .map(|name| key(&stem(&squashed(name))))
        .collect();

    let mut data = vec![
        defined.len() as u32,
        outline.len() as u32,
        outline.iter().map(|(_, count)| count).sum(),
        lengths.len() as u32,
        lengths.iter().sum(),
        found.len() as u32,
        compound.len() as u32,
    ];
    data.extend(defined);
    data.extend(outline.iter().flat_map(|(key, count)| [*key, *count]));
    data.extend(lengths);
    data.extend(
        found
            .iter()
            .flat_map(|((key, passage), count)| [*key, passage << 12 | (*count).min(0xfff)]),
    );
    data.extend(compound);
    Summary(data.into_iter().flat_map(u32::to_le_bytes).collect())
}

pub(crate) fn create_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS summaries(
             file_id INTEGER PRIMARY KEY,
             hash TEXT NOT NULL,
             revision INTEGER NOT NULL,
             data BLOB NOT NULL
         );",
    )?;
    Ok(())
}

struct Source {
    id: i64,
    hash: String,
    text: String,
    names: Vec<String>,
}

fn source(conn: &Connection, id: i64, path: &str, hash: String) -> Result<Source> {
    let mut stmt = conn.prepare_cached("SELECT body FROM docs WHERE rowid = ?1")?;
    let text: String = stmt.query_row([id], |row| row.get(0))?;
    let names = outline(conn, path, &text)?;
    Ok(Source {
        id,
        hash,
        text,
        names,
    })
}

/// Summarize files that are new or changed.
pub(crate) fn update(conn: &Connection) -> Result<()> {
    let missing: Vec<(i64, String, String, usize)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT f.id, f.path, f.hash, f.size_bytes FROM files f
             LEFT JOIN summaries s ON s.file_id = f.id AND s.hash = f.hash AND s.revision = ?1
             WHERE s.file_id IS NULL ORDER BY f.id",
        )?;
        let rows = stmt.query_map([revision()], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    let mut batch = Vec::new();
    let mut bytes = 0;
    let last = missing.len();
    for (index, (id, path, hash, size)) in missing.into_iter().enumerate() {
        batch.push(source(conn, id, &path, hash)?);
        bytes += size;
        if bytes > MAX_BYTES_PER_BATCH || index + 1 == last {
            match store(conn, &mut batch) {
                // Another process is writing: questions compute what is missing.
                Err(err) if is_busy(err.as_ref()) => return Ok(()),
                other => other?,
            }
            bytes = 0;
        }
    }
    Ok(())
}

fn store(conn: &Connection, batch: &mut Vec<Source>) -> Result<()> {
    // Largest first and interleaved, so one worker does not get every big file.
    batch.sort_by_key(|s| std::cmp::Reverse(s.text.len()));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let sources = &*batch;
    let done: Vec<(i64, &str, Summary)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads.min(sources.len()))
            .map(|worker| {
                scope.spawn(move || {
                    let mut known = HashMap::new();
                    let mine = sources.iter().skip(worker).step_by(threads);
                    mine.map(|s| {
                        let summary = summarize(&s.text, &s.names, &mut known);
                        (s.id, s.hash.as_str(), summary)
                    })
                    .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| {
                w.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    let tx = conn.unchecked_transaction()?;
    {
        // The hash must still be current: another process may have replaced the file.
        let mut stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO summaries(file_id, hash, revision, data)
             SELECT id, hash, ?3, ?4 FROM files WHERE id = ?1 AND hash = ?2",
        )?;
        for (id, hash, summary) in &done {
            stmt.execute(params![id, hash, revision(), summary.0])?;
        }
    }
    tx.commit()?;
    batch.clear();
    Ok(())
}

/// The summary of one indexed file, computed here when none is stored.
pub(crate) fn load(conn: &Connection, id: i64, path: &str, hash: &str) -> Result<Summary> {
    let mut stmt = conn.prepare_cached(
        "SELECT data FROM summaries WHERE file_id = ?1 AND hash = ?2 AND revision = ?3",
    )?;
    if let Some(data) = stmt
        .query_row(params![id, hash, revision()], |row| row.get(0))
        .optional()?
    {
        return Ok(Summary(data));
    }
    let source = source(conn, id, path, hash.to_owned())?;
    Ok(summarize(&source.text, &source.names, &mut HashMap::new()))
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    const SOURCE: &str = "fn readFrame() { parse_header(frame); frame }\nfn close() {}\n";

    fn summary(text: &str, names: &[&str]) -> Summary {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        summarize(text, &names, &mut HashMap::new())
    }

    #[test]
    fn a_summary_answers_like_the_text_it_came_from() {
        let found = summary(SOURCE, &["readFrame", "close"]);
        let count = |word: &str| -> f32 {
            let key = key(&stem(word));
            found.occurrences(key).map(|(_, count)| count).sum()
        };
        assert_eq!(count("frame"), 3.0);
        assert_eq!(count("headers"), 1.0);
        assert_eq!(count("readframe"), 1.0, "the whole identifier");
        assert_eq!(count("absent"), 0.0);
        assert!(found.defines("close") && !found.defines("frame"));
        assert_eq!(found.names(), 2);
        assert_eq!(found.passage_words(0), found.words());
        assert_eq!(found.in_outline(key(&stem("frame"))), 1.0);
        let whole = key(&stem("readframe"));
        assert_eq!(found.compound_names().collect::<Vec<_>>(), [whole]);
        let user = summary("let x = read_frame();", &[]);
        assert!(user.vocabulary().any(|word| word == whole), "a use");
    }

    #[test]
    fn repeated_words_are_listed_once_and_counted_per_passage() {
        let text = "alpha beta\n".repeat(200);
        let found = summary(&text, &[]);
        assert!(found.passages() > 1);
        assert_eq!(found.vocabulary().count(), 2);
        let counts = found.occurrences(key(&stem("alpha")));
        assert_eq!(counts.map(|(_, count)| count).sum::<f32>(), 200.0);
    }

    #[test]
    fn empty_and_damaged_summaries_hold_nothing() {
        for found in [summary("", &[]), Summary(Vec::new()), Summary(vec![1; 5])] {
            assert_eq!(found.occurrences(key("a")).count(), 0);
            assert_eq!(found.compound_names().count(), 0);
        }
    }

    #[test]
    fn a_stored_summary_never_outlives_its_text() {
        let root = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        for name in ["edited.rs", "kept.rs", "removed.rs"] {
            std::fs::write(root.path().join(name), SOURCE).expect("write");
        }
        crate::synchronize_into(root.path(), &db).expect("sync");
        std::fs::write(root.path().join("edited.rs"), "fn other() {}\n").expect("write");
        std::fs::remove_file(root.path().join("removed.rs")).expect("remove");
        crate::synchronize_into(root.path(), &db).expect("sync");

        let conn = crate::connect(&db).expect("open");
        let stored = || -> Vec<(i64, String, String, Vec<u8>)> {
            conn.prepare(
                "SELECT f.id, f.path, f.hash, s.data FROM summaries s
                 LEFT JOIN files f ON f.id = s.file_id AND f.hash = s.hash ORDER BY f.path",
            )
            .expect("prepare")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .expect("query")
            .collect::<std::result::Result<_, _>>()
            .expect("every summary has its file")
        };
        let before = stored();
        assert_eq!(before.len(), 2);
        assert_ne!(before[0].3, before[1].3);
        conn.execute("DELETE FROM summaries", [])
            .expect("lose them");
        for (id, path, hash, data) in before {
            let computed = load(&conn, id, &path, &hash).expect("computed");
            assert_eq!(computed.0, data, "{path}");
        }
    }
}
