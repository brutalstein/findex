//! Prints the file graph of a project as JSON, for the benchmarks: `arch_graph PROJECT DATABASE`.
//! `arch_graph cut` reads `[[file, ..], [[from, to], ..]]` from standard input and prints the part of each file.
#![allow(clippy::print_stdout)]

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().is_some_and(|a| a == "cut") {
        return cut();
    }
    let (Some(project), Some(database)) = (args.next(), args.next()) else {
        return Err("arch_graph PROJECT DATABASE".into());
    };
    let (project, database) = (
        std::path::PathBuf::from(project),
        std::path::PathBuf::from(database),
    );
    findex_index::synchronize_into(&project, &database)?;
    let begun = std::time::Instant::now();
    let graph = findex_index::architecture::graph_in_db(&database)?;
    let ms = begun.elapsed().as_secs_f64() * 1e3;
    let edges: Vec<_> = graph
        .edges
        .iter()
        .map(|e| {
            serde_json::json!([
                graph.files[e.from],
                graph.files[e.to],
                e.line,
                e.kind,
                e.names
            ])
        })
        .collect();
    let missing: Vec<_> = graph
        .missing
        .iter()
        .map(|(f, l, m)| serde_json::json!([graph.files[*f], l, m]))
        .collect();
    println!(
        "{}",
        serde_json::json!({"ms": ms, "files": graph.files, "tests": graph.tests, "edges": edges, "missing": missing,
            "external": graph.external.iter().map(|(k, v)| (k.clone(), v.len())).collect::<std::collections::BTreeMap<_, _>>(),
            "packages": graph.packages})
    );
    Ok(())
}

fn cut() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use findex_index::architecture::{parts_of, Edge, Graph, Kind};
    let given: (Vec<String>, Vec<(String, String)>) = serde_json::from_reader(std::io::stdin())?;
    let (mut files, pairs) = given;
    files.sort();
    let at = |name: &String| files.binary_search(name).ok();
    let edges = pairs.iter().filter_map(|(a, b)| {
        Some(Edge {
            from: at(a)?,
            to: at(b)?,
            line: 0,
            kind: Kind::Import,
            names: Vec::new(),
        })
    });
    let graph = Graph {
        edges: edges.collect(),
        tests: vec![false; files.len()],
        read: vec![true; files.len()],
        files,
        ..Graph::default()
    };
    let parts = parts_of(&graph);
    let mut out = serde_json::Map::new();
    for part in &parts {
        for file in &part.files {
            let id = format!("{}{}", part.dir, if part.loose { "/*" } else { "" });
            out.insert(graph.files[*file].clone(), id.into());
        }
    }
    println!("{}", serde_json::Value::from(out));
    Ok(())
}
