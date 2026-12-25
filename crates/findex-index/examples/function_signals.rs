//! Prints the functions that compete for a report with their signals, for
//! `validation/harness/fit_functions.py`.
//! Usage: function_signals <index.sqlite3>, the report on stdin; one JSON array per function.

use std::io::{Read, Write};

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let database = std::env::args()
        .nth(1)
        .ok_or("usage: function_signals <index.sqlite3>")?;
    let mut task = String::new();
    std::io::stdin().read_to_string(&mut task)?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for f in findex_index::function_signals(std::path::Path::new(&database), &task)? {
        let row = (&f.path, f.first, f.last, &f.name, f.file, &f.signals[..]);
        writeln!(out, "{}", serde_json::to_string(&row)?)?;
    }
    Ok(())
}
