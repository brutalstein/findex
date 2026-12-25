//! Answers follow the source: after every kind of change they equal those of an index built from nothing.
#![allow(clippy::expect_used)]
use findex_relations::{impact, import_scip_bytes, trace, Answer, Question, Relationship};
use protobuf::Message;
use scip::types::{Document, Index, Occurrence, SymbolRole};
use std::fs;
use std::path::Path;
use tempfile::{tempdir, TempDir};

fn write(root: &Path, path: &str, text: &str) {
    let full = root.join(path);
    fs::create_dir_all(full.parent().expect("parent")).expect("directory");
    fs::write(full, text).expect("write");
}

fn question(relationship: Relationship, symbol: &str) -> Question {
    Question {
        symbol: symbol.to_owned(),
        relationship,
        from: None,
        depth: 1,
        limit: 100,
        compiled: false,
    }
}

fn ask(root: &Path, relationship: Relationship, symbol: &str) -> Answer {
    trace(root, &question(relationship, symbol)).expect("trace")
}

fn callers(root: &Path, symbol: &str) -> Vec<String> {
    let answer = ask(root, Relationship::Callers, symbol);
    let rows = answer.rows.iter();
    rows.map(|r| {
        let tier = serde_json::to_value(r.tier).expect("tier");
        format!("{}:{} {}", r.path, r.line, tier.as_str().unwrap_or("-"))
    })
    .collect()
}

fn copy(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).expect("read").flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().expect("kind").is_dir() {
            fs::create_dir_all(&target).expect("directory");
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy");
        }
    }
}

/// The same questions in a copy that no index has seen.
fn equals_cold(root: &Path, symbols: &[&str]) {
    let fresh: TempDir = tempdir().expect("copy");
    copy(root, fresh.path());
    for symbol in symbols {
        for relationship in [
            Relationship::References,
            Relationship::Callees,
            Relationship::Impact,
        ] {
            let warm = ask(root, relationship, symbol);
            let cold = ask(fresh.path(), relationship, symbol);
            assert_eq!(
                serde_json::to_value(&warm).expect("json"),
                serde_json::to_value(&cold).expect("json"),
                "{symbol} {relationship:?}"
            );
        }
    }
}

const NAMES: &[&str] = &["save", "load", "Store", "Store.open", "main"];

fn sample(root: &Path) {
    write(root, "app/__init__.py", "");
    write(root, "app/store.py", "class Store:\n    def open(self): pass\n\ndef save(s: Store):\n    s.open()\n\ndef load():\n    return Store()\n");
    write(root, "app/main.py", "from .store import save, load\n\ndef main():\n    s = load()\n    save(s)\n    s.open()\n\nmain()\n");
}

#[test]
fn edits_renames_deletions_and_import_changes_are_followed() {
    let project = tempdir().expect("root");
    let root = project.path();
    sample(root);
    assert_eq!(callers(root, "save"), ["app/main.py:5 inferred"]);
    assert_eq!(
        callers(root, "Store.open"),
        ["app/main.py:6 inferred", "app/store.py:5 inferred"]
    );
    equals_cold(root, NAMES);

    // Another module takes over the import: the text of the call stays the same.
    write(root, "app/other.py", "def save(x): pass\n");
    write(root, "app/main.py", "from .store import load\nfrom .other import save\n\ndef main():\n    s = load()\n    save(s)\n    s.open()\n\nmain()\n");
    assert!(callers(root, "app/store.py:save").is_empty());
    assert_eq!(
        callers(root, "app/other.py:save"),
        ["app/main.py:6 inferred"]
    );
    equals_cold(root, NAMES);

    // Only the return type of a function in another file changes.
    write(root, "app/store.py", "class Store:\n    def open(self): pass\n\nclass Null:\n    def open(self): pass\n\ndef load():\n    return Null()\n");
    assert!(callers(root, "Store.open").is_empty());
    assert_eq!(callers(root, "Null.open"), ["app/main.py:7 inferred"]);
    equals_cold(root, NAMES);

    // The file moves; the old import leads nowhere, and nothing is made up for it.
    fs::rename(root.join("app/store.py"), root.join("app/depot.py")).expect("rename");
    assert_eq!(callers(root, "Null.open"), ["app/main.py:7 unresolved"]);
    equals_cold(root, NAMES);

    fs::remove_file(root.join("app/depot.py")).expect("delete");
    let gone = ask(root, Relationship::Callers, "Null.open");
    assert!(gone.definitions.is_empty() && gone.rows.is_empty());
    assert!(gone.notes[0].contains("no TypeScript"));
    equals_cold(root, NAMES);
}

#[test]
fn switching_back_and_forth_gives_the_first_answer_again() {
    let project = tempdir().expect("root");
    let root = project.path();
    sample(root);
    let before = serde_json::to_value(ask(root, Relationship::References, "save")).expect("json");
    write(
        root,
        "app/main.py",
        "def save(): pass\ndef main():\n    save()\n",
    );
    fs::remove_file(root.join("app/store.py")).expect("delete");
    assert_eq!(callers(root, "save"), ["app/main.py:3 inferred"]);
    sample(root);
    let after = serde_json::to_value(ask(root, Relationship::References, "save")).expect("json");
    assert_eq!(before, after);
}

#[test]
fn random_edits_end_where_a_new_index_starts() {
    let project = tempdir().expect("root");
    let root = project.path();
    // A fixed sequence, so a failure repeats.
    let mut state = 7_u64;
    let mut next = |n: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % n
    };
    let names = ["f0", "f1", "f2"];
    for step in 0..40 {
        let file = next(4);
        let path = format!("m{file}.ts");
        if next(6) == 0 && root.join(&path).exists() {
            fs::remove_file(root.join(&path)).expect("delete");
        } else {
            let (own, from) = (next(3), next(4));
            let (a, b) = (names[next(3) as usize], names[next(3) as usize]);
            let text = format!(
                "import {{ {a}, {b} as other }} from './m{from}';\nexport function f{own}() {{ {a}(); other(); }}\nexport {{ {b} as f{} }} from './m{}';\n",
                next(3),
                next(4)
            );
            write(root, &path, &text);
        }
        if step % 8 == 7 {
            equals_cold(root, &names);
        } else {
            ask(root, Relationship::Callers, names[next(3) as usize]);
        }
    }
}

#[test]
fn concurrent_edits_never_yield_a_line_that_was_not_there() {
    let project = tempdir().expect("root");
    let root = project.path().to_path_buf();
    write(&root, "a.ts", "export function hit() {}\n");
    let caller = |n: usize| format!("import {{ hit }} from './a';\n{}hit();\n", "\n".repeat(n));
    write(&root, "b.ts", &caller(0));
    let writer = {
        let root = root.clone();
        std::thread::spawn(move || {
            for n in 0..200 {
                write(&root, "b.ts", &caller(n % 5));
            }
        })
    };
    while !writer.is_finished() {
        // A half-written file may fail the reconciliation; it must not produce a wrong citation.
        if let Ok(answer) = trace(&root, &question(Relationship::Callers, "hit")) {
            for row in &answer.rows {
                assert_eq!(row.text, "hit();");
                assert!(answer.digests.contains_key(&row.path));
            }
        }
    }
    writer.join().expect("writer");
    assert_eq!(callers(&root, "hit"), ["b.ts:6 inferred"]);
}

#[test]
fn an_index_that_was_cut_off_is_completed_before_the_answer() {
    let project = tempdir().expect("root");
    let root = project.path();
    sample(root);
    ask(root, Relationship::Callers, "save");
    // As if the process had ended before this file was stored.
    let index = findex_core::storage_dir(&root.canonicalize().expect("root"))
        .into_iter()
        .chain(findex_core::storage_dir(root))
        .map(|dir| dir.join("index.sqlite3"))
        .find(|path| path.is_file())
        .expect("index");
    let conn = rusqlite::Connection::open(index).expect("open");
    conn.execute_batch(
        "DELETE FROM docs WHERE rowid IN (SELECT id FROM files WHERE path='app/main.py');
         DELETE FROM files WHERE path='app/main.py';",
    )
    .expect("cut");
    drop(conn);
    assert_eq!(callers(root, "save"), ["app/main.py:5 inferred"]);
}

#[test]
fn compiler_answers_count_only_for_the_source_they_were_made_for() {
    let project = tempdir().expect("root");
    let root = project.path();
    let library = "class A:\n    def go(self): pass\nclass B:\n    def go(self): pass\n";
    write(root, "lib.py", library);
    write(root, "use.py", "def f(v):\n    v.go()\n");
    assert_eq!(callers(root, "A.go"), ["use.py:2 unresolved"]);
    let at = |symbol: &str, line, start, end, definition: bool| Occurrence {
        symbol: symbol.into(),
        range: vec![line, start, end],
        symbol_roles: i32::from(definition) * SymbolRole::Definition as i32,
        ..Default::default()
    };
    let document = |path: &str, occurrences| Document {
        relative_path: path.into(),
        language: "python".into(),
        position_encoding: protobuf::EnumOrUnknown::from_i32(1),
        occurrences,
        ..Default::default()
    };
    let index = Index {
        documents: vec![
            document(
                "lib.py",
                vec![at("A#go", 1, 8, 10, true), at("B#go", 3, 8, 10, true)],
            ),
            document("use.py", vec![at("B#go", 1, 6, 8, false)]),
        ],
        ..Default::default()
    };
    import_scip_bytes(root, &index.write_to_bytes().expect("encode")).expect("import");
    let assisted = |symbol: &str| {
        let mut question = question(Relationship::Callers, symbol);
        question.compiled = true;
        let answer = trace(root, &question).expect("trace");
        let tiers = answer.rows.iter().map(|r| serde_json::json!(r.tier));
        tiers.map(|t| t.to_string()).collect::<Vec<_>>()
    };
    assert_eq!(assisted("B.go"), ["\"compiler\""]);
    assert!(assisted("A.go").is_empty());
    // Not asked for: what a compiler said is not mixed in.
    assert_eq!(callers(root, "B.go"), ["use.py:2 unresolved"]);
    // Any edit of the citing file or the cited one ends its use.
    write(root, "lib.py", &format!("\n{library}"));
    assert_eq!(assisted("B.go"), ["\"unresolved\""]);
    write(root, "lib.py", library);
    write(root, "use.py", "\ndef f(v):\n    v.go()\n");
    assert_eq!(assisted("B.go"), ["\"unresolved\""]);
}

#[test]
fn file_impact_works_without_an_imported_snapshot() {
    let project = tempdir().expect("root");
    let root = project.path();
    sample(root);
    write(root, "app/limits.py", "TOP = 3\n");
    write(
        root,
        "app/user.py",
        "from . import limits\n\ndef cap():\n    return limits.TOP\n",
    );
    let report = impact(root, Path::new("app/store.py"), 1, 8).expect("impact");
    let paths: Vec<_> = report.hits.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(
        (report.source.as_str(), paths),
        ("static-analysis", vec!["app/main.py"])
    );
    let report = impact(root, Path::new("app/limits.py"), 1, 8).expect("impact");
    assert_eq!(report.hits[0].path, "app/user.py");
    // A language without native analysis still says that nothing was imported.
    write(root, "lib.rs", "pub fn f() {}\n");
    assert!(impact(root, Path::new("lib.rs"), 1, 8).is_err());
}

#[test]
fn secrets_in_a_cited_line_are_hidden() {
    let project = tempdir().expect("root");
    let root = project.path();
    write(
        root,
        "a.py",
        "def connect(password): pass\nconnect(password=\"hunter2hunter2hunter2\")\n",
    );
    let answer = ask(root, Relationship::Callers, "connect");
    assert_eq!(answer.rows.len(), 1);
    assert!(!answer.render().contains("hunter2"), "{}", answer.render());
}

/// `path:line [caller]` of every known row, with its depth.
fn known(answer: &Answer) -> Vec<String> {
    let rows = answer.rows.iter();
    rows.map(|r| {
        let tier = serde_json::to_value(r.tier).expect("tier");
        assert_eq!(tier, "inferred");
        let from = r.from.as_ref().map_or("-", |f| f.name.as_str());
        format!("{} {}:{} {from}", r.depth, r.path, r.line)
    })
    .collect()
}

#[test]
fn chains_go_from_a_constructor_to_whoever_creates_the_object() {
    let project = tempdir().expect("root");
    let root = project.path();
    write(root, "app/part.py", "def part(): pass\n");
    write(
        root,
        "app/whole.py",
        "from .part import part\n\nclass Whole:\n    def __init__(self):\n        self.part = part()\n\n    def other(self): pass\n",
    );
    write(
        root,
        "app/main.py",
        "from .whole import Whole\n\ndef main():\n    return Whole()\n\ndef unrelated(w: Whole):\n    w.other()\n",
    );
    write(
        root,
        "web/a.ts",
        "export function leaf() {}\nexport class Box { constructor() { leaf(); } }\n",
    );
    write(
        root,
        "web/b.ts",
        "import { Box } from './a';\nexport function open() { return new Box(); }\n",
    );
    let deep = |symbol: &str| {
        let mut question = question(Relationship::Callers, symbol);
        question.depth = 3;
        trace(root, &question).expect("trace")
    };
    assert_eq!(
        known(&deep("part")),
        ["1 app/whole.py:5 Whole.__init__", "2 app/main.py:4 main"]
    );
    assert_eq!(
        known(&deep("leaf")),
        ["1 web/a.ts:2 Box.constructor", "2 web/b.ts:2 open"]
    );
    let mut path = question(Relationship::Path, "part");
    path.from = Some("main".to_owned());
    path.depth = 4;
    assert_eq!(trace(root, &path).expect("path").rows.len(), 2);
    let report = impact(root, Path::new("app/part.py"), 2, 8).expect("impact");
    let hit: Vec<&str> = report.hits.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(hit, ["app/whole.py", "app/main.py"]);
}

#[test]
fn chains_leave_a_nested_function_through_the_one_around_it() {
    let project = tempdir().expect("root");
    let root = project.path();
    write(
        root,
        "a.py",
        "def low(): pass\n\ndef outer():\n    def inner():\n        low()\n    return inner\n\ndef top():\n    outer()\n",
    );
    let mut question = question(Relationship::Callers, "low");
    question.depth = 2;
    let answer = trace(root, &question).expect("trace");
    assert_eq!(known(&answer), ["1 a.py:5 outer.inner", "2 a.py:9 top"]);
}

#[test]
fn a_cut_impact_answer_says_so() {
    let project = tempdir().expect("root");
    let root = project.path();
    write(root, "limits.ts", "export const LIMIT = 3;\n");
    for n in 0..5 {
        let text =
            format!("import {{ LIMIT }} from './limits';\nexport const n{n} = LIMIT + {n};\n");
        write(root, &format!("u{n}.ts"), &text);
    }
    let cut = impact(root, Path::new("limits.ts"), 1, 3).expect("impact");
    assert!(cut.hits.len() == 3 && cut.truncated);
    let all = impact(root, Path::new("limits.ts"), 1, 8).expect("impact");
    assert!(all.hits.len() == 5 && !all.truncated);
}
