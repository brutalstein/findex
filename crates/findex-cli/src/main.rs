#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![warn(clippy::all)]

mod look;

use std::env;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

fn main() {
    if let Err(err) = run() {
        eprintln!("findex: {err}");
        process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = env::args_os().skip(1);
    let command = args.next().unwrap_or_else(|| OsString::from("help"));
    let cwd = env::current_dir()?;
    let project = findex_core::project_root(&cwd)?;
    match command.to_string_lossy().as_ref() {
        "help" | "--help" | "-h" => print_help(),
        "--version" | "version" => println!("findex {}", env!("CARGO_PKG_VERSION")),
        "claude" => launch_claude(args.collect())?,
        "index" => {
            let stats = findex_index::synchronize(&project)?;
            findex_index::embed(&project)?;
            println!(
                "Indexed {} changed, {} unchanged, {} removed, {} skipped (examined {})",
                stats.indexed, stats.unchanged, stats.removed, stats.skipped, stats.examined
            );
            if stats.cloud_only > 0 {
                println!(
                    "{} cloud-only files were not downloaded or indexed; make them available offline to include them",
                    stats.cloud_only
                );
            }
        }
        "look" => {
            let args: Vec<_> = args.map(|a| a.to_string_lossy().into_owned()).collect();
            look::run(&args)?;
        }
        "overview" => {
            if args.next().is_some() {
                return Err("usage: findex overview".into());
            }
            let report = findex_index::overview(&project)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        "index-check" => {
            if args.next().is_some() {
                return Err("usage: findex index-check".into());
            }
            let health = findex_index::verify_index(&project)?;
            println!(
                "Index integrity: {} (schema {}, {} files, {} documents)",
                health.status, health.schema, health.files, health.documents
            );
        }
        "refresh" => {
            let paths: Vec<PathBuf> = args.map(PathBuf::from).collect();
            if paths.is_empty() {
                return Err("usage: findex refresh <known-relative-path> ...".into());
            }
            let report = findex_index::refresh_known_paths(&project, &paths)?;
            println!(
                "Refreshed {} changed, {} unchanged, {} removed; {} unknown (full index required)",
                report.sync.indexed,
                report.sync.unchanged,
                report.sync.removed,
                report.unknown_paths
            );
        }
        "symbols" => {
            let relative = args
                .next()
                .ok_or("usage: findex symbols <project-relative-file>")?;
            if args.next().is_some() {
                return Err("usage: findex symbols <project-relative-file>".into());
            }
            let relative = PathBuf::from(relative);
            match findex_index::inspect_indexed_file(&project, &relative)? {
                Some(result) => {
                    println!(
                        "Language: {}; syntax errors: {}; truncated: {}",
                        result.language, result.has_syntax_errors, result.truncated
                    );
                    for symbol in result.symbols {
                        println!(
                            "{}:{}-{} [{}] {}",
                            relative.display(),
                            symbol.start_line,
                            symbol.end_line,
                            symbol.kind,
                            symbol.name
                        );
                    }
                }
                None => println!("Syntax extraction unavailable for this file type"),
            }
        }
        "find-symbol" => {
            let name = args
                .next()
                .ok_or("usage: findex find-symbol <exact-name>")?
                .to_string_lossy()
                .into_owned();
            if name.is_empty() || args.next().is_some() {
                return Err("usage: findex find-symbol <exact-name>".into());
            }
            let result = findex_index::search_symbols(&project, &name, 20)?;
            for symbol in &result.hits {
                println!(
                    "{}:{}-{} [{}] {} ({})",
                    symbol.path,
                    symbol.start_line,
                    symbol.end_line,
                    symbol.kind,
                    symbol.name,
                    symbol.language
                );
            }
            println!(
                "{} definitions; {} stale discarded",
                result.hits.len(),
                result.stale_results_discarded
            );
            if result.truncated {
                eprintln!(
                    "Symbol search truncated; additional matching candidates were not verified"
                );
            }
        }
        "search" => {
            let query = args
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            if query.trim().is_empty() {
                return Err("usage: findex search <search terms>".into());
            }
            let result = findex_index::search(&project, &query, 10)?;
            for hit in &result.hits {
                println!("{}:{}  {}", hit.path, hit.line, hit.excerpt);
            }
            println!(
                "{} hits; {} changed; {} stale discarded",
                result.hits.len(),
                result.sync.indexed,
                result.stale_results_discarded
            );
        }
        "rank" => {
            let query = args
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            if query.trim().is_empty() {
                return Err("usage: findex rank <search terms>".into());
            }
            let report = findex_index::rank(&project, &query, 10)?;
            for hit in &report.hits {
                println!(
                    "{}:{}  score={:.3}  {}",
                    hit.path, hit.line, hit.score, hit.reason
                );
            }
            println!(
                "{} returned / {} candidates; query: {}",
                report.returned, report.total_candidates, report.query
            );
        }
        "benchmark" => {
            let query = args
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            if query.trim().is_empty() {
                return Err("usage: findex benchmark <search terms>".into());
            }
            let report = findex_index::rank(&project, &query, 10)?;
            println!(
                "Benchmark: query='{}', candidates={}, returned={}, top_score={:.3}",
                report.query,
                report.total_candidates,
                report.returned,
                report.hits.first().map(|h| h.score).unwrap_or(0.0)
            );
            for (i, hit) in report.hits.iter().enumerate() {
                println!(
                    "  #{}: {}  score={:.3}  {}",
                    i + 1,
                    hit.path,
                    hit.score,
                    hit.reason
                );
            }
        }
        "blast-radius" => {
            let relative = args
                .next()
                .ok_or("usage: findex blast-radius <relative-file> [depth:1-3]")?;
            let depth = match args.next() {
                Some(s) => s.to_string_lossy().parse::<usize>()?,
                None => 1,
            };
            if depth == 0 || depth > 3 || args.next().is_some() {
                return Err("usage: findex blast-radius <relative-file> [depth:1-3]".into());
            }
            let found = findex_relations::blast_radius(&project, Path::new(&relative), depth, 32)?;
            println!(
                "Blast radius for {} (depth {}): {} impacted files",
                found.changed_file,
                depth,
                found.hits.len()
            );
            for hit in &found.hits {
                println!(
                    "  {}:{} <= {}:{} [depth {}] {} ({})",
                    hit.path,
                    hit.referenced_at_line,
                    hit.definition_path,
                    hit.definition_line,
                    hit.depth,
                    hit.interpretation,
                    hit.provenance
                );
            }
            if found.truncated {
                eprintln!("Blast radius results were truncated");
            }
            if found.stale_evidence_discarded > 0 {
                eprintln!(
                    "Discarded {} stale reference files",
                    found.stale_evidence_discarded
                );
            }
        }
        "context" => {
            let mut budget = 2000;
            let mut as_json = false;
            let mut words = Vec::new();
            while let Some(arg) = args.next() {
                match arg.to_string_lossy().as_ref() {
                    "--budget" => {
                        budget = args
                            .next()
                            .ok_or("--budget needs a number")?
                            .to_string_lossy()
                            .parse()?;
                    }
                    "--json" => as_json = true,
                    word => words.push(word.to_string()),
                }
            }
            let task = words.join(" ");
            if task.trim().is_empty() {
                return Err("usage: findex context [--budget N] [--json] <task>".into());
            }
            let report = findex_index::context(&project, &task, budget)?;
            if as_json {
                println!("{}", serde_json::to_string(&report)?);
            } else {
                print!("{}", report.render());
            }
        }
        "locate" => locate(&project, args.map(|a| a.to_string_lossy().into_owned()))?,
        "architecture" => architecture(&project, args.map(|a| a.to_string_lossy().into_owned()))?,
        "investigate" => investigate(&project, args.map(|a| a.to_string_lossy().into_owned()))?,
        "trace" => trace(&project, args.map(|a| a.to_string_lossy().into_owned()))?,
        "graph-import-scip" => {
            let file = args
                .next()
                .ok_or("usage: findex graph-import-scip <index.scip>")?;
            if args.next().is_some() {
                return Err("usage: findex graph-import-scip <index.scip>".into());
            }
            let imported = findex_relations::import_scip(&project, Path::new(&file))?;
            println!(
                "Imported {} files, {} definitions, {} references ({})",
                imported.documents, imported.definitions, imported.references, imported.source
            );
        }
        "graph-import-lsp" => {
            let file = args
                .next()
                .ok_or("usage: findex graph-import-lsp <captured.json>")?;
            if args.next().is_some() {
                return Err("usage: findex graph-import-lsp <captured.json>".into());
            }
            let metadata = std::fs::metadata(&file)?;
            if metadata.len() > 16 * 1024 * 1024 {
                return Err("LSP capture exceeds 16 MiB".into());
            }
            let json = std::fs::read_to_string(file)?;
            let imported = findex_relations::import_lsp_snapshot(&project, &json)?;
            println!(
                "Imported {} files, {} definitions, {} references ({})",
                imported.documents, imported.definitions, imported.references, imported.source
            );
        }
        "graph-symbol" => {
            const USAGE: &str = "usage: findex graph-symbol <symbol-id> | --at <relative-file> <line:1-based> <UTF-8-column:0-based>";
            let symbol = args.next().ok_or(USAGE)?.to_string_lossy().into_owned();
            if symbol == "--at" {
                let path = args.next().ok_or(USAGE)?;
                let line = args
                    .next()
                    .ok_or(USAGE)?
                    .to_string_lossy()
                    .parse::<usize>()?;
                let column = args
                    .next()
                    .ok_or(USAGE)?
                    .to_string_lossy()
                    .parse::<usize>()?;
                if args.next().is_some() {
                    return Err(USAGE.into());
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&findex_relations::symbol_at(
                        &project,
                        Path::new(&path),
                        line,
                        column,
                        64
                    )?)?
                );
            } else {
                if args.next().is_some() {
                    return Err(USAGE.into());
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&findex_relations::symbol_evidence(
                        &project, &symbol, 64
                    )?)?
                );
            }
        }
        "impact" => {
            let file = args
                .next()
                .ok_or("usage: findex impact <relative-file> [depth:1-3]")?;
            let depth = match args.next() {
                Some(s) => s.to_string_lossy().parse::<usize>()?,
                None => 1,
            };
            if depth == 0 || depth > 3 || args.next().is_some() {
                return Err("usage: findex impact <relative-file> [depth:1-3]".into());
            }
            let found = findex_relations::impact(&project, Path::new(&file), depth, 32)?;
            println!(
                "{} reference-based impacted files from {}",
                found.hits.len(),
                found.source
            );
            for hit in &found.hits {
                println!(
                    "{}:{} <= {}:{} [depth {}] {}",
                    hit.path,
                    hit.referenced_at_line,
                    hit.definition_path,
                    hit.definition_line,
                    hit.depth,
                    hit.interpretation
                );
            }
            if found.truncated {
                eprintln!("Impact results were truncated");
            }
            if found.stale_evidence_discarded > 0 {
                eprintln!(
                    "Discarded {} stale reference files",
                    found.stale_evidence_discarded
                );
            }
        }
        "doctor" => doctor(&project),
        "refresh-semantic" => {
            let report = findex_relations::stale_semantic_report(&project)?;
            println!(
                "Semantic staleness check: {} stale / {} total semantic files",
                report.stale_files.len(),
                report.total_semantic_files
            );
            for stale in &report.stale_files {
                println!("  {}: {}", stale.path, stale.reason);
            }
            if report.stale_files.is_empty() {
                println!("All semantic evidence is current.");
            } else {
                eprintln!(
                    "Reimport SCIP/LSP evidence for {} stale files (findex graph-import-lsp or graph-import-scip).",
                    report.stale_files.len()
                );
            }
        }
        "status" | "stats" => {
            println!("Project: {}", project.display());
            println!("Index: {}", findex_core::storage_dir(&project)?.display());
            println!(
                "Token savings: not measured per session; study results are in docs/EVIDENCE.md"
            );
        }
        "forget" => {
            if args.next().is_some() {
                return Err("usage: findex forget".into());
            }
            // The per-project cache only; source files and other projects' indexes are untouched.
            let dir = findex_core::storage_dir(&project)?;
            if dir.exists() {
                std::fs::remove_dir_all(&dir)?;
                println!("Removed the index of this project: {}", dir.display());
            } else {
                println!("No index for this project: {}", dir.display());
            }
        }
        "mcp" => findex_mcp::serve(&project)?,
        _ => {
            return Err(format!(
                "unknown command: {} (use findex help)",
                command.to_string_lossy()
            )
            .into())
        }
    }
    Ok(())
}

fn launch_claude(user_args: Vec<OsString>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if env::var_os("FINDEX_CLAUDE_CHILD").is_some() {
        return Err("nested Findex/Claude launch detected; refusing recursion".into());
    }
    // Invoke Claude itself, not an unofficial client, proxy or API-auth emulator.
    // Native Claude Code installation with claude.exe on PATH is required in v0.1.
    let directory = env::current_dir()?;
    let project = findex_core::project_root(&directory)?;
    let native_claude = find_native_claude(&project).ok_or(
        "official native claude.exe not found on PATH outside the project; run findex doctor",
    )?;
    let mut command = Command::new(native_claude);
    if let Some(plugin_dir) = bundled_plugin_dir() {
        command.arg("--plugin-dir").arg(plugin_dir);
    }
    // Ensure the bundled plugin's MCP command finds this same Findex binary,
    // even when Findex was invoked using an absolute path rather than via PATH.
    if let Ok(executable) = env::current_exe() {
        if let Some(parent) = executable.parent() {
            let mut paths = vec![parent.to_path_buf()];
            if let Some(path_value) = env::var_os("PATH") {
                paths.extend(env::split_paths(&path_value));
            }
            if let Ok(path_value) = env::join_paths(paths) {
                command.env("PATH", path_value);
            }
        }
    }
    command.args(user_args).env("FINDEX_CLAUDE_CHILD", "1");
    let status = command.status().map_err(|err| format!("cannot launch native claude.exe: {err}; install official Claude Code and ensure claude.exe is on PATH"))?;
    process::exit(status.code().unwrap_or(1));
}

fn bundled_plugin_dir() -> Option<std::path::PathBuf> {
    let exe = env::current_exe().ok()?;
    let directory = exe.parent()?.join("plugin");
    if directory
        .join(".claude-plugin")
        .join("plugin.json")
        .is_file()
    {
        Some(directory)
    } else {
        None
    }
}

fn doctor(project: &Path) {
    println!("Findex native Windows diagnostics");
    println!("Project root: {}", project.display());
    println!(
        "Local index storage: {}",
        findex_core::storage_dir(project)
            .map(|v| v.display().to_string())
            .unwrap_or_else(|_| "unavailable".into())
    );
    println!(
        "Plugin beside executable: {}",
        if bundled_plugin_dir().is_some() {
            "present"
        } else {
            "missing (Claude runs without Findex tools)"
        }
    );
    let available = find_native_claude(project).is_some();
    println!(
        "Native Claude CLI (claude.exe): {}",
        if available { "found" } else { "not found" }
    );
    if env::var_os("ANTHROPIC_API_KEY").is_some() {
        eprintln!("WARNING: ANTHROPIC_API_KEY is set and may override subscription authentication. Value intentionally hidden.");
    }
    println!(
        "Index engine: SQLite/FTS5, Tree-sitter symbols, optional imported SCIP/LSP references"
    );
    println!(
        "Limitations: no live LSP service; context routing is rule-based, not semantic; no measured token savings"
    );
}

const LOCATE_USAGE: &str = "usage: findex locate [--limit N] [--json] <report...>, or - to read the report from standard input";

/// The functions a problem report most likely wants changed.
fn locate(
    project: &Path,
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (mut limit, mut as_json, mut words) = (10, false, Vec::new());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--limit" => limit = args.next().ok_or(LOCATE_USAGE)?.parse()?,
            "--json" => as_json = true,
            _ => words.push(arg),
        }
    }
    let mut report = words.join(" ");
    if report == "-" {
        // As much as anyone writes into an issue.
        let mut bytes = Vec::new();
        std::io::stdin()
            .lock()
            .take(1 << 20)
            .read_to_end(&mut bytes)?;
        report = String::from_utf8_lossy(&bytes).into_owned();
    }
    if report.trim().is_empty() || !(1..=100).contains(&limit) {
        return Err(LOCATE_USAGE.into());
    }
    let found = findex_index::locate(project, &report, limit)?;
    if as_json {
        println!("{}", serde_json::to_string(&found)?);
    } else {
        print!("{}", found.render());
    }
    Ok(())
}

const TRACE_USAGE: &str = "usage: findex trace <callers|callees|references|implementations|impact> <name|Owner.name|path:line> [--depth N] [--limit N] [--compiled] [--json]\n       findex trace path <from> <to>";

fn trace(
    project: &Path,
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use findex_relations::{Question, Relationship, MAX_STEPS};
    let relationship = args.next().and_then(|word| Relationship::parse(&word));
    let relationship = relationship.ok_or(TRACE_USAGE)?;
    let far = relationship == Relationship::Path;
    let (mut names, mut as_json) = (Vec::new(), false);
    let mut question = Question {
        symbol: String::new(),
        relationship,
        from: None,
        depth: if far { MAX_STEPS } else { 1 },
        limit: 40,
        compiled: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--depth" => question.depth = args.next().ok_or(TRACE_USAGE)?.parse()?,
            "--limit" => question.limit = args.next().ok_or(TRACE_USAGE)?.parse()?,
            "--compiled" => question.compiled = true,
            "--json" => as_json = true,
            _ => names.push(arg),
        }
    }
    question.symbol = names.pop().ok_or(TRACE_USAGE)?;
    question.from = names.pop();
    if far != question.from.is_some() || !names.is_empty() {
        return Err(TRACE_USAGE.into());
    }
    let answer = findex_relations::trace(project, &question)?;
    if as_json {
        println!("{}", serde_json::to_string(&answer)?);
    } else {
        print!("{}", answer.render());
    }
    Ok(())
}

const INVESTIGATE_USAGE: &str = "usage: findex investigate [--from <name|Owner.name|path:line>] [--to <…>] [--follow call,extends,dispatch,passes] [--depth N] [--budget N] [--json] [question...]\n       a question is needed unless both --from and --to are given";

/// How definitions are connected over several steps.
fn investigate(
    project: &Path,
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use findex_relations::{Inquiry, Via, MAX_BUDGET, MAX_STEPS};
    let (mut words, mut as_json) = (Vec::new(), false);
    let mut inquiry = Inquiry {
        question: String::new(),
        from: None,
        to: None,
        follow: Vec::new(),
        depth: 5,
        budget: 1200,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(INVESTIGATE_USAGE);
        match arg.as_str() {
            "--from" => inquiry.from = Some(value()?),
            "--to" => inquiry.to = Some(value()?),
            "--depth" => inquiry.depth = value()?.parse()?,
            "--budget" => inquiry.budget = value()?.parse()?,
            "--follow" => {
                let kinds: Option<Vec<Via>> = value()?.split(',').map(Via::parse).collect();
                inquiry.follow = kinds.ok_or(INVESTIGATE_USAGE)?;
            }
            "--json" => as_json = true,
            _ => words.push(arg),
        }
    }
    inquiry.question = words.join(" ");
    let known = inquiry.from.is_some() && inquiry.to.is_some();
    let in_range =
        (1..=MAX_STEPS).contains(&inquiry.depth) && (100..=MAX_BUDGET).contains(&inquiry.budget);
    if !in_range || !known && inquiry.question.trim().is_empty() {
        return Err(INVESTIGATE_USAGE.into());
    }
    let found = findex_relations::investigate(project, &inquiry)?;
    if as_json {
        println!("{}", serde_json::to_string(&found)?);
    } else {
        print!("{}", found.render());
    }
    Ok(())
}

fn print_help() {
    println!(
        "Findex v{} - native, local-first code retrieval for Claude Code",
        env!("CARGO_PKG_VERSION")
    );
    println!("  findex claude [CLAUDE_ARGS...]  Start official Claude Code in this terminal");
    println!("  findex index                    Reconcile project lexical index");
    println!("  findex look <github-address>    Keep a GitHub repository here for reading: copy, index, map");
    println!(
        "  findex look <owner/name> <question...>  Ask a saved repository; also --update, --remove"
    );
    println!("  findex overview                 Bounded, source-verified project inventory");
    println!("  findex architecture [part|question] [--budget N] [--json]  Parts of the project, their interfaces and dependencies");
    println!("  findex search <terms...>        Search matching code and line evidence");
    println!(
        "  findex rank <terms...>          Rank files by BM25 + definition + call-site (no LLM)"
    );
    println!("  findex benchmark <terms...>     Rank with benchmark summary line");
    println!(
        "  findex blast-radius <file> [depth]  Blast radius from a changed file (semantic graph)"
    );
    println!("  findex context <task> [--budget N] [--json]  Definitions, call sites or tests for a task");
    println!("  findex locate <report>|- [--limit N] [--json]  Functions a problem report most likely wants changed");
    println!("  findex investigate --from <symbol> --to <symbol> | <question>  How definitions are connected over several steps (TS/JS/Python)");
    println!("  findex trace <relationship> <symbol>  Callers, callees, references, implementations, impact or path (TS/JS/Python)");
    println!("  findex symbols <relative-file>  Parse definitions with Tree-sitter");
    println!("  findex find-symbol <exact-name>  Search persistent project definitions");
    println!("  findex graph-import-scip <file> Import bounded SCIP protobuf references");
    println!("  findex graph-import-lsp <file>  Import normalized captured LSP references");
    println!("  findex impact <relative-file> [depth:1-3]  Find reference-backed file impact");
    println!("  findex refresh-semantic          Detect stale semantic evidence needing reimport");
    println!("  findex graph-symbol <symbol-id> Show imported definition/reference sites");
    println!("  findex graph-symbol --at <file> <line> <column> Resolve imported identity (1-based line, UTF-8 byte column)");
    println!("  findex refresh <paths...>       Refresh known relative files without a full scan");
    println!("  findex doctor                   Check local integration and system");
    println!("  findex status                   Show current project and index location");
    println!("  findex index-check              Verify index integrity");
    println!("  findex forget                   Delete this project's cached indexes");
    println!("  findex mcp                      Start MCP stdio server (for Claude plugin)");
    println!("  findex version                  Print build version");
}

/// Search explicit, absolute PATH directories only. Windows' default executable search
/// includes the current working directory, which may be an untrusted source repository.
/// Never launch a project-local `claude.exe` just because it shadows an official binary.
fn find_native_claude(project: &Path) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    let this_exe = env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let canonical_project = project.canonicalize().ok()?;
    for directory in env::split_paths(&path) {
        if !directory.is_absolute() {
            continue;
        }
        let candidate = directory.join("claude.exe");
        let Ok(resolved) = candidate.canonicalize() else {
            continue;
        };
        if !resolved.is_file() || resolved.starts_with(&canonical_project) {
            continue;
        }
        if this_exe.as_ref() == Some(&resolved) {
            continue;
        }
        return Some(resolved);
    }
    None
}

fn architecture(
    project: &Path,
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use findex_index::architecture::{architecture, Direction, Request, MAX_BUDGET, MIN_BUDGET};
    const USAGE: &str = "usage: findex architecture [--direction both|uses|used-by] [--budget 200..16000] [--json] [part, folder, file, package or question]";
    let (mut request, mut budget, mut json) = (Request::default(), 2000, false);
    let mut words = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--direction" => {
                request.direction = args
                    .next()
                    .and_then(|w| Direction::parse(&w))
                    .ok_or(USAGE)?;
            }
            "--budget" => budget = args.next().ok_or(USAGE)?.parse()?,
            "--json" => json = true,
            flag if flag.starts_with("--") => return Err(USAGE.into()),
            _ => words.push(arg),
        }
    }
    if !(MIN_BUDGET..=MAX_BUDGET).contains(&budget) {
        return Err(USAGE.into());
    }
    request.about = (!words.is_empty()).then(|| words.join(" "));
    let found = architecture(project, &request)?;
    if json {
        println!("{}", found.json(budget));
    } else {
        print!("{}", found.render(budget));
    }
    Ok(())
}
