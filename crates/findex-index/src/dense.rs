//! Optional chunk embeddings from a local static model (a token table, no network, no inference
//! runtime). Without the model files next to the executable every caller gets `None` and ranking
//! stays lexical. Vectors live in the project index and are removed with their file.

use crate::ranker::{outline, passages, Similar};
use crate::{camel_parts, context, is_busy, Result};
use rusqlite::{params, Connection};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

/// minishlab/blink-code-16M-int8 at revision fab6ed20 (MIT): a 62,500 x 256 int8 token table.
const DIM: usize = 256;
const TABLE: (&str, u64, &str) = (
    "model.safetensors",
    16_000_088,
    "961580848b0284c05a409f26ff3b271e4658b274dfffb455a6253470dc1c94a1",
);
const TOKENIZER: (&str, u64, &str) = (
    "tokenizer.json",
    1_565_224,
    "88dd4b7b6647be595f256eca1da9eb10105349c1285eea8b3a45b6f4331eb384",
);
/// The table starts after the safetensors header.
const HEADER: usize = 88;
/// Vector, then its inverse norm.
const ROW: usize = DIM + 4;
/// Source embedded within one request; a larger first index continues on the next one.
const MAX_BYTES_PER_CALL: usize = 64 << 20;
/// shortcut: every vector is compared per query, use an ANN index beyond this many files.
const MAX_FILES: i64 = 20_000;

type Row = [u8; ROW];

struct Model {
    table: Vec<u8>,
    starts: HashMap<String, u32>,
    inner: HashMap<String, u32>,
}

fn verified(dir: &Path, (name, size, digest): (&str, u64, &str)) -> Result<Vec<u8>> {
    let path = dir.join(name);
    let meta = std::fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.len() != size {
        return Err("unexpected embedding model file".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(size + 1)
        .read_to_end(&mut bytes)?;
    if blake3::hash(&bytes).to_hex().as_str() != digest {
        return Err("embedding model checksum mismatch".into());
    }
    Ok(bytes)
}

fn model() -> Option<&'static Model> {
    static MODEL: OnceLock<Option<Model>> = OnceLock::new();
    MODEL.get_or_init(|| Model::load().ok()).as_ref()
}

impl Model {
    fn load() -> Result<Self> {
        let dir = std::env::current_exe()?.with_file_name("findex-model");
        let table = verified(&dir, TABLE)?;
        let config: serde_json::Value = serde_json::from_slice(&verified(&dir, TOKENIZER)?)?;
        let vocabulary = config["model"]["vocab"]
            .as_object()
            .ok_or("model vocabulary missing")?;
        let (mut starts, mut inner) = (HashMap::new(), HashMap::new());
        for (token, id) in vocabulary {
            let id = u32::try_from(id.as_u64().ok_or("invalid token id")?)?;
            if HEADER + (id as usize + 1) * DIM > table.len() {
                return Err("token id outside the embedding table".into());
            }
            match token.strip_prefix("##") {
                Some(rest) if !rest.is_empty() => inner.insert(rest.to_owned(), id),
                _ => starts.insert(token.clone(), id),
            };
        }
        Ok(Self {
            table,
            starts,
            inner,
        })
    }

    /// WordPiece: longest known piece first; a word with an unknown piece is dropped.
    fn pieces(&self, word: &str) -> Vec<u32> {
        let mut ids = Vec::new();
        let mut start = 0;
        while start < word.len() {
            let vocabulary = if start == 0 {
                &self.starts
            } else {
                &self.inner
            };
            let piece = (start + 1..=word.len())
                .rev()
                .filter(|end| word.is_char_boundary(*end))
                .find_map(|end| vocabulary.get(&word[start..end]).map(|id| (*id, end)));
            let Some((id, end)) = piece else {
                return Vec::new();
            };
            ids.push(id);
            start = end;
        }
        ids
    }

    fn embed(&self, text: &str, known: &mut HashMap<String, Vec<u32>>) -> Row {
        let mut sum = [0_i32; DIM];
        let mut add = |word: &str| {
            let word = word.to_lowercase();
            if word.len() > 100 {
                return;
            }
            let ids = known
                .entry(word)
                .or_insert_with_key(|word| self.pieces(word));
            for id in ids.iter() {
                let at = HEADER + *id as usize * DIM;
                for (total, value) in sum.iter_mut().zip(&self.table[at..at + DIM]) {
                    *total += i32::from(i8::from_ne_bytes([*value]));
                }
            }
        };
        let mut start = 0;
        for (at, c) in text.char_indices().filter(|(_, c)| !c.is_alphanumeric()) {
            if at > start {
                add(&text[start..at]);
            }
            start = at + c.len_utf8();
            if !c.is_whitespace() {
                add(&text[at..start]);
            }
        }
        if start < text.len() {
            add(&text[start..]);
        }
        quantize(&sum)
    }
}

/// Scale to the int8 range and keep the inverse norm, so a dot product gives the cosine.
fn quantize(sum: &[i32; DIM]) -> Row {
    let mut row = [0; ROW];
    let peak = sum.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0) as f32;
    let mut square = 0.0_f32;
    for (out, value) in row.iter_mut().zip(sum) {
        let value = (*value as f32 * 127.0 / peak.max(1.0)).round() as i8;
        *out = value.to_ne_bytes()[0];
        square += f32::from(value).powi(2);
    }
    let inverse = if square > 0.0 {
        square.sqrt().recip()
    } else {
        0.0
    };
    row[DIM..].copy_from_slice(&inverse.to_le_bytes());
    row
}

fn cosine(a: &[u8], b: &[u8]) -> f32 {
    let dot: i32 = a[..DIM]
        .iter()
        .zip(&b[..DIM])
        .map(|(a, b)| i32::from(i8::from_ne_bytes([*a])) * i32::from(i8::from_ne_bytes([*b])))
        .sum();
    let norm =
        |row: &[u8]| f32::from_le_bytes([row[DIM], row[DIM + 1], row[DIM + 2], row[DIM + 3]]);
    dot as f32 * norm(a) * norm(b)
}

/// `parseHTTPResponse` -> `parse http response`: names compare as words.
fn spaced(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .flat_map(camel_parts)
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn create_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS vectors(
            file_id INTEGER PRIMARY KEY, hash TEXT NOT NULL, data BLOB NOT NULL
        );",
    )?;
    Ok(())
}

struct Source {
    id: i64,
    path: String,
    hash: String,
    text: String,
    names: Vec<String>,
}

/// Embed files that are new or changed. False while some are still missing.
pub(crate) fn update(conn: &Connection) -> Result<bool> {
    let Some(model) = model() else {
        return Ok(false);
    };
    let missing: Vec<(i64, String, String)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT f.id, f.path, f.hash FROM files f
             LEFT JOIN vectors v ON v.file_id = f.id AND v.hash = f.hash
             WHERE v.file_id IS NULL ORDER BY f.id",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    let missing: Vec<_> = missing
        .into_iter()
        .filter(|(_, path, _)| context::is_code_path(path))
        .collect();
    if missing.is_empty() {
        return Ok(true);
    }
    let (mut sources, mut bytes, mut complete) = (Vec::new(), 0, true);
    for (id, path, hash) in missing {
        if bytes > MAX_BYTES_PER_CALL {
            complete = false;
            break;
        }
        let text: String =
            conn.query_row("SELECT body FROM docs WHERE rowid = ?1", [id], |row| {
                row.get(0)
            })?;
        bytes += text.len();
        let names = outline(conn, &path, &text)?;
        sources.push(Source {
            id,
            path,
            hash,
            text,
            names,
        });
    }
    // Largest first and interleaved, so one worker does not get every big file.
    sources.sort_by_key(|s| std::cmp::Reverse(s.text.len()));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let embedded: Vec<(i64, String, Vec<u8>)> = std::thread::scope(|scope| {
        let sources = &sources;
        let workers: Vec<_> = (0..threads.min(sources.len()))
            .map(|worker| {
                scope.spawn(move || {
                    let mut known = HashMap::new();
                    let mine = sources.iter().skip(worker).step_by(threads);
                    mine.map(|s| (s.id, s.hash.clone(), vectors(model, s, &mut known)))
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
            .collect::<Vec<_>>()
    });
    let store = || -> Result<()> {
        let tx = conn.unchecked_transaction()?;
        {
            // The hash must still be current: another process may have replaced the file.
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO vectors(file_id, hash, data)
                 SELECT id, hash, ?3 FROM files WHERE id = ?1 AND hash = ?2",
            )?;
            for (id, hash, data) in &embedded {
                stmt.execute(params![id, hash, data])?;
            }
        }
        tx.commit()?;
        Ok(())
    };
    match store() {
        Err(err) if is_busy(err.as_ref()) => Ok(false),
        other => other.map(|()| complete),
    }
}

/// Repeat `update` until everything is embedded or nothing more can be.
pub(crate) fn update_all(conn: &Connection) -> Result<()> {
    let stored = || {
        conn.query_row("SELECT count(*) FROM vectors", [], |row| {
            row.get::<_, i64>(0)
        })
    };
    let mut before = stored()?;
    while !update(conn)? {
        let now = stored()?;
        if now == before {
            break;
        }
        before = now;
    }
    Ok(())
}

/// The outline (path words and defined names), then every passage.
fn vectors(model: &Model, source: &Source, known: &mut HashMap<String, Vec<u32>>) -> Vec<u8> {
    let path = source
        .path
        .rsplit_once('.')
        .map_or(source.path.as_str(), |(stem, _)| stem);
    let (directory, stem) = path.rsplit_once('/').unwrap_or(("", path));
    let names = source.names.join(" ");
    let names = names
        .char_indices()
        .nth(3000)
        .map_or(names.as_str(), |(end, _)| &names[..end]);
    let outline = spaced(&format!("{stem} {stem} {stem} {directory} {names}"));
    let mut data = model.embed(&outline, known).to_vec();
    for (range, _) in passages(&source.text) {
        data.extend(model.embed(&source.text[range], known));
    }
    data
}

/// Similarity of every indexed source file to `task`; `None` without a model or full coverage.
pub(crate) fn similar_files(conn: &Connection, task: &str) -> Result<Option<Similar>> {
    let Some(model) = model() else {
        return Ok(None);
    };
    let files: i64 = conn.query_row("SELECT count(*) FROM files", [], |row| row.get(0))?;
    if files > MAX_FILES || !update(conn)? {
        return Ok(None);
    }
    let mut known = HashMap::new();
    let (raw, words) = (
        model.embed(task, &mut known),
        model.embed(&spaced(task), &mut known),
    );
    let mut similar = Similar::new();
    let mut stmt = conn.prepare_cached(
        "SELECT v.file_id, v.data FROM vectors v JOIN files f ON f.id = v.file_id AND f.hash = v.hash",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let data = row.get_ref(1)?.as_blob()?;
        let Some((outline, rest)) = data.split_at_checked(ROW) else {
            continue;
        };
        let mut top = [0.0_f32; 4];
        for passage in rest.as_chunks::<ROW>().0 {
            let score = cosine(passage, &raw);
            if score > top[3] {
                top[3] = score;
                top.sort_by(|a, b| b.total_cmp(a));
            }
        }
        similar.insert(
            row.get(0)?,
            [top[0], top[1..].iter().sum(), cosine(outline, &words)],
        );
    }
    Ok(Some(similar))
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn an_altered_model_file_is_refused() {
        let dir = tempdir().expect("dir");
        let digest = blake3::hash(b"weights").to_hex();
        let expected = ("model", 7, digest.as_str());
        assert!(verified(dir.path(), expected).is_err(), "missing");
        std::fs::write(dir.path().join("model"), b"weights").expect("write");
        assert_eq!(verified(dir.path(), expected).expect("intact"), b"weights");
        for altered in [&b"Weights"[..], b"weights and more"] {
            std::fs::write(dir.path().join("model"), altered).expect("write");
            assert!(verified(dir.path(), expected).is_err());
        }
    }

    #[test]
    fn vectors_leave_with_the_text_they_describe() {
        let root = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        for name in ["kept.rs", "edited.rs", "removed.rs"] {
            std::fs::write(root.path().join(name), format!("// {name}\n")).expect("write");
        }
        crate::synchronize_into(root.path(), &db).expect("sync");
        let conn = crate::connect(&db).expect("open");
        conn.execute(
            "INSERT INTO vectors(file_id, hash, data) SELECT id, hash, x'00' FROM files",
            [],
        )
        .expect("vectors");
        std::fs::write(root.path().join("edited.rs"), "fn edited() {}\n").expect("write");
        std::fs::remove_file(root.path().join("removed.rs")).expect("remove");
        crate::synchronize_into(root.path(), &db).expect("sync");
        let left: Vec<String> = conn
            .prepare("SELECT f.path FROM vectors v LEFT JOIN files f ON f.id = v.file_id")
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<std::result::Result<_, _>>()
            .expect("rows");
        assert_eq!(left, ["kept.rs"]);
    }

    #[test]
    fn cosine_survives_quantization() {
        let (mut a, mut b) = ([0; DIM], [0; DIM]);
        (a[0], a[1], b[0]) = (3000, 4000, 70);
        assert!((cosine(&quantize(&a), &quantize(&a)) - 1.0).abs() < 1e-3);
        assert!((cosine(&quantize(&a), &quantize(&b)) - 0.6).abs() < 1e-2);
        assert_eq!(cosine(&quantize(&a), &quantize(&[0; DIM])), 0.0);
    }
}
