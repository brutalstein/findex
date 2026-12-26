//! Which file needs which: one row per source file and target, each with the line that says so.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use findex_semantics::project::Project;
use findex_semantics::Source;
use rusqlite::Connection;

use super::imports::{self, Crates, Kind, Target};
use crate::context::{is_code_path, is_test_path};
use crate::Result;

/// Folders of a manifest and what it declares there.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Package {
    pub dir: String,
    pub name: String,
    pub manifest: String,
    /// Its own words on what it is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Files that the manifest names as what others run or load.
    pub entries: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub line: u32,
    pub kind: Kind,
    pub names: Vec<String>,
}

/// The source files of a project, what they need, and the packages they stand in.
#[derive(Debug, Default)]
pub struct Graph {
    pub files: Vec<String>,
    pub tests: Vec<bool>,
    pub edges: Vec<Edge>,
    /// Packages from elsewhere and the files that name them, with the line.
    pub external: BTreeMap<String, Vec<(usize, u32)>>,
    /// Statements that seem to mean this project and lead to no indexed file.
    pub missing: Vec<(usize, u32, String)>,
    pub packages: Vec<Package>,
    /// Files whose needs are read; of the others only the place in the tree is known.
    pub read: Vec<bool>,
    /// Changes whenever an indexed file does.
    pub snapshot: String,
}

struct Texts<'a> {
    conn: &'a Connection,
    paths: Vec<String>,
}

impl Source for Texts<'_> {
    fn paths(&self) -> Vec<String> {
        self.paths.clone()
    }

    fn read(&self, path: &str) -> Option<String> {
        body(self.conn, path)
    }
}

pub(super) fn body(conn: &Connection, path: &str) -> Option<String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT d.body FROM docs d JOIN files f ON f.id = d.rowid WHERE f.path = ?1",
        )
        .ok()?;
    stmt.query_row([path], |row| row.get(0)).ok()
}

fn is_script(path: &str) -> bool {
    [".vue", ".svelte", ".astro"]
        .iter()
        .any(|e| path.ends_with(e))
        || !path.ends_with(".py") && !path.ends_with(".pyi") && findex_semantics::supported(path)
}

fn reads(path: &str) -> bool {
    is_script(path) || path.ends_with(".rs") || findex_semantics::supported(path)
}

impl Graph {
    pub fn read(conn: &Connection) -> Result<Self> {
        let mut stmt = conn.prepare("SELECT path, hash FROM files ORDER BY path")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut hasher = blake3::Hasher::new();
        let mut paths = Vec::new();
        for row in rows {
            let (path, hash) = row?;
            hasher
                .update(path.as_bytes())
                .update(&[0])
                .update(hash.as_bytes())
                .update(&[0]);
            paths.push(path);
        }
        let snapshot = hasher.finalize().to_hex()[..16].to_owned();
        let texts = Texts { conn, paths };
        let project = Project::new(&texts);
        let everything: HashSet<&str> = texts.paths.iter().map(String::as_str).collect();
        let has = |path: &str| everything.contains(path);
        let manifests: BTreeMap<String, String> = texts
            .paths
            .iter()
            .filter(|p| {
                matches!(
                    p.rsplit('/').next(),
                    Some("Cargo.toml" | "package.json" | "pyproject.toml" | "setup.cfg" | "go.mod")
                )
            })
            .filter_map(|p| Some((p.clone(), texts.read(p)?)))
            .collect();
        let crates = Crates::new(&manifests, &has);
        let files: Vec<String> = texts
            .paths
            .iter()
            .filter(|p| is_code_path(p) || is_script(p))
            .cloned()
            .collect();
        let place: BTreeMap<&str, usize> = files
            .iter()
            .enumerate()
            .map(|(i, p)| (p.as_str(), i))
            .collect();
        let mut graph = Graph {
            tests: files.iter().map(|p| is_test_path(p)).collect(),
            read: files.iter().map(|p| reads(p)).collect(),
            packages: packages(&manifests, &has),
            snapshot,
            ..Graph::default()
        };
        for (from, path) in files.iter().enumerate().filter(|(_, p)| reads(p)) {
            let Some(text) = texts.read(path) else {
                continue;
            };
            let rust = path.ends_with(".rs");
            let found = if rust {
                imports::rust(&text, &crates.names)
            } else if is_script(path) {
                imports::script(path, &text)
            } else {
                imports::python(&text)
            };
            // The first statement that leads there speaks for the rest; their names are kept.
            let mut to: BTreeMap<usize, Edge> = BTreeMap::new();
            for import in &found {
                let targets = if rust {
                    let target = crates.resolve(path, &import.module, &has);
                    target
                        .map(|t| (t, import.names.clone()))
                        .into_iter()
                        .collect()
                } else {
                    imports::targets(&project, path, import)
                };
                for (target, names) in targets {
                    match target {
                        Target::File(file) => {
                            let Some(target) =
                                place.get(file.as_str()).copied().filter(|t| *t != from)
                            else {
                                continue;
                            };
                            let edge = to.entry(target).or_insert_with(|| Edge {
                                from,
                                to: target,
                                line: import.line,
                                kind: import.kind,
                                names: Vec::new(),
                            });
                            if import.kind < edge.kind {
                                (edge.kind, edge.line) = (import.kind, import.line);
                            }
                            for name in names {
                                if !edge.names.contains(&name) {
                                    edge.names.push(name);
                                }
                            }
                        }
                        Target::Package(name) => {
                            let users = graph.external.entry(name).or_default();
                            if users.last().is_none_or(|u| u.0 != from) {
                                users.push((from, import.line));
                            }
                        }
                        Target::Missing => {
                            graph
                                .missing
                                .push((from, import.line, import.module.clone()))
                        }
                    }
                }
            }
            graph.edges.extend(to.into_values());
        }
        graph.files = files;
        Ok(graph)
    }
}

/// Packages that a manifest declares, by folder.
fn packages(manifests: &BTreeMap<String, String>, has: &dyn Fn(&str) -> bool) -> Vec<Package> {
    let mut out: Vec<Package> = Vec::new();
    for (path, text) in manifests {
        let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
        let at = |rest: &str| findex_semantics::project::join(dir, rest).filter(|p| has(p));
        let (mut name, mut description, mut entries) = (None, None, BTreeSet::new());
        if file == "package.json" {
            let data: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
            let word = |key: &str| data.get(key).and_then(|v| v.as_str()).map(str::to_owned);
            (name, description) = (word("name"), word("description"));
            let bins = match data.get("bin") {
                Some(serde_json::Value::Object(all)) => {
                    all.values().filter_map(|v| v.as_str()).collect()
                }
                Some(serde_json::Value::String(one)) => vec![one.as_str()],
                _ => Vec::new(),
            };
            let main = ["main", "module", "types"]
                .iter()
                .filter_map(|k| data.get(k)?.as_str());
            for entry in bins.into_iter().chain(main) {
                entries.extend(at(entry));
            }
        } else if file == "go.mod" {
            name = text
                .lines()
                .find_map(|l| l.strip_prefix("module "))
                .map(|n| n.trim().to_owned());
        } else {
            for (section, key, value) in imports::toml(text) {
                let one = || imports::quoted(&value).into_iter().next();
                match (section.as_str(), key.as_str()) {
                    ("package" | "project" | "tool.poetry", "name") => name = name.or_else(one),
                    ("package" | "project" | "tool.poetry", "description") => {
                        description = description.or_else(one)
                    }
                    ("metadata", "name") => name = name.or(Some(value.trim().to_owned())),
                    ("metadata", "description") => {
                        description = description.or(Some(value.trim().to_owned()))
                    }
                    ("bin" | "lib", "path") => entries.extend(one().and_then(|p| at(&p))),
                    ("project.scripts" | "tool.poetry.scripts", _) => {
                        let module = one().unwrap_or_default();
                        let module = module
                            .split(':')
                            .next()
                            .unwrap_or_default()
                            .replace('.', "/");
                        for base in ["", "src/"] {
                            for end in [".py", "/__init__.py", "/__main__.py"] {
                                entries.extend(at(&format!("{base}{module}{end}")));
                            }
                        }
                    }
                    _ => {}
                }
            }
            if file == "Cargo.toml" && name.is_some() {
                entries.extend(["src/main.rs", "src/lib.rs"].iter().filter_map(|p| at(p)));
            }
        }
        let name = name.filter(|n| !n.is_empty() && n.len() < 120);
        let Some(name) = name.or_else(|| {
            dir.rsplit('/')
                .next()
                .filter(|d| !d.is_empty())
                .map(str::to_owned)
        }) else {
            continue;
        };
        if let Some(known) = out.iter_mut().find(|p| p.dir == dir) {
            known.description = known.description.take().or(description);
            known.entries.extend(entries);
            continue;
        }
        out.push(Package {
            dir: dir.to_owned(),
            name,
            manifest: path.clone(),
            description,
            entries: entries.into_iter().collect(),
        });
    }
    out
}
