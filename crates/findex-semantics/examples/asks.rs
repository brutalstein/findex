//! Compares the answer to "who calls this?", which reads only files that can name it, with the links of the whole project.
//! Usage: asks <project> <every nth definition>

use findex_semantics::{query::Tier, supported, At, LinkKind, Program, Source};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

struct Tree {
    texts: BTreeMap<String, String>,
}

impl Source for Tree {
    fn paths(&self) -> Vec<String> {
        self.texts.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> Option<String> {
        self.texts.get(path).cloned()
    }
    fn containing(&self, word: &str) -> Vec<String> {
        let holds = |text: &str| {
            text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                .any(|w| w == word)
        };
        let all = self.texts.iter().filter(|(p, _)| supported(p));
        all.filter(|(_, t)| holds(t))
            .map(|(p, _)| p.clone())
            .collect()
    }
}

fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (path, name) = (
            entry.path(),
            entry.file_name().to_string_lossy().into_owned(),
        );
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && name != ".git" && name != "node_modules" {
            walk(root, &path, out);
        } else if kind.is_file() && (supported(&name) || name.ends_with(".json")) {
            if let (Ok(short), Ok(text)) = (path.strip_prefix(root), std::fs::read_to_string(&path))
            {
                if text.len() <= 512 * 1024 {
                    out.insert(short.to_string_lossy().replace('\\', "/"), text);
                }
            }
        }
    }
}

type Site = (String, u32, u32);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let root = PathBuf::from(&args[1]);
    let every: usize = args.get(2).and_then(|n| n.parse().ok()).unwrap_or(1);
    let mut texts = BTreeMap::new();
    walk(&root, &root, &mut texts);
    let tree = Rc::new(Tree { texts });
    let mut program = Program::new(tree.clone());
    let mut all: HashMap<(String, u32, u32), BTreeSet<Site>> = HashMap::new();
    for path in tree.paths().iter().filter(|p| supported(p)) {
        for link in program.links(path, &|_| true) {
            if link.kind == LinkKind::Call {
                for to in &link.to {
                    let site = (link.path.clone(), link.line, link.column);
                    let key = (to.path.clone(), to.line, to.column);
                    all.entry(key).or_default().insert(site);
                }
            }
        }
    }
    let mut keys: Vec<_> = all.keys().cloned().collect();
    keys.sort();
    let mut fresh = Program::new(tree);
    let (mut asked, mut wanted, mut found, mut extra, mut capped) = (0, 0, 0, 0, 0);
    let mut times = Vec::new();
    for key in keys.iter().step_by(every) {
        let Some(at): Option<At> = fresh.definition_at(&key.0, key.1) else {
            println!("no definition at {key:?}");
            continue;
        };
        let begun = Instant::now();
        let answer = fresh.incoming(at);
        times.push(begun.elapsed().as_micros());
        let sites: BTreeSet<Site> = answer
            .relations
            .iter()
            .filter(|r| r.link.kind == LinkKind::Call && r.tier == Tier::Inferred)
            .map(|r| (r.link.path.clone(), r.link.line, r.link.column))
            .collect();
        let truth = &all[key];
        asked += 1;
        capped += usize::from(answer.capped);
        wanted += truth.len();
        found += truth.intersection(&sites).count();
        extra += sites.difference(truth).count();
        if let Some(more) = sites.difference(truth).next() {
            println!("more {key:?} at {more:?}");
        }
        if answer.capped {
            println!(
                "capped {key:?} {} of {} under {:?}",
                truth.intersection(&sites).count(),
                truth.len(),
                answer.names
            );
        }
        if let (Some(lost), false) = (truth.difference(&sites).next(), answer.capped) {
            println!("lost {key:?} at {lost:?}");
        }
    }
    times.sort_unstable();
    let at = |p: usize| times.get(times.len() * p / 100).copied().unwrap_or(0) as f64 / 1000.0;
    println!(
        "{asked} definitions, {wanted} calls, {found} found, {extra} more, {capped} capped; ms p50 {:.1} p95 {:.1} p99 {:.1}",
        at(50), at(95), at(99)
    );
}
