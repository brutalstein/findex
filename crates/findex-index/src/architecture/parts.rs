//! Where a project falls into parts: the cut through its folder tree that dependencies cross least.
//!
//! Folders are what the developers chose, dependencies are what the code does. Every folder is either one part or is
//! split into its subfolders and its own files, whichever gives the higher modularity (Newman 2004). Modularity adds up
//! over parts, so the best of all cuts is found exactly, from the leaves up, without chance and without a start value.

use std::collections::{BTreeMap, BTreeSet};

use super::graph::{Graph, Package};

/// Weight of the size a part would have by chance. Below 1: parts may be larger than modularity alone wants.
const GAMMA: f64 = 0.8;
/// What a split has to gain, and what it has to gain inside a declared package.
const GAIN: f64 = 0.02;
const PACKAGE_GAIN: f64 = 0.05;

/// A group of files that stand together in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The folder, without a slash at its end; empty for the project's own.
    pub dir: String,
    /// Only the files directly in the folder; its subfolders are parts of their own.
    pub loose: bool,
    /// Indexes into the graph's files, tests left out.
    pub files: Vec<usize>,
}

#[derive(Default)]
struct Folder {
    children: BTreeSet<String>,
    own: Vec<usize>,
    size: usize,
    /// Weight of the edges with both ends below, of those with both ends directly here, and of all ends below.
    inside: f64,
    flat: f64,
    ends: f64,
    own_ends: f64,
}

fn folders_of(path: &str) -> impl Iterator<Item = &str> {
    let ends = path.match_indices('/').map(|(at, _)| &path[..at]);
    std::iter::once("").chain(ends)
}

/// Is `path` in `dir` or below it?
pub(super) fn under(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

struct Cut<'a> {
    folders: BTreeMap<&'a str, Folder>,
    packages: BTreeSet<&'a str>,
    total: f64,
    count: usize,
}

impl<'a> Cut<'a> {
    fn quality(&self, inside: f64, ends: f64) -> f64 {
        let share = ends / (2.0 * self.total);
        inside / self.total - GAMMA * share * share
    }

    /// The best value at and below a folder, and the parts that give it.
    fn best(&self, dir: &'a str) -> (f64, Vec<(&'a str, bool)>) {
        let folder = &self.folders[dir];
        let whole = self.quality(folder.inside, folder.ends);
        if folder.children.is_empty() {
            return (whole, vec![(dir, false)]);
        }
        let (mut value, mut parts) = (0.0, Vec::new());
        for child in &folder.children {
            let Some((key, _)) = self.folders.get_key_value(child.as_str()) else {
                continue;
            };
            let (more, found) = self.best(key);
            value += more;
            parts.extend(found);
        }
        if !folder.own.is_empty() {
            value += self.quality(folder.flat, folder.own_ends);
            parts.push((dir, true));
        }
        let packaged = folders_of(dir)
            .chain([dir])
            .any(|d| self.packages.contains(d));
        let gain = if packaged { PACKAGE_GAIN } else { GAIN };
        // A project that would be one part is shown by its folders all the same, and declared packages stay apart.
        let whole_project = folder.size == self.count && folder.children.len() > 1;
        let split = whole_project
            || self
                .packages
                .iter()
                .filter(|p| **p != dir && under(p, dir))
                .count()
                > 1;
        if split || value > whole + gain {
            (value, parts)
        } else {
            (whole, vec![(dir, false)])
        }
    }
}

/// Cuts `chosen` files of the graph into parts, largest first.
pub(super) fn cut(graph: &Graph, chosen: &[usize], packages: &[Package]) -> Vec<Part> {
    let mut picked = vec![false; graph.files.len()];
    for file in chosen {
        picked[*file] = true;
    }
    let mut pairs = BTreeSet::new();
    for edge in graph
        .edges
        .iter()
        .filter(|e| picked[e.from] && picked[e.to])
    {
        pairs.insert((edge.from.min(edge.to), edge.from.max(edge.to)));
    }
    let mut degree = vec![0.0_f64; graph.files.len()];
    for (a, b) in &pairs {
        degree[*a] += 1.0;
        degree[*b] += 1.0;
    }
    let mut cut = Cut {
        folders: BTreeMap::new(),
        packages: packages
            .iter()
            .map(|p| p.dir.as_str())
            .filter(|d| !d.is_empty())
            .collect(),
        total: 0.0,
        count: chosen.len(),
    };
    let folder_of = |file: usize| {
        graph.files[file]
            .rsplit_once('/')
            .map_or("", |(dir, _)| dir)
    };
    for file in chosen {
        let mut parent: Option<&str> = None;
        for dir in folders_of(&graph.files[*file]) {
            cut.folders.entry(dir).or_default().size += 1;
            if let Some(above) = parent.and_then(|p| cut.folders.get_mut(p)) {
                above.children.insert(dir.to_owned());
            }
            parent = Some(dir);
        }
        if let Some(folder) = cut.folders.get_mut(folder_of(*file)) {
            folder.own.push(*file);
        }
    }
    for (a, b) in &pairs {
        // What everything uses says little about where it belongs.
        let weight = 1.0 / (degree[*a] * degree[*b]).sqrt();
        cut.total += weight;
        for (dir, other) in folders_of(&graph.files[*a]).zip(folders_of(&graph.files[*b])) {
            if dir != other {
                break;
            }
            if let Some(folder) = cut.folders.get_mut(dir) {
                folder.inside += weight;
            }
        }
        for file in [*a, *b] {
            for dir in folders_of(&graph.files[file]) {
                if let Some(folder) = cut.folders.get_mut(dir) {
                    folder.ends += weight;
                }
            }
            if let Some(folder) = cut.folders.get_mut(folder_of(file)) {
                folder.own_ends += weight;
            }
        }
        if folder_of(*a) == folder_of(*b) {
            if let Some(folder) = cut.folders.get_mut(folder_of(*a)) {
                folder.flat += weight;
            }
        }
    }
    if chosen.is_empty() {
        return Vec::new();
    }
    let folders = &cut.folders;
    cut.packages.retain(|p| folders.contains_key(p));
    cut.total = cut.total.max(f64::MIN_POSITIVE);
    let mut out: Vec<Part> = cut
        .best("")
        .1
        .into_iter()
        .map(|(dir, loose)| {
            let within = |f: &&usize| {
                if loose {
                    folder_of(**f) == dir
                } else {
                    under(&graph.files[**f], dir)
                }
            };
            Part {
                dir: dir.to_owned(),
                loose,
                files: chosen.iter().filter(within).copied().collect(),
            }
        })
        .collect();
    // `crates` with nothing but the package `crates/tool` in it is that package.
    for part in out.iter_mut().filter(|p| !p.loose) {
        let holds = |dir: &str| part.files.iter().all(|f| under(&graph.files[*f], dir));
        let inner = cut.packages.iter().filter(|d| under(d, &part.dir));
        if let Some(dir) = inner.filter(|d| holds(d)).min_by_key(|d| d.len()) {
            part.dir = (*dir).to_owned();
        }
    }
    out.sort_by(|a, b| {
        b.files
            .len()
            .cmp(&a.files.len())
            .then_with(|| (&a.dir, a.loose).cmp(&(&b.dir, b.loose)))
    });
    out
}

/// The part of each file; a test belongs to the part whose folder is nearest above it.
pub(super) fn homes(graph: &Graph, parts: &[Part]) -> Vec<Option<usize>> {
    let mut home = vec![None; graph.files.len()];
    let by_dir: BTreeMap<&str, usize> = parts
        .iter()
        .enumerate()
        .rev()
        .map(|(i, p)| (p.dir.as_str(), i))
        .collect();
    for (file, path) in graph.files.iter().enumerate() {
        let near = folders_of(path)
            .filter(|d| !d.is_empty())
            .filter_map(|d| by_dir.get(d))
            .last();
        home[file] = near.copied();
    }
    for (index, part) in parts.iter().enumerate() {
        for file in &part.files {
            home[*file] = Some(index);
        }
    }
    home
}
