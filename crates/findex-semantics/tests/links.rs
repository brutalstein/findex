//! What a written name leads to, one behaviour per case. `//:` or `#:` at the end of a line gives the expected targets of
//! its calls (`name=file:line`), `?` for unknown and `-` for outside the project.
#![allow(clippy::expect_used, clippy::panic)]

use findex_semantics::query::Tier;
use findex_semantics::{LinkKind, Program, Source, Status};
use std::collections::BTreeMap;
use std::rc::Rc;

struct Files(BTreeMap<String, String>);

impl Source for Files {
    fn paths(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> Option<String> {
        self.0.get(path).cloned()
    }
}

fn program(files: &[(&str, &str)]) -> Program {
    let files = files
        .iter()
        .map(|(p, t)| ((*p).to_owned(), (*t).to_owned()));
    Program::new(Rc::new(Files(files.collect())))
}

/// Checks every line that carries an expectation; at least one has to.
fn check(files: &[(&str, &str)]) {
    let mut program = program(files);
    let mut checked = 0;
    for (path, text) in files {
        let links = program.links(path, &|_| true);
        for (index, line) in text.lines().enumerate() {
            let Some((_, wanted)) = line.split_once("//:").or_else(|| line.split_once("#:")) else {
                continue;
            };
            for one in wanted.split_whitespace() {
                let (name, target) = one.split_once('=').expect("name=target");
                let link = links
                    .iter()
                    .find(|l| {
                        l.kind == LinkKind::Call && l.line as usize == index + 1 && l.name == name
                    })
                    .unwrap_or_else(|| panic!("no call of {name} at {path}:{}", index + 1));
                let mut got: Vec<String> = link
                    .to
                    .iter()
                    .map(|t| format!("{}:{}", t.path, t.line))
                    .collect();
                got.sort();
                let got = match (got.is_empty(), link.status) {
                    (false, _) => got.join(","),
                    (true, Status::External) => "-".to_owned(),
                    (true, _) => "?".to_owned(),
                };
                assert_eq!(got, target, "{name} at {path}:{}: {line}", index + 1);
                checked += 1;
            }
        }
    }
    assert!(checked > 0);
}

#[test]
fn same_names_are_told_apart_by_import() {
    check(&[
        ("a.ts", "export function run() {}\n"),
        ("b.ts", "export function run() {}\n"),
        (
            "c.ts",
            "import { run } from './a';\nimport { run as other } from './b';\nrun(); //: run=a.ts:1\nother(); //: other=b.ts:1\n",
        ),
    ]);
    check(&[
        ("pkg/__init__.py", ""),
        ("pkg/a.py", "def run(): pass\n"),
        ("pkg/b.py", "def run(): pass\n"),
        (
            "pkg/c.py",
            "from .a import run\nfrom . import b\nrun() #: run=pkg/a.py:1\nb.run() #: run=pkg/b.py:1\n",
        ),
    ]);
}

#[test]
fn re_exports_and_default_exports_are_followed() {
    check(&[
        ("impl.ts", "export default function make() {}\nexport class Box { open() {} }\n"),
        ("index.ts", "export { default as build } from './impl';\nexport * from './impl';\nexport * as all from './impl';\n"),
        (
            "use.ts",
            "import { build, Box, all } from './index';\nbuild(); //: build=impl.ts:1\nnew Box().open(); //: Box=impl.ts:2 open=impl.ts:2\nnew all.Box(); //: Box=impl.ts:2\n",
        ),
    ]);
    check(&[
        ("lib/__init__.py", "from .core import *\nfrom .core import _hidden as shown\n"),
        ("lib/core.py", "__all__ = ['go']\ndef go(): pass\ndef left(): pass\ndef _hidden(): pass\n"),
        (
            "use.py",
            "import lib\nfrom lib import go, shown\ngo() #: go=lib/core.py:2\nshown() #: shown=lib/core.py:4\nlib.left() #: left=?\n",
        ),
    ]);
}

#[test]
fn a_package_is_never_a_local_namesake() {
    check(&[
        ("src/get.ts", "export function get() {}\nexport function parse() {}\n"),
        (
            "src/use.ts",
            "import { get } from 'lodash';\nget({}); //: get=-\nJSON.parse('1'); //: parse=-\nnew Map().get(1); //: get=-\n",
        ),
    ]);
    check(&[
        ("tool.py", "def loads(x): pass\ndef get(x): pass\n"),
        (
            "use.py",
            "import json, requests\njson.loads('1') #: loads=-\nrequests.get('x') #: get=-\n{}.get(1) #: get=-\n",
        ),
    ]);
}

#[test]
fn inner_names_hide_outer_ones() {
    check(&[(
        "a.ts",
        "function f() {}\nfunction g(f: () => void) {\n  f(); //: f=?\n}\nfunction h() {\n  function f() {}\n  f(); //: f=a.ts:6\n  { const f = () => 1; f(); } //: f=a.ts:8\n}\nf(); //: f=a.ts:1\n",
    )]);
    check(&[(
        "a.py",
        "def f(): pass\nclass A:\n    def f(self): pass\n    def g(self):\n        f() #: f=a.py:1\n        self.f() #: f=a.py:3\ndef h(f):\n    f() #: f=?\n",
    )]);
}

#[test]
fn receivers_get_their_type_from_values_annotations_and_returns() {
    check(&[(
        "a.ts",
        "class A { go() { return new B(); } }\nclass B { go() { return 1; } }\nclass C { constructor(private a: A, public b = new B()) {}\n  run() {\n    this.a.go(); //: go=a.ts:1\n    this.b.go(); //: go=a.ts:2\n    this.a.go().go(); //: go=a.ts:1\n  }\n}\nconst all: A[] = [];\nfor (const one of all) one.go(); //: go=a.ts:1\nall.map(x => x.go()).forEach(y => y.go()); //: go=a.ts:1\nasync function p(q: Promise<B>) { (await q).go(); } //: go=a.ts:2\nfunction n(v: A | string) { if (typeof v !== 'string') v.go(); } //: go=a.ts:1\n",
    )]);
    check(&[(
        "a.py",
        "from __future__ import annotations\nclass A:\n    def go(self) -> B: ...\nclass B:\n    def go(self): pass\nclass C:\n    def __init__(self, a: A):\n        self.a = a\n        self.b = B()\n    def run(self):\n        self.a.go() #: go=a.py:3\n        self.b.go() #: go=a.py:5\ndef f(xs: list[A]):\n    for x in xs:\n        x.go().go() #: go=a.py:3\n    y = [x.go() for x in xs]\n    y[0].go() #: go=a.py:5\ndef g(v):\n    v.go() #: go=?\n    if isinstance(v, A):\n        v.go() #: go=a.py:3\n",
    )]);
}

#[test]
fn members_come_from_the_nearest_base() {
    check(&[(
        "a.ts",
        "interface I { stop(): void }\nabstract class A implements I { stop() {} go() {} }\nclass B extends A { go() { super.go(); } } //: go=a.ts:2\nfunction f(i: I, b: B) {\n  i.stop(); //: stop=a.ts:1\n  b.stop(); //: stop=a.ts:2\n  b.go(); //: go=a.ts:3\n}\n",
    )]);
    check(&[(
        "a.py",
        "class Base:\n    def go(self): pass\nclass Left(Base):\n    def go(self): pass\nclass Right(Base):\n    def go(self): pass\n    def on(self): pass\nclass Both(Left, Right):\n    def run(self):\n        self.go() #: go=a.py:4\n        super().go() #: go=a.py:4\n        self.on() #: on=a.py:7\n",
    )]);
}

#[test]
fn functions_keep_their_identity_as_values() {
    check(&[(
        "a.ts",
        "function f() { return { stop() {} }; }\nconst g = f;\nconst table = { f, h: () => 1 };\ng().stop(); //: g=a.ts:1 stop=a.ts:1\ntable.f(); //: f=a.ts:1\ntable.h(); //: h=a.ts:3\nfunction twice(k: () => void) { k(); } //: k=?\ntwice(f); //: twice=a.ts:7\n",
    )]);
}

#[test]
fn project_files_decide_where_an_import_leads() {
    check(&[
        ("tsconfig.json", "{ // comment\n \"compilerOptions\": { \"baseUrl\": \".\", \"paths\": { \"@/*\": [\"src/*\"], } } }"),
        ("package.json", "{\"workspaces\":[\"packages/*\"]}"),
        ("packages/kit/package.json", "{\"name\":\"@me/kit\",\"exports\":{\".\":\"./dist/main.js\"},\"types\":\"./src/main.ts\"}"),
        ("packages/kit/src/main.ts", "export function kit() {}\n"),
        ("src/x.ts", "export function x() {}\n"),
        ("app/use.ts", "import { x } from '@/x';\nimport { kit } from '@me/kit';\nx(); //: x=src/x.ts:1\nkit(); //: kit=packages/kit/src/main.ts:1\n"),
    ]);
    check(&[
        ("src/pack/__init__.py", ""),
        ("src/pack/m.py", "def f(): pass\n"),
        (
            "tests/t.py",
            "from pack.m import f\nf() #: f=src/pack/m.py:1\n",
        ),
    ]);
}

#[test]
fn a_workspace_package_is_found_without_its_manifest() {
    let user = "import { get } from 'store/v4';\nget(); //: get=packages/store/src/v4/index.ts:1\n";
    let manifest = r#"{"name": "app", "dependencies": {"store": "workspace:*"}}"#;
    let store = "export function get() {}\n";
    check(&[
        ("packages/app/package.json", manifest),
        ("packages/app/use.ts", user),
        ("packages/store/src/v4/index.ts", store),
    ]);
    // Any other version may come from the registry, and of two folders neither is known to be meant.
    let user = "import { get } from 'store/v4';\nget(); //: get=-\n";
    check(&[
        (
            "packages/app/package.json",
            &manifest.replace("workspace:*", "^4.0.0"),
        ),
        ("packages/app/use.ts", user),
        ("packages/store/src/v4/index.ts", store),
    ]);
    check(&[
        ("packages/app/package.json", manifest),
        ("packages/app/use.ts", user),
        ("packages/store/src/v4/index.ts", store),
        ("old/store/src/v4/index.ts", store),
    ]);
}

#[test]
fn callers_through_other_names_and_bases_are_found() {
    let mut program = program(&[
        ("a.ts", "export function make() {}\nexport default make;\nexport abstract class A { go() {} }\nexport class B extends A { go() {} }\n"),
        ("b.ts", "import build, { make as fab } from './a';\nbuild();\nfab();\n"),
        ("c.ts", "import { A } from './a';\nexport function run(a: A) { a.go(); }\nfunction x(v) { v.go(); }\n"),
        ("d.ts", "import { run } from './c';\nfunction outer() { run(null!); }\n"),
    ]);
    let make = program.definitions_of("make", None, None);
    let found = program.incoming(make[0]);
    let calls: Vec<_> = found
        .relations
        .iter()
        .filter(|r| r.link.kind == LinkKind::Call)
        .map(|r| (r.link.path.as_str(), r.link.line, r.tier))
        .collect();
    assert_eq!(
        calls,
        [("b.ts", 2, Tier::Inferred), ("b.ts", 3, Tier::Inferred)]
    );
    // A call bound to the base may run the override; one on an unknown receiver stays unknown.
    let go = program.definitions_of("go", Some("B"), None);
    let tiers: Vec<_> = program
        .incoming(go[0])
        .relations
        .iter()
        .filter(|r| r.link.kind == LinkKind::Call)
        .map(|r| (r.link.line, r.tier))
        .collect();
    assert_eq!(tiers, [(2, Tier::Possible), (3, Tier::Unresolved)]);
    let outer = program.definitions_of("outer", None, None)[0];
    let chain = program.reach(&go, Some(outer), false, 4, 50);
    let from: Vec<_> = chain
        .steps
        .iter()
        .filter_map(|s| Some(s.relation.link.from.as_ref()?.name.as_str()))
        .collect();
    assert_eq!(from, ["outer", "run"]);
}

#[test]
fn hostile_nesting_is_refused_not_followed() {
    let deep = format!("x = {}{}\n", "[".repeat(50_000), "]".repeat(50_000));
    let mut program = program(&[("a.py", &deep), ("b.py", "def f(): pass\nf()\n")]);
    assert!(program.links("a.py", &|_| true).is_empty());
    let links = program.links("b.py", &|_| true);
    assert_eq!(links[0].to[0].line, 1);
}

#[test]
fn recursive_types_and_imports_end() {
    check(&[
        ("a.ts", "import { B } from './b';\nexport class A { b = new B(); go(): A { return this.b.a.go(); } } //: B=b.ts:2 go=a.ts:2\n"),
        ("b.ts", "import { A } from './a';\nexport class B { a = new A(); }\nexport * from './a';\n"),
    ]);
    check(&[(
        "a.py",
        "x = y\ny = x\nx() #: x=?\ndef f(n): return f(n - 1) #: f=a.py:4\nf(1).z() #: z=?\n",
    )]);
}

#[test]
fn a_package_can_import_its_own_modules_by_its_full_name() {
    check(&[
        ("pkg/__init__.py", "from pkg import cli, sql\n"),
        ("pkg/cli.py", "def main(): pass\n"),
        ("pkg/sql.py", "class Token: pass\n"),
        (
            "pkg/engine/__init__.py",
            "from pkg import sql\nsql.Token() #: Token=pkg/sql.py:1\n",
        ),
        (
            "tests/test_cli.py",
            "import pkg\npkg.cli.main() #: main=pkg/cli.py:1\n",
        ),
        // A module named like a library still means the library.
        ("json.py", "import json\njson.dumps(1) #: dumps=-\n"),
    ]);
}

#[test]
fn a_limit_on_all_files_together_keeps_the_first_and_is_lifted_again() {
    let body = "class Box:\n    def open(self): return self\nBox().open().open()\nBox().open()\n";
    let files = [("a.py", body), ("b.py", body)];
    let paths = [("a.py".to_owned(), 1, 9), ("b.py".to_owned(), 1, 9)];
    let all = program(&files).links_within(&paths, u64::MAX);
    let mut bounded = program(&files);
    let some = bounded.links_within(&paths, 1);
    assert!(!some.is_empty() && some.len() < all.len());
    assert!(some.iter().zip(&all).all(|(a, b)| a.line == b.line));
    assert!(bounded.links_within(&paths, 0).is_empty());
    let after = bounded.links("b.py", &|_| true).len();
    assert_eq!(after, program(&files).links("b.py", &|_| true).len());
}

#[test]
fn only_what_the_given_lines_use_and_replace_is_resolved() {
    let files = [(
        "a.py",
        "class A:\n    def go(self): pass\nclass B(A):\n    def go(self):\n        return run()\ndef run():\n    return B().go()\n",
    )];
    let found = |first, last| {
        let links = program(&files).links_within(&[("a.py".to_owned(), first, last)], u64::MAX);
        let links = links.iter().map(|l| (l.line, l.name.clone()));
        links.collect::<Vec<_>>()
    };
    assert_eq!(found(4, 5), [(5, "run".to_owned()), (4, "go".to_owned())]);
    assert_eq!(found(6, 7), [(7, "B".to_owned()), (7, "go".to_owned())]);
    assert!(found(1, 2).is_empty());
}
