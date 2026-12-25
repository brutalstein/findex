#![allow(clippy::expect_used)]

use std::io::Write;
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn findex_bin() -> std::path::PathBuf {
    std::env::var("FINDEX_CLI_BIN")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::Path::new(env!("CARGO_BIN_EXE_findex")).to_path_buf())
}

fn run_findex(args: &[&str], cwd: &std::path::Path) -> std::process::Output {
    // Isolate the index store so tests never touch the real user profile.
    let state = std::env::temp_dir().join(format!("findex-cli-tests-{}", std::process::id()));
    Command::new(findex_bin())
        .args(args)
        .current_dir(cwd)
        .env("LOCALAPPDATA", state)
        .output()
        .expect("failed to run findex")
}

#[test]
fn help_prints_usage() {
    let tmp = TempDir::new().expect("temp dir");
    let out = run_findex(&["help"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(stdout.contains("Findex v"));
    assert!(stdout.contains("findex index"));
    assert!(stdout.contains("findex search"));
}

#[test]
fn version_prints_version() {
    let tmp = TempDir::new().expect("temp dir");
    let out = run_findex(&["version"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(stdout.contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn unknown_command_errors() {
    let tmp = TempDir::new().expect("temp dir");
    let out = run_findex(&["notacommand"], tmp.path());
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("unknown command"));
}

#[test]
fn index_creates_database() {
    let tmp = TempDir::new().expect("temp dir");
    // Write a small Rust file to index
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    std::fs::write(
        tmp.path().join("src/lib.rs"),
        "pub fn hello() -> u32 {\n    42\n}\n",
    )
    .expect("write file");
    // Initialize git repo so project_root works
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    let out = run_findex(&["index"], tmp.path());
    assert!(out.status.success(), "index failed: {:?}", out);
}

#[test]
fn search_returns_hits() {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    std::fs::write(
        tmp.path().join("src/main.rs"),
        "pub fn poll_proceed(cx: u32) -> u32 {\n    cx + 1\n}\n",
    )
    .expect("write file");
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    run_findex(&["index"], tmp.path());
    let out = run_findex(&["search", "poll_proceed"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(stdout.contains("poll_proceed"));
}

#[test]
fn find_symbol_returns_definition() {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    std::fs::write(
        tmp.path().join("src/main.rs"),
        "pub struct Analysis {\n    pub field: u32,\n}\n",
    )
    .expect("write file");
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    run_findex(&["index"], tmp.path());
    let out = run_findex(&["find-symbol", "Analysis"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(stdout.contains("Analysis"));
}

#[test]
fn context_returns_evidence() {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    std::fs::write(
        tmp.path().join("src/main.rs"),
        "pub fn poll_proceed(cx: u32) -> u32 {\n    cx + 1\n}\n",
    )
    .expect("write file");
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    run_findex(&["index"], tmp.path());
    let out = run_findex(&["context", "who calls poll_proceed"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(stdout.contains("intent:"));
}

#[test]
fn context_json_output() {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    std::fs::write(
        tmp.path().join("src/main.rs"),
        "pub fn poll_proceed(cx: u32) -> u32 {\n    cx + 1\n}\n",
    )
    .expect("write file");
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    run_findex(&["index"], tmp.path());
    let out = run_findex(&["context", "--json", "poll_proceed"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert!(parsed.get("intent").is_some());
    assert!(parsed.get("evidence").is_some());
}

#[test]
fn status_prints_project_info() {
    let tmp = TempDir::new().expect("temp dir");
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    let out = run_findex(&["status"], tmp.path());
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Project:"));
}

/// Runs a command with text on its standard input and returns what it printed.
fn ask(args: &[&str], cwd: &std::path::Path, input: &str) -> std::process::Output {
    let state = std::env::temp_dir().join(format!("findex-cli-tests-{}", std::process::id()));
    let mut child = Command::new(findex_bin())
        .args(args)
        .current_dir(cwd)
        .env("LOCALAPPDATA", state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(input.as_bytes()).expect("write");
    drop(stdin);
    child.wait_with_output().expect("output")
}

/// The command and the MCP server name the same functions for a pasted report.
#[test]
fn a_pasted_report_gets_the_same_suspects_from_the_command_and_the_server() {
    let tmp = TempDir::new().expect("temp dir");
    let files = [
        ("src/cart.ts", "import { round } from './money';\n\nexport class Cart {\n  constructor(private items: number[]) {}\n\n  totalPrice(discount: number): number {\n    const sum = this.items.reduce((a, b) => a + b, 0);\n    return round(sum - discount);\n  }\n\n  clear(): void {\n    this.items = [];\n  }\n}\n"),
        ("src/money.ts", "export function round(value: number): number {\n  return Math.floor(value);\n}\n\nexport const format = (value: number): string => {\n  return `$${value}`;\n};\n"),
        ("src/log.ts", "export function info(text: string): void {\n  console.log(text);\n}\n"),
    ];
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    for (path, text) in files {
        std::fs::write(tmp.path().join(path), text).expect("write file");
    }
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    let report = "Cart total is one cent too low when a discount is used\n\nSteps to reproduce: put two items of 9.99 into the cart and call `totalPrice` with a discount of 0.01. The total price that comes back is rounded down instead of to the nearest value. I expected the cart to show the exact sum less the discount, as it did in the last release.";
    let out = ask(&["locate", "--json", "-"], tmp.path(), report);
    assert!(out.status.success(), "{out:?}");
    let found: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let first = &found["functions"][0];
    assert_eq!(first["path"], "src/cart.ts");
    assert_eq!(first["name"], "Cart.totalPrice");
    assert_eq!(
        (&first["start_line"], &first["end_line"]),
        (&6.into(), &9.into())
    );
    assert!(first["reasons"].as_array().is_some_and(|r| !r.is_empty()));
    let relations = first["relations"].as_array().expect("relations");
    assert!(
        relations
            .iter()
            .any(|r| r["relation"] == "calls" && r["name"] == "round"),
        "{first}"
    );
    let text = ask(&["locate", report], tmp.path(), "");
    let text = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(
        text.contains("\n1. src/cart.ts:6-9 Cart.totalPrice - "),
        "{text}"
    );
    assert!(text.contains("not a confirmed cause"), "{text}");

    let call = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "name":"findex_context","arguments":{"task":report,"budget_tokens":1200,"format":"json"}}});
    let out = ask(&["mcp"], tmp.path(), &format!("{call}\n"));
    let lines = String::from_utf8_lossy(&out.stdout).into_owned();
    let answer: serde_json::Value =
        serde_json::from_str(lines.lines().next().expect("answer")).expect("only JSON-RPC");
    let body = answer["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    let body: serde_json::Value = serde_json::from_str(body).expect("json");
    let suspects = body["suspects"].as_array().expect("suspects");
    assert!(!suspects.is_empty(), "{body}");
    for (ours, theirs) in suspects
        .iter()
        .zip(found["functions"].as_array().expect("list"))
    {
        assert_eq!(
            (&ours["path"], &ours["name"]),
            (&theirs["path"], &theirs["name"])
        );
    }

    let none = ask(&["locate"], tmp.path(), "");
    assert!(!none.status.success());
    assert!(String::from_utf8_lossy(&none.stderr).contains("usage: findex locate"));
}
