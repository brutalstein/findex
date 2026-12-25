//! Prints the stems of a report and of some functions, for `validation/harness/fit_functions.py`.
//! Usage: function_words <index.sqlite3>, `{"task": …, "spans": [[path, first, last], …]}` on
//! stdin; one JSON array of stems and counts per span, then one for the report.

use std::io::Write;

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let database = std::env::args()
        .nth(1)
        .ok_or("usage: function_words <index.sqlite3>")?;
    let asked: serde_json::Value = serde_json::from_reader(std::io::stdin().lock())?;
    let task = asked["task"].as_str().ok_or("task")?;
    let spans: Vec<(String, usize, usize)> = serde_json::from_value(asked["spans"].clone())?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for row in findex_index::function_words(std::path::Path::new(&database), task, &spans)? {
        writeln!(out, "{}", serde_json::to_string(&row)?)?;
    }
    Ok(())
}
