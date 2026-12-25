//! Prints the functions that compete for a report with their signals, for
//! `validation/harness/fit_functions.py`.
//! Usage: function_signals <project> <index.sqlite3>, the report on stdin; one JSON array per function.

use std::io::{Read, Write};
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: function_signals <project> <index.sqlite3>";
    let (project, database) = (args.next().ok_or(usage)?, args.next().ok_or(usage)?);
    let mut task = String::new();
    std::io::stdin().read_to_string(&mut task)?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for row in findex_index::function_signals(Path::new(&project), Path::new(&database), &task)? {
        writeln!(out, "{}", serde_json::to_string(&row)?)?;
    }
    Ok(())
}
