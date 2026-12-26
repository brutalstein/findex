//! Answers architecture questions for the benchmarks: `arch PROJECT DATABASE BUDGET [ABOUT]`; `parts` as the budget prints the assignment;
//! `ask` answers lines of `BUDGET,BUDGET..<tab>QUESTION` from standard input with the milliseconds and one text per budget.
#![allow(clippy::print_stdout)]

use findex_index::architecture::{architecture_in_db, graph_in_db, parts_of, Request};

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [project, database, budget, about @ ..] = args.as_slice() else {
        return Err("arch PROJECT DATABASE BUDGET [ABOUT]".into());
    };
    let (project, database) = (
        std::path::PathBuf::from(project),
        std::path::PathBuf::from(database),
    );
    findex_index::synchronize_into(&project, &database)?;
    if budget == "parts" {
        let begun = std::time::Instant::now();
        let graph = graph_in_db(&database)?;
        let parts = parts_of(&graph);
        let ms = begun.elapsed().as_secs_f64() * 1e3;
        let mut out = serde_json::Map::new();
        for part in &parts {
            let id = if part.loose {
                format!("{}/*", part.dir)
            } else {
                part.dir.clone()
            };
            for file in &part.files {
                out.insert(graph.files[*file].clone(), id.clone().into());
            }
        }
        println!("{}", serde_json::json!({"ms": ms, "parts": out}));
        return Ok(());
    }
    if budget == "ask" {
        for line in std::io::stdin().lines() {
            let line = line?;
            let (budget, about) = line.split_once('\t').unwrap_or((&line, ""));
            let request = Request {
                about: Some(about.to_owned()),
                ..Request::default()
            };
            let begun = std::time::Instant::now();
            let answer = architecture_in_db(&project, &database, &request)?;
            let ms = begun.elapsed().as_secs_f64() * 1e3;
            let texts = budget.split(',').map(|b| Ok(answer.render(b.parse()?)));
            let texts = texts.collect::<Result<Vec<_>, std::num::ParseIntError>>()?;
            println!("{}", serde_json::json!([ms, texts]));
        }
        return Ok(());
    }
    let request = Request {
        about: about.first().cloned(),
        ..Request::default()
    };
    let answer = architecture_in_db(&project, &database, &request)?;
    print!("{}", answer.render(budget.parse()?));
    Ok(())
}
