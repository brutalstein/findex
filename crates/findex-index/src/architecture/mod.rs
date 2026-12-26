//! The parts of a project and how they lean on each other, each fact with the line it was read from.
//!
//! Three kinds of statement are kept apart: what a manifest or a document declares, what the source shows (an import
//! that leads to a file), and what is inferred (which files make up a part). Nothing is stored: the file graph of
//! several thousand files is read from the index in well under a second, so no answer can outlive its source.

mod graph;
mod imports;
mod parts;
mod render;
mod words;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use findex_core::storage_dir;
use rusqlite::{params, Connection};
use serde::Serialize;

pub use graph::{Edge, Graph, Package};
pub use imports::Kind;
pub use parts::Part;
pub use words::Statement;

use crate::Result;
use parts::{cut, homes, under};
use words::{opening, Words};

pub const MIN_BUDGET: usize = 200;
pub const MAX_BUDGET: usize = 16_000;
/// Lines that are shown as evidence for one dependency between parts.
const MAX_EVIDENCE: usize = 3;
const MAX_INTERFACE: usize = 12;
/// Parts a question is answered with.
const MAX_CHOSEN: usize = 4;
/// Files that fit a question best.
const MAX_FILES: usize = 8;

#[derive(Debug, Clone, Default)]
pub struct Request {
    /// A folder, file, package, or name of a part; or a question in words. Nothing: the whole project.
    pub about: Option<String>,
    pub direction: Direction,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Both,
    Uses,
    UsedBy,
}

impl Direction {
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "both" => Some(Self::Both),
            "uses" => Some(Self::Uses),
            "used_by" | "used-by" => Some(Self::UsedBy),
            _ => None,
        }
    }
}

/// A line of the source that shows a dependency.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Evidence {
    pub path: String,
    pub line: u32,
    pub to: String,
    pub kind: Kind,
    pub names: Vec<String>,
}

/// One part needs another. Read from imports that lead to a file, so it is a fact of the source, not of a run.
#[derive(Debug, Clone, Serialize)]
pub struct Dependency {
    pub from: String,
    pub to: String,
    /// Files of `from` that import from `to`, and pairs of files.
    pub files: usize,
    pub imports: usize,
    /// Every import is for the type checker only.
    pub types_only: bool,
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Offered {
    pub name: String,
    pub path: String,
    pub line: Option<u32>,
    /// Files of other parts that import it.
    pub users: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Component {
    /// Stays the same while the folder does.
    pub id: String,
    pub name: String,
    pub dir: String,
    /// Only the files directly in `dir`.
    pub loose: bool,
    /// The package a manifest declares here or around it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    pub files: usize,
    pub tests: usize,
    /// What the project itself says it is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declared: Option<Statement>,
    pub offers: Vec<Offered>,
    pub entries: Vec<String>,
    pub external: Vec<String>,
    /// Folders or files that most of it stands in, largest or most used first.
    pub inside: Vec<Inside>,
    /// Code files whose imports Findex cannot read.
    pub unread: usize,
    /// Imports that seem to mean this project and lead to no indexed file.
    pub unresolved: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Inside {
    pub path: String,
    pub files: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declared: Option<Statement>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Match {
    pub path: String,
    pub line: usize,
    pub name: String,
    pub component: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Architecture {
    /// Changes whenever an indexed file does.
    pub snapshot: String,
    pub source_files: usize,
    pub test_files: usize,
    pub packages: Vec<Package>,
    pub components: Vec<Component>,
    pub dependencies: Vec<Dependency>,
    /// Parts that need each other in a circle, imports for types and tests left out.
    pub cycles: Vec<Vec<String>>,
    pub decisions: Vec<Statement>,
    /// Definitions a question in words may mean, likeliest first.
    pub matches: Vec<Match>,
    /// Files that fit the words of a question best.
    pub likely_files: Vec<String>,
    /// Ids of the parts the request is about; empty for the whole project.
    pub about: Vec<String>,
    /// The request named a place; otherwise parts were guessed from words.
    pub named: bool,
    /// Source files in no part, such as those that changed since they were indexed.
    pub unassigned: usize,
    pub stale_files_left_out: usize,
    pub scope: &'static str,
}

const SCOPE: &str = "Parts are inferred: folders, cut where imports cross least. Packages and purposes are quoted from manifests and documents. \
Dependencies are import statements that lead to a file; they show neither calls at run time nor data flow, and none found is no proof that none exists.";

/// Reads the file graph of an index that is up to date.
pub fn graph_in_db(database: &Path) -> Result<Graph> {
    Graph::read(&crate::connect(database)?)
}

/// Cuts a graph into parts; tests are left out.
#[must_use]
pub fn parts_of(graph: &Graph) -> Vec<Part> {
    let code: Vec<usize> = (0..graph.files.len())
        .filter(|f| !graph.tests[*f])
        .collect();
    cut(graph, &code, &graph.packages)
}

/// Reconciles the index, then describes the project or the part asked about.
pub fn architecture(project: &Path, request: &Request) -> Result<Architecture> {
    crate::synchronize(project)?;
    architecture_in_db(
        project,
        &storage_dir(project)?.join("index.sqlite3"),
        request,
    )
}

struct Reader<'a> {
    root: std::path::PathBuf,
    conn: &'a Connection,
    checked: BTreeMap<String, bool>,
}

impl Reader<'_> {
    /// Is a file still what was indexed? Asked for everything that is cited.
    fn live(&mut self, path: &str) -> bool {
        if let Some(known) = self.checked.get(path) {
            return *known;
        }
        let hash = self
            .conn
            .prepare_cached("SELECT hash FROM files WHERE path = ?1")
            .and_then(|mut stmt| stmt.query_row([path], |row| row.get::<_, String>(0)));
        let live = hash.is_ok_and(|hash| crate::live_source(&self.root, path, &hash).is_some());
        self.checked.insert(path.to_owned(), live);
        live
    }

    /// Where a name is defined: in the file it is imported from, or in the only file of the part that defines it.
    fn definition(&self, name: &str, path: &str, dir: &str) -> Result<Option<(String, u32)>> {
        let mut stmt = self.conn.prepare_cached("SELECT path, min(start_line) FROM symbols WHERE name = ?1 COLLATE NOCASE AND name = ?1 AND kind NOT IN ('impl', 'module', 'method') GROUP BY path ORDER BY path <> ?2, path LIMIT 200")?;
        let rows = stmt.query_map(params![name, path], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
        })?;
        let mut found = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        if found.first().is_some_and(|(p, _)| p == path) {
            return Ok(found.into_iter().next());
        }
        found.retain(|(p, _)| under(p, dir) && !crate::context::is_test_path(p));
        Ok(if found.len() == 1 { found.pop() } else { None })
    }
}

/// Describes a project from an index that is already up to date.
pub fn architecture_in_db(
    project: &Path,
    database: &Path,
    request: &Request,
) -> Result<Architecture> {
    let conn = crate::connect(database)?;
    // One view of the index for the whole answer, also while another process writes to it.
    conn.execute_batch("BEGIN DEFERRED")?;
    let answer = describe(project, database, &conn, request);
    conn.execute_batch("COMMIT")?;
    answer
}

fn describe(
    project: &Path,
    database: &Path,
    conn: &Connection,
    request: &Request,
) -> Result<Architecture> {
    let graph = Graph::read(conn)?;
    let parts = parts_of(&graph);
    let home = homes(&graph, &parts);
    let mut reader = Reader {
        root: project.canonicalize()?,
        conn,
        checked: BTreeMap::new(),
    };
    let folders: BTreeSet<&str> = graph
        .files
        .iter()
        .flat_map(|p| p.match_indices('/').map(|(at, _)| &p[..at]))
        .collect();
    let words = Words::read(conn, &graph, &folders)?;
    let ids: Vec<String> = parts
        .iter()
        .map(|p| match (p.dir.as_str(), p.loose) {
            ("", _) => ".".to_owned(),
            (dir, false) => dir.to_owned(),
            (dir, true) => format!("{dir}/*"),
        })
        .collect();

    let mut chosen = Chosen::default();
    if let Some(about) = request
        .about
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
    {
        chosen = named(about, &graph, &parts, &ids, &home, &folders);
        if chosen.parts.is_empty() {
            chosen = guessed(
                about, database, &graph, &parts, &ids, &home, &folders, &words,
            )?;
        }
    }
    let focus: BTreeSet<usize> = chosen.parts.iter().copied().collect();

    // Edges between parts, tests left out on both sides.
    let mut between: BTreeMap<(usize, usize), Vec<&Edge>> = BTreeMap::new();
    for edge in graph
        .edges
        .iter()
        .filter(|e| !graph.tests[e.from] && !graph.tests[e.to])
    {
        if let (Some(a), Some(b)) = (home[edge.from], home[edge.to]) {
            if a != b {
                between.entry((a, b)).or_default().push(edge);
            }
        }
    }
    let mut dependencies = Vec::new();
    for ((a, b), edges) in &between {
        let wanted = focus.is_empty()
            || focus.contains(a) && request.direction != Direction::UsedBy
            || focus.contains(b) && request.direction != Direction::Uses;
        if !wanted {
            continue;
        }
        let files: BTreeSet<usize> = edges.iter().map(|e| e.from).collect();
        // The lines that name most stand for the others.
        let mut best: Vec<&&Edge> = edges.iter().collect();
        best.sort_by_key(|e| {
            (
                e.kind != Kind::Import,
                std::cmp::Reverse(e.names.len().min(4)),
                e.from,
                e.line,
            )
        });
        let mut evidence: Vec<Evidence> = Vec::new();
        for edge in best {
            if evidence.len() == MAX_EVIDENCE {
                break;
            }
            let path = &graph.files[edge.from];
            if evidence.iter().any(|e| &e.path == path) || !reader.live(path) {
                continue;
            }
            evidence.push(Evidence {
                path: path.clone(),
                line: edge.line,
                to: graph.files[edge.to].clone(),
                kind: edge.kind,
                names: edge.names.iter().take(4).cloned().collect(),
            });
        }
        if evidence.is_empty() {
            continue; // Every file that said so has changed.
        }
        dependencies.push(Dependency {
            from: ids[*a].clone(),
            to: ids[*b].clone(),
            files: files.len(),
            imports: edges.len(),
            types_only: edges.iter().all(|e| e.kind == Kind::Type),
            evidence,
        });
    }
    dependencies.sort_by(|a, b| {
        b.files
            .cmp(&a.files)
            .then_with(|| (&a.from, &a.to).cmp(&(&b.from, &b.to)))
    });

    let mut components = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        components.push(component(
            &graph,
            &parts,
            index,
            &ids,
            &home,
            &words,
            &mut reader,
            focus.contains(&index),
            &chosen,
        )?);
        debug_assert_eq!(part.files.len(), components[index].files);
    }
    let real = |edges: &Vec<&Edge>| edges.iter().any(|e| e.kind != Kind::Type);
    let arrows: Vec<(usize, usize)> = between
        .iter()
        .filter(|(_, edges)| real(edges))
        .map(|(pair, _)| *pair)
        .collect();
    let cycles = circles(parts.len(), &arrows)
        .into_iter()
        .map(|all| all.into_iter().map(|i| ids[i].clone()).collect())
        .collect();
    Ok(Architecture {
        snapshot: graph.snapshot.clone(),
        source_files: graph.tests.iter().filter(|t| !**t).count(),
        test_files: graph.tests.iter().filter(|t| **t).count(),
        packages: graph.packages.clone(),
        components,
        dependencies,
        cycles,
        decisions: words.decisions,
        matches: chosen.matches,
        likely_files: chosen.files,
        about: chosen.parts.iter().map(|i| ids[*i].clone()).collect(),
        named: chosen.named,
        unassigned: (0..graph.files.len())
            .filter(|f| home[*f].is_none() && !graph.tests[*f])
            .count(),
        stale_files_left_out: reader.checked.values().filter(|live| !**live).count(),
        scope: SCOPE,
    })
}

#[derive(Default)]
struct Chosen {
    parts: Vec<usize>,
    /// The folder or file named, when it is not a whole part.
    place: Option<String>,
    named: bool,
    matches: Vec<Match>,
    files: Vec<String>,
}

/// The part that a path, a package or a name means.
fn named(
    about: &str,
    graph: &Graph,
    parts: &[Part],
    ids: &[String],
    home: &[Option<usize>],
    folders: &BTreeSet<&str>,
) -> Chosen {
    let path = about.replace('\\', "/");
    let path = path
        .trim_start_matches("./")
        .trim_end_matches("/*")
        .trim_end_matches('/');
    let package = graph
        .packages
        .iter()
        .find(|p| p.name == about && !p.dir.is_empty());
    let dir = package.map_or(path, |p| p.dir.as_str());
    let mut found: Vec<usize> = Vec::new();
    let mut place = None;
    if let Some(index) = ids.iter().position(|id| id == about || id == dir) {
        found.push(index);
    } else if let Ok(file) = graph.files.binary_search_by(|f| f.as_str().cmp(dir)) {
        found.extend(home[file]);
        place = Some(dir.to_owned());
    } else if folders.contains(dir) {
        // Parts inside a wider folder, or the part around a narrower one.
        found.extend(
            (0..parts.len()).filter(|i| under(&parts[*i].dir, dir) || parts[*i].dir == dir),
        );
        if found.is_empty() {
            let inside = (0..graph.files.len()).filter(|f| under(&graph.files[*f], dir));
            let mut count: BTreeMap<usize, usize> = BTreeMap::new();
            for part in inside.filter_map(|f| home[f]) {
                *count.entry(part).or_default() += 1;
            }
            found.extend(
                count
                    .into_iter()
                    .max_by_key(|(i, n)| (*n, std::cmp::Reverse(*i)))
                    .map(|(i, _)| i),
            );
            place = Some(dir.to_owned());
        }
    } else if !about.contains(char::is_whitespace) {
        // `scheduler` for `src/core/scheduler`, when only one part is called that.
        let same: Vec<usize> = (0..parts.len())
            .filter(|i| {
                parts[*i]
                    .dir
                    .rsplit('/')
                    .next()
                    .is_some_and(|n| n.eq_ignore_ascii_case(about))
            })
            .collect();
        if same.len() == 1 {
            found = same;
        }
    }
    let named = !found.is_empty();
    Chosen {
        parts: found,
        place,
        named,
        matches: Vec::new(),
        files: Vec::new(),
    }
}

/// Words of a text, small, without the commonest.
fn terms(text: &str) -> BTreeSet<String> {
    const COMMON: &str = " the and for are with from that this what which where when how does into its has have who why can use uses used part parts component components module modules project code repository repo folder file files main defined live lives implemented handled handles responsible contains there you your is it in of to a an on or by be do as at we ";
    let mut out = BTreeSet::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        for part in crate::camel_parts(word) {
            let part = part.to_lowercase();
            if part.len() > 1 && !COMMON.contains(&format!(" {part} ")) {
                out.insert(part.trim_end_matches('s').to_owned());
            }
        }
    }
    out
}

/// The parts that a question in words is most likely about: by what the project says of them, their names, and the
/// functions Findex ranks first for the question.
#[allow(clippy::too_many_arguments)]
fn guessed(
    question: &str,
    database: &Path,
    graph: &Graph,
    parts: &[Part],
    ids: &[String],
    home: &[Option<usize>],
    folders: &BTreeSet<&str>,
    words: &Words,
) -> Result<Chosen> {
    let wanted = terms(question);
    let mut score = vec![0.0_f64; parts.len()];
    let place: BTreeMap<&str, usize> = graph
        .files
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_str(), i))
        .collect();
    let mut matches = Vec::new();
    let (likely, mut files) = crate::locate::likely_places(database, question, 60)?;
    files.truncate(MAX_FILES);
    for (rank, one) in likely.into_iter().enumerate() {
        let part = place.get(one.path.as_str()).and_then(|f| home[*f]);
        if let Some(part) = part {
            score[part] += 1.0 / (rank as f64 + 5.0);
        }
        if matches.len() < 40 {
            matches.push(Match {
                path: one.path,
                line: one.first,
                name: one.name,
                component: part.map(|p| ids[p].clone()),
            });
        }
    }
    // A word that few parts share says more.
    let texts: Vec<BTreeSet<String>> = parts
        .iter()
        .map(|part| {
            let mut own = terms(&part.dir);
            for (at, said) in &words.about {
                if at == &part.dir || under(at, &part.dir) && !part.dir.is_empty() && !part.loose {
                    own.extend(terms(at));
                    for statement in said {
                        own.extend(terms(&statement.text));
                    }
                }
            }
            own
        })
        .collect();
    for word in &wanted {
        let having: Vec<usize> = (0..parts.len())
            .filter(|i| texts[*i].contains(word))
            .collect();
        for part in &having {
            let share = 0.35 / wanted.len() as f64;
            let name = parts[*part]
                .dir
                .rsplit('/')
                .next()
                .is_some_and(|n| terms(n).contains(word));
            score[*part] += share
                * (1.0 - having.len() as f64 / (parts.len() + 1) as f64)
                * if name { 2.0 } else { 1.0 };
        }
    }
    let mut order: Vec<usize> = (0..parts.len()).filter(|i| score[*i] > 0.0).collect();
    order.sort_by(|a, b| score[*b].total_cmp(&score[*a]).then(a.cmp(b)));
    let best = order.first().map_or(0.0, |i| score[*i]);
    order.retain(|i| score[*i] >= 0.25 * best);
    order.truncate(MAX_CHOSEN);
    // A path in the question is no guess: its parts come first.
    let mut mentioned: Vec<usize> = Vec::new();
    for word in question
        .split(|c: char| c.is_whitespace() || matches!(c, '`' | '"' | '\'' | '(' | ')' | ',' | '?'))
    {
        let word = word.trim_end_matches(['.', ':', ';']);
        let quoted = question.contains(&format!("`{word}`"));
        if word.len() > 1 && (quoted || word.contains('/')) {
            let found = named(word, graph, parts, ids, home, folders).parts;
            mentioned.extend(found.into_iter().take(MAX_CHOSEN));
        }
    }
    let named = !mentioned.is_empty();
    mentioned.extend(order);
    let mut seen = BTreeSet::new();
    mentioned.retain(|part| seen.insert(*part));
    mentioned.truncate(MAX_CHOSEN);
    Ok(Chosen {
        parts: mentioned,
        place: None,
        named,
        matches,
        files,
    })
}

#[allow(clippy::too_many_arguments)]
fn component(
    graph: &Graph,
    parts: &[Part],
    index: usize,
    ids: &[String],
    home: &[Option<usize>],
    words: &Words,
    reader: &mut Reader,
    focused: bool,
    chosen: &Chosen,
) -> Result<Component> {
    let part = &parts[index];
    let package = graph
        .packages
        .iter()
        .filter(|p| under(&part.dir, &p.dir) || p.dir == part.dir)
        .max_by_key(|p| p.dir.len());
    let own = package.filter(|p| p.dir == part.dir && !part.loose);
    let at = |rest: &str| {
        if part.dir.is_empty() {
            rest.to_owned()
        } else {
            format!("{}/{rest}", part.dir)
        }
    };
    // A manifest first, then its own README and the comment that opens it, then what other documents say.
    let mut declared = own.and_then(|p| {
        let text = p
            .description
            .clone()
            .filter(|d| d.split_whitespace().count() > 1)?;
        let line = graph::body(reader.conn, &p.manifest)?
            .lines()
            .position(|l| l.contains("description"))?;
        Some(Statement {
            text,
            path: p.manifest.clone(),
            line: line as u32 + 1,
        })
    });
    let look = |names: &[&str]| {
        for name in names {
            let path = at(name);
            let found = graph::body(reader.conn, &path).and_then(|text| opening(&path, &text));
            if found.is_some() {
                return found;
            }
        }
        None
    };
    let other = words
        .about
        .get(&part.dir)
        .and_then(|all| all.first())
        .cloned();
    if !part.dir.is_empty() {
        declared = declared.or(other).or_else(|| {
            look(&[
                "README.md",
                "readme.md",
                "src/lib.rs",
                "lib.rs",
                "mod.rs",
                "__init__.py",
                "src/main.rs",
                "src/index.ts",
                "index.ts",
            ])
        });
    }

    let inside: BTreeSet<usize> = part.files.iter().copied().collect();
    let mut users: BTreeMap<(&str, usize), BTreeSet<usize>> = BTreeMap::new();
    let mut busy: BTreeMap<usize, usize> = BTreeMap::new();
    for edge in graph.edges.iter().filter(|e| inside.contains(&e.to)) {
        *busy.entry(edge.to).or_default() += 1;
        if home[edge.from] != Some(index) && !graph.tests[edge.from] {
            for name in &edge.names {
                users.entry((name, edge.to)).or_default().insert(edge.from);
            }
        }
    }
    let mut offered: Vec<_> = users
        .into_iter()
        .filter(|((name, _), _)| name.len() > 1 && *name != "default")
        .collect();
    offered.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    let mut offers: Vec<Offered> = Vec::new();
    for ((name, file), from) in offered
        .into_iter()
        .take(if focused { MAX_INTERFACE } else { 5 })
    {
        let path = &graph.files[file];
        let found = reader
            .definition(name, path, &part.dir)?
            .filter(|(p, _)| reader.live(p));
        let (path, line) = found.map_or_else(|| (path.clone(), None), |(p, l)| (p, Some(l)));
        offers.push(Offered {
            name: name.to_owned(),
            path,
            line,
            users: from.len(),
        });
    }

    let mut entries: BTreeSet<String> = graph
        .packages
        .iter()
        .flat_map(|p| &p.entries)
        .filter(|e| {
            graph
                .files
                .binary_search(e)
                .is_ok_and(|f| inside.contains(&f))
        })
        .cloned()
        .collect();
    for file in &part.files {
        let name = graph.files[*file].rsplit('/').next().unwrap_or_default();
        if matches!(
            name,
            "main.rs"
                | "__main__.py"
                | "main.py"
                | "main.ts"
                | "main.tsx"
                | "manage.py"
                | "main.go"
                | "Main.java"
                | "Program.cs"
        ) {
            entries.insert(graph.files[*file].clone());
        }
    }
    let mut external: Vec<(usize, &String)> = graph
        .external
        .iter()
        .map(|(name, all)| (all.iter().filter(|(f, _)| inside.contains(f)).count(), name))
        .filter(|(n, _)| *n > 0)
        .collect();
    external.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));

    // What it consists of: subfolders when there are several, and its busiest files.
    let mut rooms: BTreeMap<String, usize> = BTreeMap::new();
    if focused {
        let base = chosen
            .place
            .as_deref()
            .filter(|p| graph.files.binary_search_by(|f| f.as_str().cmp(p)).is_err())
            .unwrap_or(&part.dir);
        let mut base = base.to_owned();
        for _ in 0..12 {
            rooms.clear();
            for file in part
                .files
                .iter()
                .filter(|f| under(&graph.files[**f], &base))
            {
                let rest = graph.files[*file][base.len()..].trim_start_matches('/');
                if let Some((next, _)) = rest.split_once('/') {
                    let dir = if base.is_empty() {
                        next.to_owned()
                    } else {
                        format!("{base}/{next}")
                    };
                    *rooms.entry(dir).or_default() += 1;
                }
            }
            // `src/main/java/org` holds one folder after the other.
            match rooms.iter().next() {
                Some((only, count)) if rooms.len() == 1 && *count + 1 >= part.files.len() => {
                    base.clone_from(only)
                }
                _ => break,
            }
        }
    }
    let mut inside_list: Vec<Inside> = rooms
        .into_iter()
        .map(|(path, files)| Inside {
            declared: words.about.get(&path).and_then(|all| all.first()).cloned(),
            path,
            files,
        })
        .collect();
    inside_list.sort_by(|a, b| b.files.cmp(&a.files).then_with(|| a.path.cmp(&b.path)));
    inside_list.truncate(20);
    let mut central: Vec<(usize, usize)> = busy.into_iter().map(|(f, n)| (n, f)).collect();
    central.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, file) in central.into_iter().take(if focused { 8 } else { 2 }) {
        let path = graph.files[file].clone();
        inside_list.push(Inside {
            declared: words.about.get(&path).and_then(|all| all.first()).cloned(),
            path,
            files: 1,
        });
    }
    Ok(Component {
        id: ids[index].clone(),
        name: own
            .map(|p| p.name.clone())
            .unwrap_or_else(|| match part.dir.rsplit('/').next() {
                Some("") | None => "(root)".to_owned(),
                Some(name) => name.to_owned(),
            }),
        dir: part.dir.clone(),
        loose: part.loose,
        package: package.map(|p| p.name.clone()),
        files: part.files.len(),
        tests: (0..graph.files.len())
            .filter(|f| graph.tests[*f] && home[*f] == Some(index))
            .count(),
        declared,
        offers,
        entries: entries.into_iter().take(8).collect(),
        external: external
            .into_iter()
            .take(if focused { 12 } else { 4 })
            .map(|(_, name)| name.clone())
            .collect(),
        inside: inside_list,
        unread: part.files.iter().filter(|f| !graph.read[**f]).count(),
        unresolved: graph
            .missing
            .iter()
            .filter(|(f, ..)| inside.contains(f))
            .count(),
    })
}

/// Groups of nodes that all reach each other, largest first.
fn circles(count: usize, arrows: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut next = vec![Vec::new(); count];
    for (from, to) in arrows {
        next[*from].push(*to);
    }
    let reach = |from: usize| {
        let (mut seen, mut open) = (vec![false; count], vec![from]);
        while let Some(at) = open.pop() {
            for to in &next[at] {
                if !std::mem::replace(&mut seen[*to], true) {
                    open.push(*to);
                }
            }
        }
        seen
    };
    let all: Vec<Vec<bool>> = (0..count).map(reach).collect();
    let mut done = vec![false; count];
    let mut out = Vec::new();
    for a in 0..count {
        if done[a] || !all[a][a] {
            continue;
        }
        let group: Vec<usize> = (a..count).filter(|b| all[a][*b] && all[*b][a]).collect();
        for b in &group {
            done[*b] = true;
        }
        out.push(group);
    }
    out.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    out
}

impl Architecture {
    /// The answer as text of at most `budget` tokens.
    #[must_use]
    pub fn render(&self, budget: usize) -> String {
        render::render(self, budget.clamp(MIN_BUDGET, MAX_BUDGET))
    }
}
