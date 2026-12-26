//! What a project's parts are, how they use each other, and that no answer outlives its source.
#![allow(clippy::expect_used, clippy::indexing_slicing)]

use std::fs;
use std::path::Path;

use findex_index::architecture::{
    architecture_in_db, Architecture, Direction, Request, MAX_BUDGET, MIN_BUDGET,
};
use findex_index::{estimated_tokens, synchronize_into};
use tempfile::{tempdir, TempDir};

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, text).expect("file");
}

struct Project {
    root: TempDir,
    state: TempDir,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let root = tempdir().expect("project");
        for (path, text) in files {
            write(root.path(), path, text);
        }
        Project {
            root,
            state: tempdir().expect("state"),
        }
    }

    fn ask(&self, about: Option<&str>, direction: Direction) -> Architecture {
        let database = self.state.path().join("index.sqlite3");
        synchronize_into(self.root.path(), &database).expect("index");
        self.ask_as_indexed(about, direction)
    }

    fn ask_as_indexed(&self, about: Option<&str>, direction: Direction) -> Architecture {
        let database = self.state.path().join("index.sqlite3");
        let about = about.map(str::to_owned);
        architecture_in_db(self.root.path(), &database, &Request { about, direction })
            .expect("answer")
    }

    fn whole(&self) -> Architecture {
        self.ask(None, Direction::Both)
    }
}

/// `a -> b`, with the lines that show it checked against the files.
fn arrows(project: &Project, found: &Architecture) -> Vec<String> {
    let mut out = Vec::new();
    for one in &found.dependencies {
        assert!(!one.evidence.is_empty(), "{one:?}");
        for proof in &one.evidence {
            let text = fs::read_to_string(project.root.path().join(&proof.path)).expect("cited");
            let line = text.lines().nth(proof.line as usize - 1).expect("line");
            assert!(
                ["import", "use ", "from "].iter().any(|w| line.contains(w)),
                "{proof:?}: {line}"
            );
            assert!(project.root.path().join(&proof.to).is_file());
        }
        out.push(format!("{} -> {}", one.from, one.to));
    }
    out.sort();
    out
}

fn ids(found: &Architecture) -> Vec<&str> {
    let mut out: Vec<&str> = found.components.iter().map(|c| c.id.as_str()).collect();
    out.sort_unstable();
    out
}

fn monorepo() -> Project {
    Project::new(&[
        ("package.json", r#"{"name":"shop","private":true,"workspaces":["packages/*"]}"#),
        ("packages/core/package.json", "{\n  \"name\": \"@shop/core\",\n  \"description\": \"Prices and stock rules\",\n  \"main\": \"src/index.ts\"\n}\n"),
        ("packages/core/src/index.ts", "export { price } from './price';\n"),
        ("packages/core/src/price.ts", "export function price(n: number) { return n; }\n"),
        ("packages/web/package.json", r#"{"name":"@shop/web","main":"src/main.ts","dependencies":{"@shop/core":"*","react":"18"}}"#),
        ("packages/web/src/main.ts", "import React from 'react';\nimport { price } from '@shop/core';\nimport { page } from './page';\npage(price(1));\n"),
        ("packages/web/src/page.ts", "export function page(n: number) { return n; }\n"),
        ("packages/web/src/page.test.ts", "import { page } from './page';\npage(1);\n"),
    ])
}

#[test]
fn packages_are_parts_with_purpose_interface_and_evidence() {
    let project = monorepo();
    let found = project.whole();
    assert_eq!(ids(&found), ["packages/core", "packages/web"]);
    assert_eq!(arrows(&project, &found), ["packages/web -> packages/core"]);
    let part = |id: &str| found.components.iter().find(|c| c.id == id).expect("part");
    let core = part("packages/core");
    assert_eq!(core.name, "@shop/core");
    let said = core.declared.as_ref().expect("purpose");
    assert_eq!(
        (said.text.as_str(), said.line),
        ("Prices and stock rules", 3)
    );
    assert_eq!(
        (core.offers[0].name.as_str(), core.offers[0].users),
        ("price", 1)
    );
    let web = part("packages/web");
    assert_eq!((web.files, web.tests), (2, 1));
    assert_eq!(web.external, ["react"]);
    assert!(web.entries.contains(&"packages/web/src/main.ts".to_owned()));
}

#[test]
fn a_part_is_asked_for_by_folder_file_package_or_words() {
    let project = monorepo();
    for about in [
        "packages/core",
        "packages/core/src/price.ts",
        "@shop/core",
        "core",
        ".\\packages\\core\\",
    ] {
        let found = project.ask(Some(about), Direction::Both);
        assert!(found.named, "{about}");
        assert_eq!(found.about, ["packages/core"], "{about}");
    }
    let used = project.ask(Some("packages/core"), Direction::UsedBy);
    assert_eq!(used.dependencies.len(), 1);
    assert!(project
        .ask(Some("packages/core"), Direction::Uses)
        .dependencies
        .is_empty());
    let guessed = project.ask(
        Some("where are prices and stock rules decided"),
        Direction::Both,
    );
    assert!(!guessed.named);
    assert_eq!(guessed.about[0], "packages/core");
    assert!(guessed.render(1000).contains("guessed"));
    let mentioned = project.ask(Some("What depends on `packages/core`?"), Direction::Both);
    assert!(mentioned.named && mentioned.about[0] == "packages/core");
}

#[test]
fn names_alone_make_no_dependency() {
    let project = Project::new(&[
        ("a/one.py", "def connect():\n    pass\n"),
        ("a/two.py", "from a.one import connect\n"),
        ("b/one.py", "def connect():\n    pass\n"),
        (
            "b/two.py",
            "from b.one import connect\nimport requests\n# from a.one import connect\n",
        ),
    ]);
    let found = project.whole();
    assert_eq!(ids(&found), ["a", "b"]);
    assert!(arrows(&project, &found).is_empty());
}

#[test]
fn a_binding_named_like_the_crate_it_wraps_is_not_taken_for_it() {
    let project = Project::new(&[
        ("engine/Cargo.toml", "[package]\nname = \"engine\"\n"),
        ("engine/src/lib.rs", "pub struct Motor;\n"),
        (
            "py-engine/Cargo.toml",
            "[package]\nname = \"py-engine\"\n\n[lib]\nname = \"engine\"\n",
        ),
        ("py-engine/src/lib.rs", "use engine::Motor;\n"),
        ("tool/Cargo.toml", "[package]\nname = \"tool\"\n"),
        ("tool/src/main.rs", "use engine::Motor;\nfn main() {}\n"),
    ]);
    let found = project.whole();
    assert_eq!(
        arrows(&project, &found),
        ["py-engine -> engine", "tool -> engine"]
    );
}

#[test]
fn circles_between_parts_are_told_and_types_do_not_count() {
    let file = |other: &str, word: &str| {
        format!("import {word}{{ x }} from '../{other}/index';\nimport {{ y }} from './y';\nexport const x = y;\n")
    };
    let y = "export const y = 1;\n";
    let circle = |word: &str| {
        Project::new(&[
            ("src/a/index.ts", &file("b", "")),
            ("src/a/y.ts", y),
            ("src/b/index.ts", &file("a", word)),
            ("src/b/y.ts", y),
        ])
    };
    let project = circle("");
    let found = project.whole();
    assert_eq!(
        arrows(&project, &found),
        ["src/a -> src/b", "src/b -> src/a"]
    );
    assert_eq!(found.cycles, [["src/a", "src/b"]]);
    assert!(circle("type ").whole().cycles.is_empty());
}

#[test]
fn every_answer_keeps_to_its_budget_as_text_and_as_json() {
    let mut files = Vec::new();
    for part in 0..30 {
        let next = (part + 1) % 30;
        files.push((
            format!("src/part_{part}/__init__.py"),
            format!("\"\"\"Does the work of number {part} in the plant.\"\"\"\n"),
        ));
        files.push((
            format!("src/part_{part}/work.py"),
            format!("from src.part_{next}.work import run_{next}\ndef run_{part}():\n    pass\n"),
        ));
        files.push((
            format!("src/part_{part}/more.py"),
            format!("from src.part_{part}.work import run_{part}\n"),
        ));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let project = Project::new(&files);
    let found = project.whole();
    assert_eq!(found.components.len(), 30);
    let mut last = 0;
    for budget in [MIN_BUDGET, 500, 1000, 2000, 4000, 8000, MAX_BUDGET] {
        let text = found.render(budget);
        let used = estimated_tokens(&text);
        assert!(used <= budget && used >= last, "{budget}: {used}");
        last = used;
        let missing =
            !text.contains("`src/part_7` -> `src/part_8`") || !text.contains("`src/part_29`:");
        assert_eq!(missing, budget < 4000, "{budget}: {text}");
        assert!(!missing || text.contains("TRUNCATED"), "{budget}: {text}");
        let json = found.json(budget);
        assert!(estimated_tokens(&json) <= budget, "{budget}: {json}");
        let json: serde_json::Value = serde_json::from_str(&json).expect("valid");
        assert!(json["truncated"].is_boolean() && json["scope"].is_string());
    }
    assert_eq!(
        found.render(1000),
        project.whole().render(1000),
        "the same project, the same answer"
    );
}

/// After any change an updated index must describe the project as a new one does.
#[test]
fn an_updated_index_answers_like_a_new_one() {
    let project = monorepo();
    let root = project.root.path();
    let same = |step: &str| {
        let updated = project.whole();
        let state = tempdir().expect("state");
        let database = state.path().join("new.sqlite3");
        synchronize_into(root, &database).expect("index");
        let request = Request::default();
        let fresh = architecture_in_db(root, &database, &request).expect("answer");
        assert_eq!(updated.json(MAX_BUDGET), fresh.json(MAX_BUDGET), "{step}");
        updated
    };
    let first = same("start").snapshot;
    write(
        root,
        "packages/web/src/main.ts",
        "import { page } from './page';\npage(1);\n",
    );
    let edited = same("edit");
    assert!(edited.dependencies.is_empty() && edited.snapshot != first);
    fs::rename(root.join("packages/core"), root.join("packages/kernel")).expect("rename");
    write(
        root,
        "packages/web/src/page.ts",
        "import { price } from '@shop/core';\nexport const page = price;\n",
    );
    let renamed = same("rename");
    assert_eq!(
        arrows(&project, &renamed),
        ["packages/web -> packages/kernel"]
    );
    fs::remove_dir_all(root.join("packages/kernel")).expect("delete");
    let deleted = same("delete");
    assert!(deleted.dependencies.is_empty() && !ids(&deleted).contains(&"packages/kernel"));
    write(
        root,
        "crates/tool/Cargo.toml",
        "[package]\nname = \"tool\"\n",
    );
    write(root, "crates/tool/src/main.rs", "fn main() {}\n");
    write(
        root,
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\n",
    );
    assert!(ids(&same("another workspace")).contains(&"crates/tool"));
}

/// Between the index and the question a file may change; what it said is then not repeated.
#[test]
fn a_changed_file_is_not_cited() {
    let project = monorepo();
    project.whole();
    write(
        project.root.path(),
        "packages/web/src/main.ts",
        "// nothing here any more\n",
    );
    let found = project.ask_as_indexed(None, Direction::Both);
    assert!(found.dependencies.is_empty());
    assert_eq!(found.stale_files_left_out, 1);
    assert!(found
        .render(2000)
        .contains("changed since they were indexed"));
}

#[test]
fn odd_projects_are_answered() {
    let empty = Project::new(&[("notes.txt", "nothing\n")]);
    assert!(empty.whole().render(500).contains("No source files"));
    assert!(empty
        .ask(Some("where is login"), Direction::Both)
        .components
        .is_empty());
    // One hub that everything uses, and files that nothing uses.
    let mut files = vec![("lib/hub.py".to_owned(), "x = 1\n".to_owned())];
    for i in 0..20 {
        files.push((
            format!("jobs/job_{i}.py"),
            "from lib.hub import x\n".to_owned(),
        ));
        files.push((format!("loose/file_{i}.py"), "y = 2\n".to_owned()));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let project = Project::new(&files);
    let found = project.whole();
    assert_eq!(ids(&found), ["jobs", "lib", "loose"]);
    assert_eq!(found.components.iter().map(|c| c.files).sum::<usize>(), 41);
    assert_eq!(found.dependencies[0].files, 20);
}

/// Every answer given while files change and the index follows describes one state of the project, never a mixture.
#[test]
fn answers_during_updates_are_of_one_state() {
    let old = "from lib.old import run\n";
    let project = Project::new(&[
        ("app/a.py", old),
        ("app/b.py", old),
        ("lib/old.py", "def run():\n    pass\n"),
        ("lib2/new.py", "def run():\n    pass\n"),
    ]);
    project.whole();
    let database = project.state.path().join("index.sqlite3");
    let root = project.root.path();
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            for round in 0..20 {
                let text = if round % 2 == 0 {
                    "from lib2.new import run\n"
                } else {
                    old
                };
                write(root, "app/a.py", text);
                write(root, "app/b.py", text);
                synchronize_into(root, &database).expect("index");
            }
        });
        while !writer.is_finished() {
            let found = project.ask_as_indexed(None, Direction::Both);
            for one in &found.dependencies {
                assert!(one
                    .evidence
                    .iter()
                    .all(|e| e.path.starts_with("app/") && e.to.starts_with("lib")));
                assert_eq!(
                    one.imports, 2,
                    "both files changed in one step: {:?}",
                    found.dependencies
                );
            }
        }
    });
    assert_eq!(arrows(&project, &project.whole()), ["app -> lib"]);
}
