//! Prints the ranking signals of every candidate file, for `validation/harness/fit_ranker.py`.
//! Usage: rank_signals <index.sqlite3>, one task per stdin line (a JSON string when it has
//! line breaks), one JSON array per task.

use std::io::BufRead;

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let database = std::env::args()
        .nth(1)
        .ok_or("usage: rank_signals <index.sqlite3>")?;
    for task in std::io::stdin().lock().lines() {
        let line = task?;
        let task = serde_json::from_str(&line).unwrap_or(line);
        let rows = findex_index::rank_signals(std::path::Path::new(&database), &task)?;
        println!("{}", serde_json::to_string(&rows)?);
    }
    Ok(())
}
