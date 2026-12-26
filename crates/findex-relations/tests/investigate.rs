//! What is said about how definitions are connected is in the source, now, and what is not known is said.
#![allow(clippy::expect_used)]
use findex_relations::{investigate, Inquiry, Investigation, Via};
use std::fs;
use std::path::Path;
use tempfile::{tempdir, TempDir};

fn write(root: &Path, path: &str, text: &str) {
    let full = root.join(path);
    fs::create_dir_all(full.parent().expect("parent")).expect("directory");
    fs::write(full, text).expect("write");
}

fn between(from: &str, to: &str) -> Inquiry {
    Inquiry {
        question: String::new(),
        from: Some(from.to_owned()),
        to: Some(to.to_owned()),
        follow: Vec::new(),
        depth: 5,
        budget: 1200,
    }
}

fn ask(root: &Path, from: &str, to: &str) -> Investigation {
    investigate(root, &between(from, to)).expect("answer")
}

/// `main -call-> Service.run -possible-> …`
fn ways(found: &Investigation) -> Vec<String> {
    let one = |path: &findex_relations::EvidencePath| {
        let mut out = path.hops[0].from.name.clone();
        for hop in &path.hops {
            let kind = serde_json::to_value(hop.kind).expect("kind");
            out += &format!(" -{}-> {}", kind.as_str().unwrap_or("?"), hop.to.name);
        }
        out
    };
    found.paths.iter().map(one).collect()
}

/// Every step starts where the one before it ended, and its line is in the file as it is now.
fn holds(root: &Path, found: &Investigation) {
    for path in &found.paths {
        for pair in path.hops.windows(2) {
            assert_eq!(pair[0].to, pair[1].from);
        }
        for hop in &path.hops {
            let text = fs::read_to_string(root.join(&hop.path)).expect("source");
            let line = text.lines().nth(hop.line as usize - 1).expect("line");
            assert_eq!(line.trim(), hop.text.trim());
            assert!(found.digests.contains_key(&hop.path));
        }
    }
}

fn sample() -> TempDir {
    let dir = tempdir().expect("project");
    let root = dir.path();
    write(
        root,
        "app/__init__.py",
        "from .api import handle as entry\n",
    );
    write(root, "app/api.py", "from .service import Service\n\ndef handle(request):\n    service = Service()\n    return service.create(request)\n\ndef unrelated():\n    return 1\n");
    write(root, "app/service.py", "from .store import Store, SqlStore, retry\n\nclass Service:\n    def __init__(self):\n        self.store: Store = SqlStore()\n\n    def create(self, item):\n        return self.persist(item)\n\n    def persist(self, item):\n        self.store.save(item)\n        retry(on_failure)\n\ndef on_failure():\n    log()\n\ndef log():\n    pass\n");
    write(root, "app/store.py", "class Store:\n    def save(self, item):\n        raise NotImplementedError\n\nclass SqlStore(Store):\n    def save(self, item):\n        write_row(item)\n\nclass FileStore(Store):\n    def save(self, item):\n        write_file(item)\n\ndef write_row(item):\n    pass\n\ndef write_file(item):\n    pass\n\ndef retry(callback):\n    callback()\n\ndef mystery(thing):\n    thing.log()\n");
    dir
}

#[test]
fn a_chain_over_files_is_found_step_by_step() {
    let dir = sample();
    let found = ask(dir.path(), "handle", "Service.persist");
    assert_eq!(
        ways(&found),
        ["handle -call-> Service.create -call-> Service.persist"]
    );
    holds(dir.path(), &found);
    assert!(found.searched_every_known_step);
}

#[test]
fn a_call_that_may_land_in_a_replacing_method_is_only_possible() {
    let dir = sample();
    let found = ask(dir.path(), "handle", "write_file");
    assert_eq!(ways(&found), ["handle -call-> Service.create -call-> Service.persist -dispatch-> FileStore.save -call-> write_file"]);
    let path = &found.paths[0];
    assert_eq!(
        serde_json::to_value(path.tier).expect("tier"),
        "possible",
        "a path is as sure as its least sure step"
    );
    assert!(path.hops[2]
        .through
        .as_deref()
        .expect("declared")
        .ends_with("app/store.py:2"));
    holds(dir.path(), &found);
}

#[test]
fn a_function_that_is_handed_over_is_not_called_a_call() {
    let dir = sample();
    let found = ask(dir.path(), "handle", "log");
    assert_eq!(ways(&found), ["handle -call-> Service.create -call-> Service.persist -passes-> on_failure -call-> log"]);
    assert!(found.render().contains("when it runs is not known"));
}

#[test]
fn only_the_kinds_asked_for_are_followed() {
    let dir = sample();
    let mut inquiry = between("handle", "write_file");
    inquiry.follow = vec![Via::Call];
    assert!(investigate(dir.path(), &inquiry)
        .expect("answer")
        .paths
        .is_empty());
    inquiry.follow = vec![Via::Extends];
    inquiry.from = Some("FileStore".to_owned());
    inquiry.to = Some("Store".to_owned());
    let found = investigate(dir.path(), &inquiry).expect("answer");
    assert_eq!(ways(&found), ["FileStore -extends-> Store"]);
}

#[test]
fn no_path_is_made_up() {
    let dir = sample();
    // The other way round, between strangers, and past the depth.
    for (from, to) in [
        ("Service.persist", "handle"),
        ("unrelated", "write_row"),
        ("write_row", "write_file"),
    ] {
        let found = ask(dir.path(), from, to);
        assert!(found.paths.is_empty(), "{from} {to}: {:?}", ways(&found));
        assert!(
            found.searched_every_known_step,
            "{from} {to}: {:?}",
            found.notes
        );
    }
    let mut near = between("handle", "write_file");
    near.depth = 3;
    assert!(investigate(dir.path(), &near)
        .expect("answer")
        .paths
        .is_empty());
}

#[test]
fn a_call_by_the_name_that_cannot_be_bound_leaves_the_question_open() {
    let dir = sample();
    let found = ask(dir.path(), "mystery", "log");
    assert!(found.paths.is_empty());
    assert!(!found.searched_every_known_step);
    assert_eq!(found.unresolved.len(), 1);
    assert_eq!(found.unresolved[0].text.trim(), "thing.log()");
    assert!(found.render().contains("INCOMPLETE"));
}

#[test]
fn a_name_with_several_owners_is_said_to_be_ambiguous() {
    let dir = sample();
    let found = ask(dir.path(), "handle", "save");
    assert_eq!(found.to.len(), 3);
    assert!(found.notes[0].contains("names 3 definitions"));
    let nobody = ask(dir.path(), "handle", "nobody");
    assert!(nobody.paths.is_empty() && !nobody.searched_every_known_step);
}

#[test]
fn answers_follow_edits_renames_and_deletions() {
    let dir = sample();
    let root = dir.path();
    assert_eq!(ask(root, "handle", "write_row").paths.len(), 1);
    // A line in front of it all: same path, new lines.
    let service = fs::read_to_string(root.join("app/service.py")).expect("read");
    write(root, "app/service.py", &format!("import os\n{service}"));
    let moved = ask(root, "handle", "write_row");
    assert_eq!(moved.paths.len(), 1);
    holds(root, &moved);
    // The call goes away.
    let cut = service.replace("self.store.save(item)", "pass");
    write(root, "app/service.py", &cut);
    assert!(ask(root, "handle", "write_row").paths.is_empty());
    // It comes back under another file name.
    write(root, "app/service.py", &service);
    fs::rename(root.join("app/store.py"), root.join("app/disk.py")).expect("rename");
    assert!(ask(root, "handle", "write_row").paths.is_empty());
    write(
        root,
        "app/service.py",
        &service.replace(".store import", ".disk import"),
    );
    let renamed = ask(root, "handle", "write_row");
    assert_eq!(renamed.paths.len(), 1);
    assert!(renamed.paths[0]
        .hops
        .iter()
        .all(|h| h.path != "app/store.py"));
    fs::remove_file(root.join("app/disk.py")).expect("delete");
    let gone = ask(root, "handle", "write_row");
    assert!(gone.paths.is_empty() && !gone.searched_every_known_step);
}

#[test]
fn a_question_in_words_finds_its_ends_and_never_claims_to_be_complete() {
    let dir = sample();
    let mut inquiry = between("", "");
    (inquiry.from, inquiry.to) = (None, None);
    inquiry.question =
        "How does handling a request end up writing a row into the SQL store?".to_owned();
    let found = investigate(dir.path(), &inquiry).expect("answer");
    holds(dir.path(), &found);
    assert!(!found.searched_every_known_step);
    let text = found.render();
    assert!(
        text.contains("handle") && text.contains("write_row"),
        "{text}"
    );
    let again = investigate(dir.path(), &inquiry).expect("answer");
    assert_eq!(text, again.render(), "the same question, the same answer");
    for budget in [100, 200, 400] {
        inquiry.budget = budget;
        let small = investigate(dir.path(), &inquiry).expect("answer");
        let used = findex_index::estimated_tokens(&small.render());
        assert!(
            used <= budget.max(100),
            "{budget}: {used}\n{}",
            small.render()
        );
    }
}

#[test]
fn circles_end() {
    let dir = tempdir().expect("project");
    write(
        dir.path(),
        "a.ts",
        "import { b } from './b';\nexport function a() { b(); a(); }\nexport function far() {}\n",
    );
    write(dir.path(), "b.ts", "import { a } from './a';\nexport function b() { a(); c(); }\nexport const c = () => { b(); };\n");
    assert_eq!(ways(&ask(dir.path(), "a", "c")), ["a -call-> b -call-> c"]);
    let none = ask(dir.path(), "a", "far");
    assert!(none.paths.is_empty() && none.searched_every_known_step);
    let json = serde_json::to_value(&none).expect("json");
    let means = json["missing_path_means"]
        .as_str()
        .expect("said in the data too");
    assert!(means.contains("no proof") && json.get("complete").is_none());
    assert!(ask(dir.path(), "a", "c").missing_path_means.is_none());
}

#[test]
fn a_long_path_keeps_to_a_small_budget() {
    let dir = tempdir().expect("project");
    let name = |i: usize| format!("a_function_with_quite_a_long_name_number_{i}");
    let mut text = String::new();
    for i in 0..8 {
        text.push_str(&format!("def {}():\n    {}()\n\n", name(i), name(i + 1)));
    }
    text.push_str(&format!("def {}():\n    pass\n", name(8)));
    write(dir.path(), "chain.py", &text);
    for budget in [100, 150, 200, 400, 1200] {
        let mut inquiry = between(&name(0), &name(8));
        (inquiry.depth, inquiry.budget) = (8, budget);
        let found = investigate(dir.path(), &inquiry).expect("answer");
        assert_eq!(found.paths[0].hops.len(), 8);
        let text = found.render();
        let used = findex_index::estimated_tokens(&text);
        assert!(used <= budget, "{budget}: {used}\n{text}");
        assert_eq!(
            budget < 200,
            text.contains("INCOMPLETE"),
            "{budget}\n{text}"
        );
    }
}
