//! Prints the segments and signals of the best files, for `validation/harness/fit_regions.py`.
//! Usage: region_signals <index.sqlite3>, one task per stdin line as a JSON string,
//! one JSON array per task.

use std::io::BufRead;

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let database = std::env::args()
        .nth(1)
        .ok_or("usage: region_signals <index.sqlite3>")?;
    for task in std::io::stdin().lock().lines() {
        let task: String = serde_json::from_str(&task?)?;
        let rows = findex_index::region_signals(std::path::Path::new(&database), &task)?;
        println!("{}", serde_json::to_string(&rows)?);
    }
    Ok(())
}
