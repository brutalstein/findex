//! Bridges the text index to `findex-semantics`: which files hold a name, and their source, checked against its hash.
//!
//! No relationship is stored. Parsed files stay in memory while their hash is the same; answers are worked out again
//! whenever anything in the index changed.

use crate::{connect, live_source, Result};
use findex_semantics::query::Tier;
use findex_semantics::{supported, LinkKind, Program, Source};
use rusqlite::{params, Connection};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;

/// Parsed files are dropped after a question once they stand for more source than this.
const MAX_HELD: usize = 24 * 1024 * 1024;

/// (path, line, column) → (path, line) of the definitions a compiler named there.
pub type Compiled = dyn Fn(&str, u32, u32) -> Option<Vec<(String, u32)>>;

struct Indexed {
    root: PathBuf,
    conn: Rc<Connection>,
    /// Admitted files the resolver can use, with their hashes.
    files: BTreeMap<String, String>,
    compiled: Option<Rc<Compiled>>,
    /// A file changed on disk since it was indexed: what was answered without it is not kept.
    missed: Cell<bool>,
}

impl Source for Indexed {
    fn paths(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    fn read(&self, path: &str) -> Option<String> {
        let text = live_source(&self.root, path, self.files.get(path)?);
        if text.is_none() {
            self.missed.set(true);
        }
        text
    }

    fn version(&self, path: &str) -> Option<String> {
        self.files.get(path).cloned()
    }

    fn compiled(&self, path: &str, line: u32, column: u32) -> Option<Vec<(String, u32)>> {
        self.compiled.as_ref()?(path, line, column)
    }

    fn containing(&self, word: &str) -> Vec<String> {
        let find = || -> Result<Vec<String>> {
            if !word.chars().any(char::is_alphanumeric) {
                return Ok(self.paths());
            }
            let mut stmt = self.conn.prepare_cached(
                "SELECT docs.path FROM docs WHERE docs MATCH ?1 AND instr(docs.body, ?2) > 0
                 ORDER BY docs.path",
            )?;
            let phrase = format!("body : \"{}\"", word.replace('"', "\"\""));
            let rows = stmt.query_map(params![phrase, word], |row| row.get::<_, String>(0))?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        };
        let mut found = find().unwrap_or_default();
        found.retain(|p| supported(p) && self.files.contains_key(p));
        found
    }
}

struct Engine {
    database: PathBuf,
    conn: Rc<Connection>,
    /// Changes whenever another connection commits.
    version: i64,
    source: Rc<Indexed>,
    program: Program,
    assisted: bool,
}

/// Opens what a compiler's index knows. Runs on the worker, next to the parsed files.
pub type Snapshot = Box<dyn FnOnce() -> Result<Rc<Compiled>> + Send>;

type Job = Box<dyn FnOnce(&mut Option<Engine>) + Send>;

/// Types and syntax are walked recursively, deeper than a main thread's stack allows. Only address space is reserved.
const STACK: usize = 256 * 1024 * 1024;

/// The thread that owns the parsed files. It starts with the first question and is replaced if a question fails in it.
static WORKER: Mutex<Option<Sender<Job>>> = Mutex::new(None);

fn worker() -> std::io::Result<Sender<Job>> {
    let (jobs, waiting) = channel::<Job>();
    std::thread::Builder::new()
        .name("findex-semantics".to_owned())
        .stack_size(STACK)
        .spawn(move || {
            let mut engine = None;
            for job in waiting {
                job(&mut engine);
            }
        })?;
    Ok(jobs)
}

fn admitted(conn: &Connection) -> Result<BTreeMap<String, String>> {
    let mut stmt = conn.prepare_cached("SELECT path, hash FROM files")?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))?;
    let mut files = BTreeMap::new();
    for row in rows {
        let (path, hash) = row?;
        if supported(&path) || path.ends_with(".json") {
            files.insert(path, hash);
        }
    }
    Ok(files)
}

/// Runs a question against the current index. With `compiled`, imported compiler answers come before inferred ones.
pub fn ask<T: Send + 'static>(
    project: &Path,
    database: &Path,
    compiled: Option<Snapshot>,
    question: impl FnOnce(&mut Program) -> T + Send + 'static,
) -> Result<T> {
    let (project, database) = (project.to_path_buf(), database.to_path_buf());
    let (reply, answer) = channel();
    let mut job: Job = Box::new(move |engine| {
        let _ = reply.send(run(engine, &project, &database, compiled, question));
    });
    let mut worker_slot = WORKER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(running) = &*worker_slot {
        match running.send(job) {
            Ok(()) => {
                drop(worker_slot);
                return answer.recv().map_err(|_| STOPPED)?;
            }
            Err(unsent) => job = unsent.0,
        }
    }
    let started = worker()?;
    started.send(job).map_err(|_| STOPPED)?;
    *worker_slot = Some(started);
    drop(worker_slot);
    answer.recv().map_err(|_| STOPPED)?
}

const STOPPED: &str = "static analysis stopped before it had an answer";

fn run<T>(
    slot: &mut Option<Engine>,
    project: &Path,
    database: &Path,
    compiled: Option<Snapshot>,
    question: impl FnOnce(&mut Program) -> T,
) -> Result<T> {
    let compiled = compiled.map(|open| open()).transpose()?;
    let old = slot.take().filter(|e| e.database == database);
    let conn = match &old {
        Some(engine) => engine.conn.clone(),
        None => Rc::new(connect(database)?),
    };
    let version: i64 = conn.query_row("PRAGMA data_version", [], |row| row.get(0))?;
    let assisted = compiled.is_some();
    let same =
        |e: &Engine| e.version == version && !e.source.missed.get() && !assisted && !e.assisted;
    let mut engine = match old {
        Some(engine) if same(&engine) => engine,
        old => {
            let source = Rc::new(Indexed {
                root: project.canonicalize()?,
                files: admitted(&conn)?,
                conn: conn.clone(),
                compiled,
                missed: Cell::new(false),
            });
            let program = match old {
                Some(engine) => engine.program.renew(source.clone()),
                None => Program::new(source.clone()),
            };
            Engine {
                database: database.to_path_buf(),
                conn,
                version,
                source,
                program,
                assisted,
            }
        }
    };
    let answer = question(&mut engine.program);
    if engine.program.held() <= MAX_HELD {
        *slot = Some(engine);
    }
    Ok(answer)
}

/// What the name on a line is bound to.
#[derive(Debug, Clone)]
pub(crate) enum Bound {
    /// Asked for: how it is used there, and the definition as `path:line`.
    To(&'static str, String),
    /// A call bound to a method that the one asked for replaces.
    Maybe(String),
    /// Not found out.
    Unknown,
    /// Another definition or a package.
    Elsewhere,
}

#[derive(Default)]
pub(crate) struct Bindings {
    lines: BTreeMap<(String, usize), Bound>,
    /// Uses under another name, such as an import alias.
    pub renamed: Vec<(String, usize)>,
    pub names: Vec<String>,
    /// Files that parsed in full: what they do not list is not a use.
    sound: BTreeSet<String>,
    pub capped: bool,
}

impl Bindings {
    pub fn at(&self, path: &str, line: usize) -> Option<&Bound> {
        self.lines.get(&(path.to_owned(), line))
    }

    pub fn is_sound(&self, path: &str) -> bool {
        self.sound.contains(path)
    }
}

/// Definitions the resolver knows by a name, such as `const create = ((…) => …) as Create`: path, first and last line, kind.
pub(crate) fn declared(
    project: &Path,
    database: &Path,
    name: &str,
) -> Result<Vec<(String, usize, usize, &'static str)>> {
    let name = name.to_owned();
    ask(project, database, None, move |program| {
        let all = program.definitions_of(&name, None, None);
        let places = all.into_iter().take(16).map(|at| program.place(at));
        places
            .map(|p| (p.path, p.line as usize, p.end_line as usize, p.kind))
            .collect()
    })
}

/// Binds every use of `name` to one of its definitions, given as (path, first line, last line). `None` when the resolver
/// knows none of them. With `all`, a use of a definition that is not listed still counts as one asked for.
pub(crate) fn bindings(
    project: &Path,
    database: &Path,
    name: &str,
    definitions: &[(String, usize, usize)],
    all: bool,
) -> Result<Option<Bindings>> {
    let (name, definitions) = (name.to_owned(), definitions.to_vec());
    ask(project, database, None, move |program| {
        let name = name.as_str();
        let mut wanted = Vec::new();
        for (path, first, last) in definitions.iter().filter(|(p, ..)| supported(p)) {
            for at in program.definitions_of(name, None, Some(path)) {
                let line = program.place(at).line as usize;
                if *first <= line && line <= *last && !wanted.contains(&at) {
                    // Of a function and a namesake inside it, the outer one is meant.
                    wanted.push(at);
                    break;
                }
            }
        }
        if wanted.is_empty() {
            return None;
        }
        let found = program.uses(&wanted);
        let mut out = Bindings {
            capped: found.capped,
            ..Bindings::default()
        };
        let mut renamed = BTreeSet::new();
        let place = |p: &findex_semantics::Place| format!("{}:{}", p.path, p.line);
        for relation in &found.relations {
            let link = &relation.link;
            let bound = match relation.tier {
                Tier::Compiler | Tier::Inferred => {
                    let kind = match link.kind {
                        LinkKind::Call => "call",
                        LinkKind::Import => "import",
                        _ => "reference",
                    };
                    let target = relation.target.map(|i| program.place(wanted[i]));
                    Bound::To(kind, target.as_ref().map(place).unwrap_or_default())
                }
                Tier::Possible => {
                    Bound::Maybe(relation.through.as_ref().map(place).unwrap_or_default())
                }
                Tier::Unresolved => Bound::Unknown,
                Tier::Elsewhere => match link.to.iter().find(|t| all && t.name == name) {
                    Some(other) if link.kind == LinkKind::Call => Bound::To("call", place(other)),
                    Some(other) => Bound::To("reference", place(other)),
                    None => Bound::Elsewhere,
                },
            };
            let key = (link.path.clone(), link.line as usize);
            if link.name != name && !matches!(bound, Bound::Elsewhere | Bound::Unknown) {
                renamed.insert(key.clone());
            }
            // One answer per line: a call before a mention, a known use before an unknown one.
            let rank = |b: &Bound| match b {
                Bound::To("call", _) => 0,
                Bound::To(..) => 1,
                Bound::Maybe(_) => 2,
                Bound::Unknown => 3,
                Bound::Elsewhere => 4,
            };
            let better = out.lines.get(&key).is_none_or(|k| rank(&bound) < rank(k));
            if better {
                out.lines.insert(key, bound);
            }
        }
        out.renamed = renamed.into_iter().collect();
        let used: BTreeSet<&String> = found.relations.iter().map(|r| &r.link.name).collect();
        out.names = found
            .names
            .iter()
            .filter(|n| used.contains(n))
            .cloned()
            .collect();
        for path in program.source.containing(name) {
            if program.is_sound(&path) {
                out.sound.insert(path);
            }
        }
        Some(out)
    })
}
