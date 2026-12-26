//! Answers the questions of `validation/harness/hops_bench.py` with the search itself, to compare ways of searching.
//! Usage: ways <project> <questions.jsonl> <out.json> cheaper|turns|forward|backward [nodes] [work] [plain]
//! `plain` looks for every kind of step at once instead of the surest kind first.

use findex_semantics::walk::{Bounds, Search, Via, Walker};
use findex_semantics::{supported, Program, Source};
use std::collections::BTreeMap;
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

fn main() {
    // As deep as the thread the product asks on.
    let asked = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(run);
    if asked.is_ok_and(|t| t.join().is_err()) {
        std::process::exit(1);
    }
}

fn run() {
    let args: Vec<String> = std::env::args().collect();
    let root = PathBuf::from(&args[1]);
    let mut texts = BTreeMap::new();
    walk(&root, &root, &mut texts);
    let mut program = Program::new(Rc::new(Tree { texts }));
    let search = match args[4].as_str() {
        "turns" => Search::Turns,
        "forward" => Search::Forward,
        "backward" => Search::Backward,
        _ => Search::Cheaper,
    };
    let number = |i: usize, or: u64| args.get(i).and_then(|n| n.parse().ok()).unwrap_or(or);
    let bounds = Bounds {
        depth: 5,
        nodes: number(5, 400) as usize,
        work: number(6, 4_000_000),
        ways: 1,
    };
    let plain = args.get(7).is_some_and(|w| w == "plain");
    let text = std::fs::read_to_string(&args[2]).unwrap_or_default();
    let mut out = serde_json::Map::new();
    for task in text
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
    {
        let begun = Instant::now();
        let before = program.spent_so_far();
        let mut at = |end: &str| {
            let (path, line) = (task[end][0].as_str()?, task[end][1].as_u64()?);
            program.definition_at(path, line as u32)
        };
        let (Some(from), Some(to)) = (at("from"), at("to")) else {
            continue;
        };
        let mut walker = Walker::new(&mut program, bounds.work);
        let found = match plain {
            true => walker.connect_plain(&[from], &[to], &Via::ALL, search, &bounds),
            false => walker.connect(&[from], &[to], &Via::ALL, search, &bounds),
        };
        drop(walker);
        let place = |at| {
            let p = program.place(at);
            serde_json::json!([p.path, p.line])
        };
        let paths: Vec<Vec<serde_json::Value>> = found
            .ways
            .iter()
            .map(|way| {
                way.iter()
                    .map(|h| serde_json::json!([place(h.from), place(h.to), h.via, h.tier]))
                    .collect()
            })
            .collect();
        let id = task["id"].as_str().unwrap_or_default().to_owned();
        out.insert(
            id,
            serde_json::json!({
                "paths": paths, "open": found.capped || !found.leads.is_empty(), "capped": found.capped,
                "ms": begun.elapsed().as_micros() as f64 / 1000.0, "visited": found.visited,
                "work": program.spent_so_far() - before,
            }),
        );
    }
    let _ = std::fs::write(&args[3], serde_json::Value::Object(out).to_string());
}
