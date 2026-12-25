//! Prints what the names in some files are bound to, for `validation/harness/fit_functions.py`.
//! Usage: function_links <project> <index.sqlite3>, a JSON array of paths on stdin; one JSON
//! array per link: path, line, kind, status, and the path and line of every target.

use std::io::Write;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: function_links <project> <index.sqlite3>";
    let (project, database) = (args.next().ok_or(usage)?, args.next().ok_or(usage)?);
    let files: Vec<String> = serde_json::from_reader(std::io::stdin().lock())?;
    let links = findex_index::semantic::ask(
        Path::new(&project),
        Path::new(&database),
        None,
        move |program| {
            let all = files.iter().flat_map(|path| program.links(path, &|_| true));
            all.collect::<Vec<_>>()
        },
    )?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for link in links {
        let to: Vec<_> = link.to.iter().map(|p| (&p.path, p.line, p.kind)).collect();
        let row = (
            &link.path,
            link.line,
            link.kind,
            link.status,
            to,
            &link.name,
        );
        writeln!(out, "{}", serde_json::to_string(&row)?)?;
    }
    Ok(())
}
