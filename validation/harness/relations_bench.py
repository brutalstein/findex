"""Grades call, reference, base-class, override and import relationships against compiler answers.

`run` builds each tool's own graph for the pinned repositories (relations_corpus.py) and stores its relationships in one
shape; `score` grades every tool by the same rules against relations_oracle.mjs (TypeScript checker) and relations_oracle.py
(pyright). Rules, chosen before any score was read:

  call site   a written call, `new` or decorator whose compiler answer is a function, method or class of the repository.
              Found when the tool links that line to the declaration the compiler names. A class and its constructor are one
              target; any overload or member of a union counts.
  precision   links on lines where the compiler read a call of that name. Wrong when it binds elsewhere: another
              declaration, a variable or parameter, or a package. Not judged when the compiler does not know either.
  call edge   the same, per pair (enclosing function, target), counted once. An enclosing function at any level counts,
              since tools disagree on whom a nested function's calls belong to.
  alias       `const f = g`, `{ f: g }` or `ib = attrib` may be answered with the constant or with what it stands for.
  stub        a declaration in `x.d.ts` or `x.pyi` and that name in `x.js` or `x.py` beside it are one target.
  line        a tool that stores no column may give the line of the name or the first line of the call expression.
  dispatch    a wrong link to a method that overrides the right one, or that it overrides. Counted as wrong, and shown apart.

Usage: python relations_bench.py run --home DIR --split dev|holdout --tool NAME [...]
       python relations_bench.py score --home DIR --split dev|holdout --tool NAME [...] [--misses NAME] [--out FILE]
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import json
import os
from pathlib import Path
import random
import shutil
import sqlite3
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
CORPUS = HERE.parent / "golden" / "relations_corpus.json"
CALLABLE = {"function", "method", "class"}
NAMED = CALLABLE | {"type"}


def key(name: str) -> str:
    return name.replace("/", "__")


def repositories(split: str) -> list[tuple[str, str]]:
    corpus = json.loads(CORPUS.read_text(encoding="utf-8"))[split]
    return [(language, name) for language, names in corpus.items() for name in names]


# ---------------------------------------------------------------- tools

def clean_tree(home: Path, name: str) -> Path:
    """The listed source files and project settings only: no tool gets installed packages or a ready-made index."""
    tree, plain = home / "repos" / key(name), home / "plain" / key(name)
    if not plain.exists():
        done = subprocess.run(["git", "-C", str(tree), "ls-files"], capture_output=True, text=True, check=True)
        for file in done.stdout.split("\n"):
            source = tree / file
            if file and source.is_file() and not source.is_symlink():
                (plain / file).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(source, plain / file)
        for command in (["init", "-q"], ["add", "-A"], ["-c", "user.name=b", "-c", "user.email=b@b", "commit", "-qm", "x"]):
            subprocess.run(["git", "-C", str(plain), "-c", "core.hooksPath=/dev/null", *command], check=True, capture_output=True)
    return plain


def codegraph(exe: Path, tree: Path, state: Path) -> dict:
    env = {**os.environ, "KIT_CONFIG_DIR": str(state), "KIT_DATA_DIR": str(state)}
    subprocess.run([str(exe), "index", str(tree)], env=env, check=True, capture_output=True)
    db = sqlite3.connect(next(state.rglob("graph.db")))
    row = """select e.kind, f.path, e.line, e.col, e.name, a.start_line, tf.path, t.start_line, t.end_line, t.name, e.confidence, p.start_line, p.name, p.kind
             from edges e join files f on f.id = e.file_id left join symbols a on a.id = e.from_symbol
             left join symbols t on t.id = e.to_symbol left join files tf on tf.id = t.file_id left join symbols p on p.id = t.parent_id"""
    out: dict = {"links": []}
    for kind, path, line, col, name, caller, tpath, tline, tend, tname, sure, *_ in db.execute(row):
        if tpath:
            out["links"].append([kind, path, line, col, name, caller or 0, tpath, tline, tend, tname, sure])
    return out


def repowise(exe: Path, tree: Path, state: Path) -> dict:
    """`exe` is the Python of an environment with repowise; the graph is built the way its own accuracy gate builds it."""
    code = """
import json, sys
from pathlib import Path
from repowise.core.ingestion import ASTParser, FileTraverser, GraphBuilder, wire_tsconfig_resolver
repo = Path(sys.argv[1]); builder, parser = GraphBuilder(repo), ASTParser()
for info in FileTraverser(repo).traverse():
    builder.add_file(parser.parse_file(info, Path(info.abs_path).read_bytes()))
wire_tsconfig_resolver(builder, repo)
graph, links = builder.build(), []
for a, b, data in graph.edges(data=True):
    s, t = graph.nodes[a], graph.nodes[b]
    kind = data.get("edge_type")
    if not (t.get("node_type") == "symbol" and t.get("file_path")): continue
    if not s.get("file_path"): continue
    lines = data.get("call_lines") or ([data["call_line"]] if data.get("call_line") else [0])
    for line in lines:
        links.append([kind, s["file_path"], line, None, t["name"], s.get("start_line") or 0, t["file_path"], t.get("start_line") or 0, t.get("end_line") or 0, t["name"], str(data.get("confidence"))])
json.dump({"links": links}, open(sys.argv[2], "w"))
"""
    subprocess.run([str(exe), "-c", code, str(tree), str(state / "out.json")], check=True, capture_output=True, env={**os.environ, "HOME": str(state)})
    return json.loads((state / "out.json").read_text())


def codebase_memory(exe: Path, tree: Path, state: Path) -> dict:
    env = {**os.environ, "HOME": str(state)}
    subprocess.run([str(exe), "cli", "index_repository", "--repo-path", str(tree)], env=env, check=True, capture_output=True, timeout=1500)
    path = max((p for p in state.rglob("*.db") if p.name not in ("_config.db", "activity.db")), key=lambda p: p.stat().st_size)
    out: dict = {"links": []}
    row = """select e.type, a.file_path, a.start_line, b.file_path, b.start_line, b.end_line, b.name, e.properties, a.label
             from edges e join nodes a on a.id = e.source_id join nodes b on b.id = e.target_id"""
    for kind, path_, caller, tpath, tline, tend, tname, extra, label in sqlite3.connect(path).execute(row):
        if tpath:
            extra = json.loads(extra or "{}")
            out["links"].append([kind, path_, extra.get("line") or 0, None, (extra.get("callee") or tname).split(".")[-1],
                                 0 if label in ("File", "Module") else caller, tpath, tline, tend, tname, str(extra.get("confidence"))])
    return out


def locagent(exe: Path, tree: Path, state: Path) -> dict:
    """`exe` is a Python with LocAgent's packages; LOCAGENT names its checkout. It reads Python only."""
    script = Path(__file__).with_name("locagent_tools.py")
    subprocess.run([str(exe), str(script), "graph", "--locagent", os.environ["LOCAGENT"], "--tree", str(tree), "--out", str(state / "graph.json")], check=True, capture_output=True)
    return json.loads((state / "graph.json").read_text())


def findex(exe: Path, tree: Path, state: Path) -> dict:
    done = subprocess.run([str(exe), str(tree), str(state / "out.json")], check=True, capture_output=True, text=True,
                          env={**os.environ, "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state)})
    return {**json.loads((state / "out.json").read_text()), "note": done.stdout[-300:]}


def ask(exe: Path, tree: Path, state: Path, questions, scip: Path | None = None) -> tuple[list, list[float]]:
    """Asks a running `findex mcp` about every definition in its own index; answers as JSON, with the time each took."""
    sys.path.insert(0, str(HERE))
    from mcp_client import McpProcess
    env = {**os.environ, "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state)}
    subprocess.run([str(exe), "index"], cwd=tree, env=env, check=True, capture_output=True)
    if scip:
        subprocess.run([str(exe), "graph-import-scip", str(scip)], cwd=tree, env=env, check=True, capture_output=True)
    db = sqlite3.connect(next(state.rglob("index.sqlite3")))
    server, answers, times = McpProcess(exe, tree, env), [], []
    try:
        for tool, arguments in questions(db):
            began = time.perf_counter()
            reply = server.request("tools/call", {"name": tool, "arguments": arguments})
            times.append(time.perf_counter() - began)
            content = reply[0]["result"]
            answers.append(json.loads(content["content"][0]["text"]) if not content.get("isError") else {})
    finally:
        server.proc.stdin.close()
        server.proc.wait(20)
    return answers, times


DEFINED = "from symbols where kind in ('function', 'method', 'class', 'type') and (path like '%.py' or path like '%.pyi' or path like '%.%ts%' or path like '%.%js%')"


def product(exe: Path, tree: Path, state: Path, scip: Path | None = None) -> dict:
    """The shipped tool: `findex_trace callers` for every definition of the index. Only what it calls inferred is a link."""
    engine = tree.parent.parent / "graphs" / "findex" / (tree.name + ".json")

    def questions(db):
        # The index names no `const f = (() => …) as F`; the engine's own graph, where it was built, does.
        places = {tuple(row) for row in db.execute(f"select path, start_line {DEFINED}")}
        if engine.exists():
            places |= {(link[6], link[7]) for link in json.loads(engine.read_text())["links"] if link[0] == "call"}
        for path, line in sorted(places):
            yield "findex_trace", {"symbol": f"{path}:{line}", "relationship": "callers", "limit": 5000, "format": "json", **({"compiled": True} if scip else {})}
    answers, times = ask(exe, tree, state, questions, scip)
    links = {}
    for answer in answers:
        for row in answer.get("rows", ()):
            if row["tier"] in ("inferred", "compiler"):
                to, caller = row["to"][0], row["from"]
                name = to["name"].split(".")[-1]
                links[row["path"], row["line"], to["path"], to["line"], caller and caller["line"]] = ["call", row["path"], row["line"], None, name, caller["line"] if caller else 0, to["path"], to["line"], to["end_line"], name, "inferred"]
    return {"links": list(links.values()), "times": times, "cut": sum(a.get("truncated", False) for a in answers)}


def compiled(exe: Path, tree: Path, state: Path) -> dict:
    """The shipped tool with imported compiler evidence (relations_assist.py), which a question has to ask for."""
    return product(exe, tree, state, tree.parent.parent / "scip" / (tree.name + ".scip"))


def before(exe: Path, tree: Path, state: Path, sure: bool = True) -> dict:
    """Findex as it was: `findex_context` for every defined name. A call counts for the one definition it lists; what it calls
    possible belongs, by its own words, to any of the definitions."""
    def questions(db):
        for (name,) in db.execute(f"select distinct name {DEFINED} order by name").fetchall():
            if name.replace("_", "").isalnum():
                yield "findex_context", {"task": f"callers of `{name}`", "budget_tokens": 8000, "format": "json"}
    answers, times = ask(exe, tree, state, questions)
    links = []
    for answer in answers:
        found = [e for e in answer.get("evidence", ()) if e["kind"] == "definition"]
        name = (answer.get("identifiers") or [""])[0]
        for site in answer.get("evidence", ()):
            if site["kind"] == "call" or not sure and site["kind"] == "possible call":
                links += [["call", site["path"], site["line"], None, name, 0, d["path"], d["line"], d["end_line"], name, site["kind"]] for d in found]
    return {"links": links, "times": times, "cut": sum(a.get("truncated", False) for a in answers)}


def before_all(exe: Path, tree: Path, state: Path) -> dict:
    return before(exe, tree, state, sure=False)


BUILDERS = {"codegraph": codegraph, "repowise": repowise, "cbm": codebase_memory, "locagent": locagent, "findex": findex, "product": product, "compiled": compiled, "before": before, "beforeall": before_all}
CALLS = {"codegraph": {"call"}, "repowise": {"calls"}, "cbm": {"CALLS", "DECORATES"}, "locagent": {"invokes"}, **dict.fromkeys(("findex", "product", "compiled", "before", "beforeall"), {"call"})}


def build(job: tuple) -> str:
    home, name, tool, exe = job
    out = home / "graphs" / tool / (key(name) + ".json")
    if out.exists() or tool == "compiled" and not (home / "scip" / (key(name) + ".scip")).exists():
        return ""
    tree, state = clean_tree(home, name), home / "state" / tool / key(name)
    shutil.rmtree(state, ignore_errors=True)
    state.mkdir(parents=True)
    out.parent.mkdir(parents=True, exist_ok=True)
    started = time.perf_counter()
    try:
        got = BUILDERS[tool.split("-")[0]](exe, tree, state)
    except Exception as error:  # noqa: BLE001 - a tool that fails on a repository is reported, never dropped
        detail = getattr(error, "stderr", b"") or b""
        return f"{tool} FAILED on {name}: {error!r}"[:300] + str(detail[-300:])
    out.write_text(json.dumps({"seconds": time.perf_counter() - started, **got}))
    shutil.rmtree(state, ignore_errors=True)
    return f"{tool} {name} {len(got['links'])} links {time.perf_counter() - started:.1f} s"


# ---------------------------------------------------------------- grading

class Truth:
    def __init__(self, path: Path):
        data = json.loads(path.read_text(encoding="utf-8"))
        self.files = data["files"]
        self.lines: dict = defaultdict(list)
        self.kin: dict = defaultdict(set)
        for file, answers in self.files.items():
            for site in answers["sites"]:
                site["file"] = file
                site["direct"] = [t for t in site.get("targets", ())]
                site["targets"] = site["direct"] + site.get("via", [])
                if not site.get("fixed") and site.get("via"):
                    site["callable"] = [t for t in site["direct"] if t[3] in CALLABLE]
                self.lines[(file, site["line"])].append(site)
                if site.get("start", site["line"]) != site["line"]:
                    self.lines[(file, -site["start"])].append(site)
            for one in answers["overrides"]:
                for target in one["targets"]:
                    self.kin[(file, one["line"])].add((target[0], target[1]))
                    self.kin[(target[0], target[1])].add((file, one["line"]))
        # Every declaration some site binds to, and class spans, to fold constructors into their class.
        self.constructors = {}
        for file, answers in self.files.items():
            for site in answers["sites"]:
                chain = site.get("callers") or []
                for inner, outer in zip(chain, chain[1:]):
                    if inner[3] in ("constructor", "__init__", "__new__"):
                        self.constructors[(file, inner[0])] = (file, outer[0])

    def dispatch(self, wrong: tuple, right: list) -> bool:
        seen, pending = set(), [wrong]
        while pending and len(seen) < 500:
            at = pending.pop()
            if at in seen:
                continue
            seen.add(at)
            pending += self.kin.get(at, ())
        return any((t[0], t[1]) in seen for t in right)


def same(link: list, target: list, truth: Truth) -> bool:
    """Does the tool's declaration (path, first and last line, name) cover the compiler's?"""
    _, _, _, _, _, _, path, first, last, name, _ = link
    if path != target[0]:
        stem = target[0].removesuffix(".d.ts").removesuffix(".d.mts").removesuffix(".d.cts").removesuffix(".pyi")
        return stem != target[0] and path in (stem + ".js", stem + ".mjs", stem + ".cjs", stem + ".py") and name == target[4]
    if first <= target[1] <= max(first, last) and (target[1] - first <= 30):
        # The innermost declaration of that name: a class does not stand for its methods, except its constructor.
        if name in ("constructor", "__init__", "__new__"):
            return True
        return target[3] not in CALLABLE or target[4] is None or name.split(".")[-1].strip("#'\"") == target[4]
    if name in ("constructor", "__init__", "__new__") and target[3] == "class":
        return target[1] <= first <= target[1] + 5000 and truth.constructors.get((path, first), (path, target[1])) == (path, target[1])
    return False


def named_targets(truth: Truth, texts: dict) -> None:
    """Adds the declared name to every target, read from the source line the compiler points at."""
    import re
    word = re.compile(rb"[\w$#]+")
    for answers in truth.files.values():
        for group in ("sites", "bases", "imports", "overrides"):
            for site in answers[group]:
                for target in (*site.get("targets", ()), *site.get("via", ())):
                    if len(target) == 4:
                        line = texts[target[0]][target[1] - 1] if target[1] <= len(texts[target[0]]) else b""
                        found = word.match(line, target[2])
                        name = found[0].decode("utf-8", "replace").strip("#") if found else None
                        target.append(name if name not in ("def", "class", "async", "default", "function", "export") else None)


def grade(job: tuple) -> dict:
    home, language, name, tool, split_kind = job
    truth = Truth(home / "truth" / (key(name) + ".json"))
    tree = home / "repos" / key(name)
    texts = {f: (tree / f).read_bytes().split(b"\n") for f in truth.files}
    named_targets(truth, texts)
    path = home / "graphs" / tool / (key(name) + ".json")
    out = {"tool": tool, "language": language, "repo": name, "counts": {}, "misses": [], "wrong": []}
    if not path.exists():
        return {**out, "missing": True}
    data = json.loads(path.read_text())
    out["seconds"] = data.get("seconds")
    kinds = CALLS[tool.split("-")[0]]
    calls = [link for link in data["links"] if link[0] in kinds and link[1] in truth.files]
    by_line = defaultdict(list)
    for link in calls:
        by_line[(link[1], link[2])].append(link)
    said = {(p, line, col): status for p, line, col, _, status in data.get("open", ())}
    count: Counter = Counter()
    lined = sum(link[2] > 0 for link in calls) > 0.5 * len(calls)

    def wanted(site: dict) -> list:
        return site["callable"] if "callable" in site else [t for t in site["targets"] if t[3] in CALLABLE]

    # Call sites.
    for file, answers in truth.files.items():
        for site in answers["sites"]:
            if site["kind"] == "reference" or not (right := wanted(site)):
                continue
            count["sites"] += 1
            links = by_line[(file, site["line"])]
            if site.get("start", site["line"]) != site["line"]:
                links = links + [l for l in by_line[(file, site["start"])] if l[3] is None]
            if any(same(l, t, truth) for l in links for t in right):
                count["site_hits"] += 1
            else:
                # What the tool says about a call it did not link; only the engine's own graph records it.
                if "open" in data:
                    count["missed_" + said.get((file, site["line"], site["col"]), "silent").lower()] += 1
                out["misses"].append([file, site["line"], site["col"], site["name"], right[0][:4], [l[6:10] for l in links if l[4] == site["name"]][:2]])
    def verdict(link: list, sites: list) -> str:
        """right, wrong, dispatch or unjudged, for one link and the compiler's sites it may come from."""
        if any(same(link, t, truth) for s in sites for t in s.get("targets", ())):
            return "right"
        rivals = [s for s in sites if s["name"] in (link[4], link[9]) and (link[3] is None or not placed or s["col"] == link[3])]
        if not rivals:
            return "nosite"
        if any(s["status"] == "unknown" or s.get("any") for s in rivals):
            return "unjudged"
        near = [t for s in rivals for t in wanted(s)]
        return "dispatch" if near and truth.dispatch((link[6], link[7]), near) else "wrong"

    # Does the tool's column mean the start of the called name? Then a line with two calls of one name is told apart.
    placed = sum(any(s["col"] == l[3] for s in truth.lines[(l[1], l[2])]) for l in calls[:2000]) > 0.9 * len(calls[:2000])
    seen = set()
    for link in calls:
        at = (link[1], link[2], link[3], link[6], link[7])
        if link[2] <= 0 or at in seen:
            continue
        seen.add(at)
        sites = [s for s in truth.lines[(link[1], link[2])] + (truth.lines[(link[1], -link[2])] if link[3] is None else []) if s["kind"] != "reference"]
        result = verdict(link, sites)
        count["site_" + result] += 1
        if result in ("wrong", "dispatch", "nosite"):
            out["wrong"].append([result, *link[1:5], link[6:10], [s.get("targets", s["status"]) for s in sites if s["name"] in (link[4], link[9])][:1], link[10]])

    # Call edges: (enclosing function, target).
    spans: dict = defaultdict(list)
    expected: dict = {}
    for file, answers in truth.files.items():
        for site in answers["sites"]:
            if site["kind"] == "reference":
                continue
            chain = [c for c in site.get("callers", ())]
            for c in chain:
                spans[(file, c[0], c[1], c[2])].append(site)
            inner = chain[0][0] if chain else 0
            if not chain:
                spans[(file, 0, 0, 10**9)].append(site)
            for t in wanted(site)[:1]:
                expected.setdefault((file, inner, t[0], t[1]), [chain, wanted(site)])
    starts: dict = defaultdict(list)
    for (file, declared, first, last), sites in spans.items():
        starts[file].append((declared, first, last, sites))
    pairs = {}
    for link in calls:
        pairs.setdefault((link[1], link[5], link[6], link[7]), link)
    linked = defaultdict(list)
    for link in pairs.values():
        linked[(link[6], link[1])].append(link)
    for (file, _, tfile, _), (chain, right) in expected.items():
        count["edges"] += 1
        levels = [(c[0], c[1]) for c in chain]
        for link in linked[(tfile, file)]:
            caller = link[5]
            if (caller == 0 and not chain or any(min(a, b) <= caller <= max(a, b) for a, b in levels) or caller <= 1 and not chain) and any(same(link, t, truth) for t in right):
                count["edge_hits"] += 1
                break
    for link in pairs.values():
        caller = link[5]
        around = [s for d, f, l, sites in starts[link[1]] for s in sites if (d == 0 and caller <= 1) or d and min(d, f) <= caller <= max(d, f)]
        result = verdict(link, around)
        count["edge_" + result] += 1

    # References to functions, methods, classes and types; bases; overrides; imports: tools that record positions.
    if tool.startswith(("codegraph", "findex", "names")):
        every = defaultdict(list)
        for link in data["links"]:
            if link[0] not in ("override", "import", "base") and link[1] in truth.files:
                every[(link[1], link[2])].append(link)
        for file, answers in truth.files.items():
            for site in answers["sites"]:
                # A variable whose value may change is not a reference to the function it happened to be given.
                right = [t for t in (site["direct"] if "callable" in site else site["targets"]) if t[3] in NAMED]
                if right:
                    count["refs"] += 1
                    hit = any(same(l, t, truth) for l in every[(file, site["line"])] for t in right)
                    count["ref_hits"] += hit
                    if not hit and site["kind"] == "reference":
                        out.setdefault("ref_misses", []).append([file, site["line"], site["col"], site["name"], right[0][:4]])
        seen = set()
        for (file, line), links in every.items():
            for link in links:
                at = (file, line, link[3], link[6], link[7])
                if at in seen:
                    continue
                seen.add(at)
                result = verdict(link, truth.lines[(file, line)])
                count["ref_" + result] += 1
                if result in ("wrong", "dispatch") and link[0] != "call":
                    out.setdefault("ref_wrong", []).append([result, *link[:5], link[6:10], [s.get("targets", s["status"]) for s in truth.lines[(file, line)] if s["name"] == link[4]][:1]])
    base_kinds = {"codegraph": {"impl", "inherit"}, "repowise": {"extends", "implements", "inherits"}, "cbm": {"INHERITS", "IMPLEMENTS"}, "findex": {"base"}}.get(tool.split("-")[0], set())
    bases = {}
    for link in data["links"]:
        if link[0] in base_kinds and link[1] in truth.files:
            bases.setdefault((link[1], link[5], link[6], link[7]), link)
    owners = defaultdict(list)
    for file, answers in truth.files.items():
        for base in answers["bases"]:
            owners[(file, base["owner"][0])].append(base)
            right = [t for t in base.get("targets", ()) if t[3] in ("class", "type")]
            if right:
                count["bases"] += 1
                hit = any(l[1] == file and abs(l[5] - base["owner"][0]) <= 30 and l[5] <= base["owner"][0] and same(l, t, truth) for l in bases.values() for t in right)
                count["base_hits"] += hit
                if not hit:
                    out.setdefault("base_misses", []).append([file, base["line"], base["name"], right[0]])
    for link in bases.values():
        mine = [b for (f, line), bs in owners.items() if f == link[1] and 0 <= line - link[5] <= 30 for b in bs]
        if any(same(link, t, truth) for b in mine for t in b.get("targets", ())):
            count["base_right"] += 1
        elif any(b["name"] in (link[4], link[9]) and b["status"] != "unknown" for b in mine):
            count["base_wrong"] += 1
            out.setdefault("base_errors", []).append(link)
        else:
            count["base_unjudged"] += 1
    over_kinds = {"findex": {"override"}, "cbm": {"OVERRIDE"}, "repowise": {"method_overrides", "method_implements"}, "codegraph": set()}.get(tool.split("-")[0], set())
    if over_kinds:
        overs = defaultdict(list)
        for link in data["links"]:
            if link[0] in over_kinds and link[1] in truth.files:
                overs[(link[1], link[5])].append(link)
        for file, answers in truth.files.items():
            for one in answers["overrides"]:
                count["overrides"] += 1
                count["override_hits"] += any(any(same(l, t, truth) for t in one["targets"]) for line in range(max(1, one["line"] - 12), one["line"] + 1) for l in overs[(file, line)])
    if any(link[0] == "import" for link in data["links"]):
        imports = defaultdict(list)
        for link in data["links"]:
            if link[0] == "import":
                imports[(link[1], link[2], link[4])].append(link)
        for file, answers in truth.files.items():
            for one in answers["imports"]:
                got = imports[(file, one["line"], one["name"])]
                right = [t for t in one.get("targets", ()) if t[3] in NAMED]
                if right:
                    count["imports"] += 1
                    hit = any(same(l, t, truth) for l in got for t in right)
                    count["import_hits"] += hit
                    if not hit:
                        out.setdefault("import_misses", []).append([file, one["line"], one["name"], right[0], got[:1]])
                if got and one["status"] != "unknown":
                    count["import_judged"] += 1
                    count["import_right"] += any(same(l, t, truth) for l in got for t in one.get("targets", ()))
    out["counts"], out["lined"] = dict(count), lined
    return out


MEASURES = {"site": ("site_hits", "sites", "site_right", ("site_wrong", "site_dispatch")),
            "edge": ("edge_hits", "edges", "edge_right", ("edge_wrong", "edge_dispatch")),
            "ref": ("ref_hits", "refs", "ref_right", ("ref_wrong", "ref_dispatch")),
            "base": ("base_hits", "bases", "base_right", ("base_wrong",)),
            "import": ("import_hits", "imports", "import_right", ())}


def rates(rows: list[dict], measure: str) -> tuple[float, float, float] | None:
    hits, total, right, wrong = MEASURES[measure]
    get = lambda k: sum(r["counts"].get(k, 0) for r in rows)
    if not get(total) or not get(right):
        return None
    bad = get("import_judged") - get("import_right") if measure == "import" else sum(get(w) for w in wrong)
    recall, precision = get(hits) / get(total), get(right) / (get(right) + bad)
    return precision, recall, 2 * precision * recall / (precision + recall) if precision + recall else 0.0


def difference(rows: list[dict], a: str, b: str, measure: str) -> dict:
    """a - b in pooled and in mean-per-repository precision, recall and F1; 5,000 resamples of repositories."""
    mine, other = ({r["repo"]: r for r in rows if r["tool"] == t} for t in (a, b))
    repos = [n for n in mine if n in other and rates([mine[n]], measure) and rates([other[n]], measure)]
    rng, out = random.Random(20261225), {"repositories": len(repos)}
    def both(names: list[str]) -> list[float]:
        x, y = rates([mine[n] for n in names], measure), rates([other[n] for n in names], measure)
        single = [[p - q for p, q in zip(rates([mine[n]], measure), rates([other[n]], measure))] for n in names]
        return [p - q for p, q in zip(x, y)] + [sum(s[i] for s in single) / len(names) for i in range(3)]
    if len(repos) < 2:
        return out
    drawn = [both(rng.choices(repos, k=len(repos))) for _ in range(5000)]
    for i, label in enumerate(("micro_precision", "micro_recall", "micro_f1", "macro_precision", "macro_recall", "macro_f1")):
        column = sorted(d[i] for d in drawn)
        out[label] = [round(both(repos)[i], 4), [round(column[125], 4), round(column[4874], 4)]]
    return out


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("run", "score"))
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", choices=("dev", "holdout", "holdout2", "holdout3"), default="dev")
    parser.add_argument("--tool", action="append", required=True, help="NAME=PATH for run, NAME for score; codegraph, repowise, cbm or findex (examples/links), product and before (findex mcp), with any -suffix")
    parser.add_argument("--only", action="append", default=[])
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--misses", action="store_true")
    parser.add_argument("--each", action="store_true")
    parser.add_argument("--against", help="tool the others are compared with")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    picked = [(l, n) for l, n in repositories(args.split) if not args.only or n in args.only]
    home = args.home.resolve()
    if args.command == "run":
        jobs = [(home, n, *((t.split("=", 1)[0], Path(t.split("=", 1)[1]).absolute()))) for t in args.tool for _, n in picked]
        for job in {j[1]: j for j in jobs}.values():
            clean_tree(home, job[1])
        with ProcessPoolExecutor(args.workers) as pool:
            for line in pool.map(build, jobs):
                if line:
                    print(line, flush=True)
        return 0
    with ProcessPoolExecutor(args.workers) as pool:
        rows = list(pool.map(grade, [(home, l, n, t, args.split) for l, n in picked for t in args.tool]))
    summary: dict = {}
    show = lambda r: "  ".join(f"{100 * v:5.1f}" for v in r) if r else "    -      -      -"
    print(f"{'':34}{'call sites P R F1':>22}{'call edges P R F1':>24}{'references P R F1':>24}{'bases':>20}{'imports':>22}")
    for language in ("typescript", "python", "all"):
        for tool in args.tool:
            mine = [r for r in rows if r["tool"] == tool and language in (r["language"], "all")]
            got = {m: rates(mine, m) for m in MEASURES}
            macro = {m: [round(sum(x[i] for x in each) / len(each), 4) for i in range(3)] for m in MEASURES if (each := [r for x in mine if (r := rates([x], m))])}
            totals = Counter()
            for r in mine:
                totals.update(r["counts"])
            summary[f"{language} {tool}"] = {"micro": {m: [round(v, 4) for v in g] if g else None for m, g in got.items()}, "macro": macro, "counts": dict(totals),
                                             "failed": [r["repo"] for r in mine if r.get("missing")]}
            print(f"{language:12}{tool:22}{show(got['site'])}   {show(got['edge'])}   {show(got['ref'])}   {show(got['base'])}   {show(got['import'])}"
                  + (f"  overrides {totals['override_hits'] / totals['overrides']:.3f}" if totals["override_hits"] else "") + ("  FAILED " + ",".join(summary[f"{language} {tool}"]["failed"]) if summary[f"{language} {tool}"]["failed"] else ""))
    if args.each:
        for r in rows:
            print(f"  {r['repo']:30}{r['tool']:16}{show(rates([r], 'site') if r['counts'] else None)}   {show(rates([r], 'edge') if r['counts'] else None)}   {show(rates([r], 'ref') if r['counts'] else None)}", {k: v for k, v in r["counts"].items() if k in ("sites", "site_wrong", "site_dispatch", "site_nosite", "site_unjudged")})
    against = {t: {m: difference(rows, t, args.against, m) for m in ("site", "edge", "ref", "base")} for t in args.tool if t != args.against} if args.against else {}
    if args.misses:
        (home / "misses").mkdir(exist_ok=True)
        for r in rows:
            (home / "misses" / f"{r['tool']}-{key(r['repo'])}.json").write_text(json.dumps({k: v for k, v in r.items() if isinstance(v, list)}, indent=0))
    if args.out:
        args.out.write_text(json.dumps({"split": args.split, "summary": summary, "against": against, "repositories": [{k: v for k, v in r.items() if not isinstance(v, list)} for r in rows]}, indent=1) + "\n", encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
