//! Writes every link of a project as JSON, in the shape `validation/harness/relations_bench.py` grades.
//! Usage: links <project> <out.json> [only paths with this text]; LINKS_TRACE=1 names each file as it starts
//!        LINKS_WITHOUT=types|library|narrowing|resolver|choice leaves that part out: `resolver` links a name to every definition
//!        of that name, `choice` only where there is just one
//!        links <project> - <path> <line>: what is known about the names on one line

use findex_semantics::{supported, LinkKind, Place, Program, Source, Without};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

struct Tree {
    root: PathBuf,
    paths: Vec<String>,
}

impl Source for Tree {
    fn paths(&self) -> Vec<String> {
        self.paths.clone()
    }
    fn read(&self, path: &str) -> Option<String> {
        String::from_utf8(fs::read(self.root.join(path)).ok()?).ok()
    }
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if kind.is_dir() && name != ".git" && name != "node_modules" {
            walk(root, &entry.path(), out);
        } else if kind.is_file() && (supported(&name) || name.ends_with(".json")) {
            if entry.metadata().is_ok_and(|m| m.len() > 1024 * 1024) {
                continue;
            }
            if let Ok(path) = entry.path().strip_prefix(root) {
                out.push(path.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let root = PathBuf::from(args.get(1).ok_or("project")?);
    let mut paths = Vec::new();
    walk(&root, &root, &mut paths);
    paths.sort();
    let tree = std::rc::Rc::new(Tree { root, paths });
    let start = Instant::now();
    let left_out = std::env::var("LINKS_WITHOUT").unwrap_or_default();
    let without = Without {
        types: left_out == "types",
        library: left_out == "library",
        narrowing: left_out == "narrowing",
    };
    let mut program = Program::reduced(tree.clone(), without);
    let mut namesakes: HashMap<String, Vec<Place>> = HashMap::new();
    let by_name = left_out == "resolver" || left_out == "choice";
    if by_name {
        for path in tree.paths.iter().filter(|p| supported(p)) {
            for at in program.definitions_in(path) {
                let place = program.place(at);
                namesakes.entry(place.name.clone()).or_default().push(place);
            }
        }
        if left_out == "choice" {
            namesakes.retain(|_, all| all.len() == 1);
        }
    }
    if let (Some(path), Some(line)) = (args.get(3), args.get(4).and_then(|l| l.parse().ok())) {
        println!("{}", program.probe(path, line));
        return Ok(());
    }
    let (mut links, mut open) = (Vec::new(), Vec::new());
    let mut counts = std::collections::BTreeMap::new();
    let mut slowest: Vec<(u128, String)> = Vec::new();
    for path in tree.paths.iter().filter(|p| supported(p)) {
        if args
            .get(3)
            .is_some_and(|only| !path.contains(only.as_str()))
        {
            continue;
        }
        let begun = Instant::now();
        if std::env::var_os("LINKS_TRACE").is_some() {
            eprintln!("{path}");
        }
        for link in program.links(path, &|_| true) {
            *counts
                .entry(format!("{:?} {:?}", link.kind, link.status))
                .or_insert(0) += 1;
            let kind = match link.kind {
                LinkKind::Call => "call",
                LinkKind::Reference => "ref",
                LinkKind::Type => "type",
                LinkKind::Base => "base",
                LinkKind::Override => "override",
                LinkKind::Import => "import",
            };
            if link.to.is_empty() && link.kind == LinkKind::Call {
                let status = format!("{:?}", link.status);
                open.push(serde_json::json!([
                    link.path,
                    link.line,
                    link.column,
                    link.name,
                    status
                ]));
            }
            let from = link.from.as_ref().map_or(0, |f| f.line);
            let same = namesakes.get(&link.name).map_or(&[][..], |all| all);
            for to in if by_name { same } else { &link.to[..] } {
                links.push(serde_json::json!([
                    kind,
                    link.path,
                    link.line,
                    link.column,
                    link.name,
                    from,
                    to.path,
                    to.line,
                    to.end_line,
                    to.name,
                    "inferred"
                ]));
            }
        }
        slowest.push((begun.elapsed().as_millis(), path.clone()));
    }
    if std::env::var_os("LINKS_TRACE").is_some() {
        for file in program.files.iter().filter(|f| f.has_errors) {
            eprintln!("does not parse in full: {}", file.path);
        }
    }
    slowest.sort_by(|a, b| b.cmp(a));
    slowest.truncate(3);
    println!(
        "{:.2} s, {} out of budget, {counts:?} {slowest:?}",
        start.elapsed().as_secs_f64(),
        program.exhausted
    );
    fs::write(
        args.get(2).ok_or("output")?,
        serde_json::to_vec(&serde_json::json!({ "links": links, "open": open }))?,
    )?;
    Ok(())
}

fn main() {
    let worker = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| run().map_err(|e| e.to_string()));
    match worker.map(|w| w.join()) {
        Ok(Ok(Ok(()))) => {}
        other => {
            eprintln!("{other:?}");
            std::process::exit(1);
        }
    }
}
