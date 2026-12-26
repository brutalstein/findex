//! Prints the file graph of a project as JSON, for the benchmarks: `arch_graph PROJECT DATABASE`.
#![allow(clippy::print_stdout)]

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = std::env::args().skip(1);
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
