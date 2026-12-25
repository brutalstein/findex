//! Prints the context report for one task against an existing index, for `validation/harness`.
//! Usage: context_at <project> <index.sqlite3> <budget tokens>, the task on stdin.

use std::io::Read;

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let usage = "usage: context_at <project> <index.sqlite3> <budget tokens>";
    let mut args = std::env::args().skip(1);
    let mut next = || args.next().ok_or(usage);
    let (project, database, budget) = (next()?, next()?, next()?.parse()?);
    let mut task = String::new();
    std::io::stdin().read_to_string(&mut task)?;
    let report = findex_index::context_in_db(
        project.as_ref(),
        database.as_ref(),
        &task,
        budget,
        findex_index::SyncStats::default(),
    )?;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}
