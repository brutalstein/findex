"""Multi-hop questions with compiler-made answers: how does one definition reach another, or does it not?

`tasks` draws questions from the compiler's graph (relations_oracle: TypeScript checker, Pyright), never from a tool's:

  call         the shortest chain of calls from A to B has 2 to 5 steps and crosses a file.
  dispatch     B is reached only when a call bound to a method may run one that replaces it. A itself is called as it is.
  pass         B is reached only when a function that is handed over as a value counts as a step.
  inherit      class A gets to class B over 2 to 5 base classes.
  none         A cannot get to B in five steps even if every such relationship, and every name the compiler could not bind,
               is counted. B stands in a file that A does get to, or beside it, and is used by others.
  unresolved   A gets to a call of B's name that the compiler cannot bind, and to B in no other way.

Nodes are those of relations_chains.py: a function or method that stands in no other function, a class with its constructor.
All overloads of a function are one node. A type annotation is no hand-over, and a subclass is no other method of its base's
constructor, so neither makes a `pass` or `dispatch` question; a tool that gives such a step is not marked down for it.

`words` asks questions in plain words (hops_words.py), whose ends the tool has to find, and measures what evidence arrives:
which functions of the chain the answer shows a line of or lists with their place, whether it shows them all, and whether
it shows the lines on which each leads to the next.

`run` asks a tool; `score` grades. An answer is right when it starts at A, ends at B, and the compiler confirms every step in
that order and direction; the right end by a wrong step is wrong. A step whose name the compiler cannot bind there is neither
confirmed nor refuted: the path does not count as right, and is shown apart. For `none` and `unresolved` no path is the right
answer. Every question counts in the totals, also those a tool failed on.

Usage: python hops_bench.py tasks --home DIR --split dev|holdout3 --out FILE
       python hops_bench.py run   --home DIR --tasks FILE --system NAME [--exe FILE]
       python hops_bench.py words --home DIR --tasks FILE --system context|investigate|suspects|... --exe FILE [--budget N ...] --out FILE
       python hops_bench.py score --home DIR --tasks FILE --system NAME [...] [--against NAME] [--out FILE]
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict, deque
from concurrent.futures import ProcessPoolExecutor
import json
import os
from pathlib import Path
import random
import re
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from relations_bench import CALLS, NAMED, Truth, ask, clean_tree, key, named_targets, repositories  # noqa: E402
from relations_chains import INHERITS, Nodes  # noqa: E402

KINDS = ("call", "dispatch", "pass", "inherit", "none", "unresolved")
POSITIVE = KINDS[:4]
FUNCTION = ("function", "method", "class")
CONSTRUCTOR = ("constructor", "__init__", "__new__")
PY_DEF = re.compile(rb"^(?P<indent>\s*)(?:async\s+)?def\s+(?P<name>\w+)")
TS_DEF = re.compile(rb"^(?P<indent>\s*)(?:(?:export|default|declare|public|private|protected|static|abstract|override|async|function)\s*\*?\s+)*(?P<name>[\w$]+)\s*[<(]")
SEED = 20261226


class Facts:
    """What the compiler says of one repository, as steps between nodes."""

    def __init__(self, home: Path, name: str):
        truth = Truth(home / "truth" / (key(name) + ".json"))
        tree = home / "repos" / key(name)
        texts = {f: (tree / f).read_bytes().split(b"\n") for f in truth.files}
        named_targets(truth, texts)
        self.truth, self.nodes = truth, Nodes(truth, texts)
        self.texts, self.first = texts, {}
        node = self.node
        # kind -> A -> {B}: what must be there (one target per written name) and what may be.
        self.must, self.may = defaultdict(lambda: defaultdict(set)), defaultdict(lambda: defaultdict(set))
        self.unknown: dict = defaultdict(set)
        self.names: dict = {}
        self.classes: set = set()
        self.calls: dict = defaultdict(set)
        for file, answers in truth.files.items():
            for site in answers["sites"]:
                called = site["kind"] != "reference"
                chain = site.get("callers") or []
                caller = node(file, chain[0][0] if chain else 0) if called else self.whole(self.nodes.user(file, site["line"]))
                if site["status"] == "unknown" or site.get("any"):
                    if called:
                        self.unknown[caller].add(site["name"])
                    continue
                for target in site["targets"]:
                    there = node(target[0], target[1])
                    self.may["call" if called else "pass"][caller].add(there)
                    self.calls[caller, there].add(site["line"])
                    if target[3] == "class":
                        self.classes.add(there)
                    if target[3] in FUNCTION and target[4] and target[4] not in CONSTRUCTOR and there == self.whole((target[0], target[1])):
                        self.names[there] = target[4]
                needed = [t for t in (site["callable"] if "callable" in site and called else site["targets"]) if t[3] in FUNCTION and (called or t[3] != "class")]
                if needed and node(needed[0][0], needed[0][1]) != caller:
                    self.must["call" if called else "pass"][caller].add(node(needed[0][0], needed[0][1]))
            for base in answers["bases"]:
                for target in base.get("targets", ()):
                    owner, there = (file, base["owner"][0]), (target[0], target[1])
                    self.may["inherit"][owner].add(there)
                    self.names.setdefault(owner, base["owner"][2])
                    self.names.setdefault(there, target[4])
                    if target[3] in NAMED:
                        self.must["inherit"][owner].add(there)
            for one in answers["overrides"]:
                for target in one["targets"]:
                    if target[3] in ("method", "function") and one["name"] not in CONSTRUCTOR:
                        self.may["replaced"][node(target[0], target[1])].add(node(file, one["line"]))
                        self.names.setdefault(node(file, one["line"]), one["name"])

    def node(self, file: str, line: int) -> tuple:
        return self.whole(self.nodes.node(file, line))

    def whole(self, at: tuple) -> tuple:
        """The first of the overloads a declaration belongs to: signatures of that name right above it."""
        if at in self.first or at[1] <= 0 or at[0] not in self.texts:
            return self.first.get(at, at)
        lines, python = self.texts[at[0]], at[0].endswith((".py", ".pyi"))
        shape = (PY_DEF if python else TS_DEF).match(lines[at[1] - 1]) if at[1] <= len(lines) else None
        top = at[1]
        for up in range(at[1] - 1, max(0, at[1] - 60), -1) if shape else ():
            line = lines[up - 1]
            other = (PY_DEF if python else TS_DEF).match(line)
            if other and other["indent"] == shape["indent"]:
                over = not python or any(b"overload" in x for x in lines[max(0, up - 4):up - 1])
                if other["name"] != shape["name"] or not over:
                    break
                top = up
            elif not python and line.strip().startswith(b"}") and len(line) - len(line.lstrip()) <= len(shape["indent"]) and not line.rstrip().endswith((b";", b",")) and b")" not in line:
                break
        self.first[at] = (at[0], top)
        return self.first[at]

    def step(self, a: tuple, b: tuple) -> str | None:
        """How the compiler gets from A to B in one step, surest first."""
        for kind in ("call", "inherit", "pass"):
            if b in self.may[kind].get(a, ()):
                return kind
        if b in self.may["replaced"].get(a, ()):
            return "dispatch"
        for middle in self.may["call"].get(a, ()):
            if b in self.overrides(middle):
                return "dispatch"
        return None

    def overrides(self, method: tuple) -> set:
        seen, queue = set(), [method]
        while queue:
            for sub in self.may["replaced"].get(queue.pop(), ()):
                if sub not in seen:
                    seen.add(sub)
                    queue.append(sub)
        return seen


def walk(graphs: list, start: tuple, depth: int) -> dict:
    """Node -> (distance, node before) for everything `start` gets to."""
    seen, queue = {start: (0, None)}, deque([start])
    while queue:
        at = queue.popleft()
        if seen[at][0] >= depth:
            continue
        for graph in graphs:
            for there in sorted(graph.get(at, ())):
                if there not in seen:
                    seen[there] = (seen[at][0] + 1, at)
                    queue.append(there)
    return seen


def trail(seen: dict, end: tuple) -> list:
    out = [end]
    while seen[out[-1]][1] is not None:
        out.append(seen[out[-1]][1])
    return out[::-1]


def draw(job: tuple) -> list[dict]:
    home, language, name = job
    if not (home / "truth" / (key(name) + ".json")).exists():
        return []
    facts = Facts(home, name)
    rng = random.Random(f"{SEED}:{name}")
    may, must = facts.may, facts.must
    real = lambda n: n[1] > 0 and n in facts.names and "/node_modules/" not in "/" + n[0]
    out: list[dict] = []
    used: Counter = Counter()

    def add(kind: str, start: tuple, end: tuple, hops: int, route: list) -> bool:
        if not (real(start) and real(end)) or used[end] or used[start] > 1 or facts.names[start] == facts.names[end]:
            return False
        used[end] += 1
        used[start] += 1
        out.append({"id": f"{key(name)}:{kind}:{hops}:{len(out)}", "repo": name, "language": language, "kind": kind, "hops": hops,
                    "from": [*start, facts.names[start]], "to": [*end, facts.names[end]], "route": [list(n) for n in route]})
        return True

    starts = sorted(n for n in must["call"] if real(n))
    rng.shuffle(starts)
    want = {(kind, hops): 3 if kind == "call" else 1 for kind in ("call", "dispatch", "pass") for hops in (2, 3, 4, 5)}
    want |= {("none", 0): 4, ("unresolved", 0): 3}
    calls, everything = [must["call"]], [may["call"], may["pass"], may["inherit"], may["replaced"]]
    for start in starts[:600]:
        if not any(want.values()):
            break
        seen = walk(calls, start, 5)
        far = [n for n, (d, _) in seen.items() if d >= 2 and want.get(("call", d)) and len({x[0] for x in trail(seen, n)}) > 1]
        # The longest chains are the rarest.
        far.sort(key=lambda n: (-seen[n][0], n))
        if far:
            top = [n for n in far if seen[n][0] == seen[far[0]][0]]
            end = rng.choice(top)
            if add("call", start, end, seen[end][0], trail(seen, end)):
                want["call", seen[end][0]] -= 1
                continue
        # Reached by calls alone, whichever target of a union is taken.
        sure = walk([may["call"]], start, 5)
        for kind, extra in (("dispatch", may["replaced"]), ("pass", must["pass"])):
            if not any(want[kind, d] for d in (2, 3, 4, 5)):
                continue
            wide = walk([must["call"], extra], start, 5)
            fits = []
            for n, (d, _) in wide.items():
                if d < 2 or n in sure or not want[kind, d] or n in facts.classes and kind == "pass":
                    continue
                way = trail(wide, n)
                steps = [facts.step(a, b) for a, b in zip(way, way[1:])]
                if steps.count(kind) == 1 and steps.count("call") == d - 1 and (kind == "pass" or steps[0] == "call") and len({x[0] for x in way}) > 1:
                    fits.append(n)
            if fits:
                end = rng.choice(sorted(fits))
                if add(kind, start, end, wide[end][0], trail(wide, end)):
                    want[kind, wide[end][0]] -= 1
                    break
        else:
            if not (want["none", 0] or want["unresolved", 0]):
                continue
            wide = walk(everything, start, 5)
            open_names = set().union(*(facts.unknown.get(n, set()) for n in wide))
            files = {n[0] for n in wide}
            asked = [n for n in facts.names if real(n) and n not in wide and n in callable_ends(facts)]
            maybe = sorted(n for n in asked if facts.names[n] in set().union(*(facts.unknown.get(n, set()) for n, (d, _) in wide.items() if d < 3)))
            never = sorted(n for n in asked if facts.names[n] not in open_names and n[0] in files)
            if maybe and want["unresolved", 0] and add("unresolved", start, rng.choice(maybe), 0, []):
                want["unresolved", 0] -= 1
            elif never and want["none", 0] and len(wide) > 3 and add("none", start, rng.choice(never), 0, []):
                want["none", 0] -= 1
    owners = sorted(n for n in must["inherit"] if real(n))
    rng.shuffle(owners)
    left = {2: 2, 3: 1, 4: 1, 5: 1}
    for start in owners:
        seen = walk([must["inherit"]], start, 5)
        far = sorted((n for n, (d, _) in seen.items() if left.get(d)), key=lambda n: (-seen[n][0], n))
        if far and add("inherit", start, far[0], seen[far[0]][0], trail(seen, far[0])):
            left[seen[far[0]][0]] -= 1
    return out


def callable_ends(facts: Facts) -> set:
    if not hasattr(facts, "ends"):
        facts.ends = set().union(*facts.must["call"].values()) if facts.must["call"] else set()
    return facts.ends


# ---------------------------------------------------------------- systems

def place(node: list) -> str:
    return f"{node[0]}:{node[1]}"


def trace_questions(tasks: list) -> list:
    """The Findex of Phase 3.1: `findex_trace path`, which follows calls."""
    return [("findex_trace", {"symbol": place(t["to"]), "from": place(t["from"]), "relationship": "path", "depth": 5, "format": "json"}) for t in tasks]


def trace_answer(answer: dict) -> dict:
    hops = []
    for row in answer.get("rows", ()):
        if row.get("from") and row.get("to"):
            hops.append([[row["from"]["path"], row["from"]["line"]], [row["to"][0]["path"], row["to"][0]["line"]], row["kind"], row["tier"]])
    return {"paths": [hops] if hops else [], "open": bool(answer.get("truncated")) or answer.get("unresolved", 0) > 0}


def investigate_questions(tasks: list) -> list:
    return [("findex_investigate", {"from": place(t["from"]), "to": place(t["to"]), "depth": 5, "format": "json"}) for t in tasks]


def investigate_answer(answer: dict) -> dict:
    paths = [[[[h["from"]["path"], h["from"]["line"]], [h["to"]["path"], h["to"]["line"]], h["kind"], h["tier"]] for h in p["hops"]] for p in answer.get("paths", ())]
    return {"paths": paths, "open": not answer.get("searched_every_known_step", answer.get("complete", False))}


SHIPPED = {"trace": (trace_questions, trace_answer), "investigate": (investigate_questions, investigate_answer)}


def graph_paths(home: Path, name: str, tool: str, tasks: list) -> list[dict]:
    """A rival's own graph, walked breadth first: the shortest chain of what it calls a call, a base class or an override."""
    path = home / "graphs" / tool / (key(name) + ".json")
    if not path.exists():
        return [{"failed": True, "paths": []} for _ in tasks]
    facts, kinds = Facts(home, name), CALLS.get(tool.split("-")[0], {"invokes"})
    nodes, graph, how = facts.nodes, defaultdict(set), {}
    for link in json.loads(path.read_text())["links"]:
        inherits = link[0] in INHERITS
        if link[0] not in kinds and not inherits or link[1] not in facts.truth.files:
            continue
        a, b = facts.node(link[1], link[5]), facts.whole(nodes.target(link))
        if inherits:
            a, b = (link[1], link[5]), tuple(link[6:8])
        if a != b:
            graph[a].add(b)
            how.setdefault((a, b), "base" if inherits else "call")
    out = []
    for task in tasks:
        seen = walk([graph], tuple(task["from"][:2]), 5)
        end = tuple(task["to"][:2])
        way = trail(seen, end) if end in seen else []
        out.append({"paths": [[[list(a), list(b), how[a, b], "inferred"] for a, b in zip(way, way[1:])]] if way else [], "open": False})
    return out


def answer(job: tuple) -> dict:
    home, name, tasks, system, exe = job
    kind = system.split("-")[0]
    if kind == "engine":
        # engine[-nodes[-work]]: examples/ways.rs, the search without the product around it.
        folder = home / "state" / f"hops-{system}" / key(name)
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir(parents=True)
        (folder / "in.jsonl").write_text("".join(json.dumps(t) + "\n" for t in tasks))
        subprocess.run([str(exe), str(clean_tree(home, name)), str(folder / "in.jsonl"), str(folder / "out.json"), *system.split("-")[1:]], check=True)
        return json.loads((folder / "out.json").read_text())
    if kind not in SHIPPED:
        return dict(zip((t["id"] for t in tasks), graph_paths(home, name, system, tasks)))
    ask_with, read = SHIPPED[kind]
    state = home / "state" / f"hops-{system}" / key(name)
    shutil.rmtree(state, ignore_errors=True)
    state.mkdir(parents=True)
    answers, times = ask(exe, clean_tree(home, name), state, lambda _: ask_with(tasks))
    shutil.rmtree(state, ignore_errors=True)
    return {t["id"]: {**(read(a) if a else {"failed": True, "paths": []}), "ms": round(1000 * s, 2)} for t, a, s in zip(tasks, answers, times)}


# ---------------------------------------------------------------- grading

def judge(facts: Facts, task: dict, got: dict) -> dict:
    node = facts.node
    start, end = tuple(task["from"][:2]), tuple(task["to"][:2])
    out = {"id": task["id"], "kind": task["kind"], "hops": task["hops"], "language": task["language"], "repo": task["repo"], "ms": got.get("ms"),
           "failed": bool(got.get("failed")), "found": False, "right": False, "unjudged": False, "steps": 0, "steps_right": 0, "steps_open": 0, "false_sure": 0, "open": bool(got.get("open"))}
    out["script"] = "javascript" if task["to"][0].endswith((".js", ".jsx", ".mjs", ".cjs")) else task["language"]
    ways = []
    for path in got["paths"][:5]:
        steps, marks = [], []
        for a, b, _, tier in path:
            # A class inside a function is itself when it is extended, and part of the function when it runs.
            pairs = [(x, y) for x in (tuple(a), node(*a)) for y in (tuple(b), node(*b)) if x != y]
            if not pairs:
                continue
            kind, (one, two) = next(((k, w) for w in pairs if (k := facts.step(*w))), (None, pairs[-1]))
            unbound = kind is None and facts.names.get(two) in facts.unknown.get(one, ())
            marks.append("right" if kind else "open" if unbound else "wrong")
            # Said to be certain, and either refuted or only possible.
            out["false_sure"] += tier in ("inferred", "compiler") and (marks[-1] == "wrong" or kind == "dispatch")
            steps.append((tuple(a), tuple(b), tier))
        same = lambda x, y: x == y or node(*x) == node(*y)
        joined = bool(steps) and same(steps[0][0], start) and same(steps[-1][1], end) and all(same(x[1], y[0]) for x, y in zip(steps, steps[1:]))
        out["steps"] += len(marks)
        out["steps_right"] += marks.count("right")
        out["steps_open"] += marks.count("open")
        ways.append((joined, marks, steps))
    if ways:
        # The first path is the answer; the others are alternatives and count for the steps only.
        joined, marks, steps = ways[0]
        out["found"] = joined
        out["right"] = joined and all(m == "right" for m in marks)
        out["unjudged"] = joined and "wrong" not in marks and "open" in marks
        out["sure"] = all(s[2] in ("inferred", "compiler") for s in steps)
        out["length"] = len(steps)
        want, have = {tuple(n) for n in task["route"][1:-1]}, {node(*s[1]) for s in steps[:-1]}
        out["middle"] = [len(want & have), len(want), len(have)]
    if task["kind"] not in POSITIVE:
        out["right"] = not ways and not out["failed"]
    return out


def grade(job: tuple) -> list[dict]:
    home, name, tasks, answers = job
    facts = Facts(home, name)
    return [{**judge(facts, t, a.get(t["id"], {"failed": True, "paths": []})), "system": s} for s, a in answers.items() for t in tasks]


# ---------------------------------------------------------------- questions in plain words

def shown_by_text(text: str) -> tuple[dict, set]:
    """Lines an answer of Findex shows as `  12: source` or below `match path:12-40`, and places it lists as `path:12-40`, by file."""
    lines, places, file = defaultdict(set), set(), None
    for row in text.split("\n"):
        if m := re.match(r"\s*(\d+)[:|]\s?", row):
            if file:
                lines[file].add(int(m[1]))
            continue
        if re.fullmatch(r"\S.*\.(?:pyi?|[mc]?[jt]sx?)", row) and not row.startswith("path "):
            file = row
            continue
        if file and (m := re.match(r" (\d+)-(\d+) \S", row)):
            places.add((file, int(m[1]), int(m[2])))
            continue
        for path, first, last in re.findall(r"([\w@./$+\[\]()-]+\.(?:pyi?|[mc]?[jt]sx?)):(\d+)(?:-(\d+))?", row):
            if row.startswith("match "):  # findex_context: the whole range follows
                lines[path].update(range(int(first), int(last or first) + 1))
                continue
            places.add((path, int(first), int(last or first)))
            file = path
    return lines, places


def words_questions(system: str, task: dict, budget: int) -> tuple:
    if system.startswith("context"):
        return "findex_context", {"task": task["question"], "budget_tokens": budget}
    return "findex_investigate", {"question": task["question"], "budget_tokens": budget}


def words_answer(job: tuple) -> list[dict]:
    home, name, tasks, system, exe, budgets = job
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from mcp_client import McpProcess
    import time
    facts, tree = Facts(home, name), clean_tree(home, name)
    if system.startswith("locagent"):
        return locagent_answer(home, name, tasks, system, exe, budgets) if tasks[0]["language"] == "python" else []
    state = home / "state" / f"words-{system}" / key(name)
    shutil.rmtree(state, ignore_errors=True)
    state.mkdir(parents=True)
    env = {**os.environ, "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state)}
    subprocess.run([str(exe), "index"], cwd=tree, env=env, check=True, capture_output=True)
    server, out = McpProcess(exe, tree, env), []
    try:
        for task in tasks:
            for budget in budgets:
                tool, arguments = words_questions(system, task, budget)
                began = time.perf_counter()
                reply = server.request("tools/call", {"name": tool, "arguments": arguments})[0]["result"]
                ms = 1000 * (time.perf_counter() - began)
                text = reply["content"][0]["text"]
                lines, places = shown_by_text(text)
                out.append({**covered(facts, task, lines, places), "system": system, "budget": budget, "ms": round(ms, 1), "tokens": len(text) // 4, "failed": bool(reply.get("isError"))})
    finally:
        server.proc.stdin.close()
        server.proc.wait(20)
        shutil.rmtree(state, ignore_errors=True)
    return out


def locagent_answer(home: Path, name: str, tasks: list, system: str, exe: Path, budgets: list) -> list[dict]:
    """locagent_tools.py; `exe` is a Python with its packages, LOCAGENT its checkout."""
    import time
    facts, out = Facts(home, name), []
    command = [str(exe), str(Path(__file__).with_name("locagent_tools.py")), "serve", "--locagent", os.environ["LOCAGENT"], "--tree", str(clean_tree(home, name))]
    server = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, encoding="utf-8")
    ready = server.stdout.readline()
    for task in tasks:
        for budget in budgets:
            began, reply = time.perf_counter(), None
            if ready:
                server.stdin.write(json.dumps({"question": task["question"], "budget": budget}) + "\n")
                server.stdin.flush()
                reply = json.loads(server.stdout.readline() or "null")
            ms = 1000 * (time.perf_counter() - began)
            reply = reply or {"text": "", "lines": {}, "places": [], "failed": True}
            lines = defaultdict(set, {path: set(some) for path, some in reply["lines"].items()})
            out.append({**covered(facts, task, lines, {tuple(p) for p in reply["places"]}), "system": system, "budget": budget, "ms": round(ms, 1), "tokens": len(reply["text"]) // 4, "failed": bool(reply.get("failed"))})
    server.stdin.close()
    server.wait(20)
    return out


def covered(facts: Facts, task: dict, lines: dict, places: set) -> dict:
    """A function is there when a line inside it is shown, or when it is listed by the place it starts at."""
    route, there, steps = [tuple(n) for n in task["route"]], [], 0
    for node in route:
        around = [(a, b) for a, b, declared in facts.nodes.sorted.get(node[0], ()) if facts.whole((node[0], declared)) == node]
        first, last = (min(a for a, _ in around), max(b for _, b in around)) if around else (node[1], node[1])
        inside = any(first <= line <= last for line in lines.get(node[0], ()))
        listed = any(path == node[0] and (facts.node(path, a) == node or abs(a - node[1]) <= 3) for path, a, _ in places)
        there.append(inside or listed)
    for a, b in zip(route, route[1:]):
        at = facts.calls.get((a, b), set())
        steps += any(line in lines.get(a[0], ()) for line in at)
    return {"id": task["id"], "repo": task["repo"], "language": task["language"], "hops": task["hops"], "kind": task["kind"], "there": there,
            "nodes": mean(there), "chain": all(there), "ends": there[0] and there[-1], "middle": mean(there[1:-1]), "steps": steps / (len(route) - 1)}


def mean(values) -> float | None:
    values = list(values)
    return sum(values) / len(values) if values else None


def interval(rows_a: list, rows_b: list, of, draws: int = 5000) -> list:
    """Difference of means with a 95% interval from resampling repositories."""
    a, b = defaultdict(list), defaultdict(list)
    for x, y in zip(rows_a, rows_b):
        a[x["repo"]].append(of(x))
        b[y["repo"]].append(of(y))
    repos, rng = sorted(a), random.Random(SEED)
    sums = [(sum(a[r]) - sum(b[r]), len(a[r])) for r in repos]
    drawn = []
    for _ in range(draws):
        some = rng.choices(sums, k=len(sums))
        drawn.append(sum(s for s, _ in some) / sum(n for _, n in some))
    drawn.sort()
    return [round(100 * v, 1) for v in (sum(s for s, _ in sums) / sum(n for _, n in sums), drawn[draws // 40], drawn[-draws // 40])]


MEASURES = ("nodes", "chain", "ends", "middle", "steps")


def words(args, home: Path, by_repo: dict) -> int:
    """One executable for every system, or one each in the same order. Rows that are already in --out are kept."""
    rows = json.loads(args.out.read_text()) if args.out and args.out.exists() else []
    exes = args.exe * len(args.system) if args.exe and len(args.exe) == 1 else args.exe or []
    budgets = args.budget or [500, 1000, 2000, 4000]
    for system, exe in zip(args.system, exes):
        with ProcessPoolExecutor(args.workers) as pool:
            got = [r for some in pool.map(words_answer, [(home, n, ts, system, exe.absolute(), budgets) for n, ts in by_repo.items()]) for r in some]
        rows = [r for r in rows if (r["system"], r["budget"]) not in {(system, b) for b in budgets}] + got
    if args.out:
        args.out.write_text(json.dumps(rows))
    show_words(rows, args.against)
    return 0


def show_words(rows: list, against: str | None) -> None:
    systems = list(dict.fromkeys(r["system"] for r in rows))
    print(f"{'':26}" + " ".join(f"{m:>6}" for m in MEASURES) + "  tokens    ms   n")
    for budget in sorted({r["budget"] for r in rows}):
        of = {s: sorted((r for r in rows if r["system"] == s and r["budget"] == budget), key=lambda r: r["id"]) for s in systems}
        for s in systems:
            if of[s]:
                ms = sorted(r["ms"] for r in of[s])
                print(f"{budget:5} {s:20}" + " ".join(f"{100 * mean(r[m] for r in of[s]):6.1f}" for m in MEASURES) + f"  {mean(r['tokens'] for r in of[s]):6.0f} {ms[len(ms) // 2]:5.0f} {len(ms):3}")
        for s in systems:
            if against and s != against and of[s] and of.get(against):
                shared = {r["id"] for r in of[s]} & {r["id"] for r in of[against]}
                a, b = ([r for r in of[x] if r["id"] in shared] for x in (against, s))
                print(f"      {against} - {s}: " + "; ".join("{} {:+} [{:+}, {:+}]".format(m, *interval(a, b, lambda r, m=m: r[m])) for m in MEASURES))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("tasks", "run", "score", "words"))
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", choices=("dev", "holdout3"), default="dev")
    parser.add_argument("--tasks", type=Path)
    parser.add_argument("--system", action="append", default=[])
    parser.add_argument("--exe", type=Path, action="append")
    parser.add_argument("--budget", type=int, action="append")
    parser.add_argument("--against")
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    home = args.home.resolve()
    if args.command == "tasks":
        with ProcessPoolExecutor(args.workers) as pool:
            tasks = [t for some in pool.map(draw, [(home, l, n) for l, n in repositories(args.split)]) for t in some]
        args.out.write_text("".join(json.dumps(t, separators=(",", ":")) + "\n" for t in tasks), encoding="utf-8", newline="\n")
        print(len(tasks), "questions of", len({t["repo"] for t in tasks}), "repositories")
        for (language, kind, hops), n in sorted(Counter((t["language"], t["kind"], t["hops"]) for t in tasks).items()):
            print(f"  {language:11}{kind:11}{hops or '-'} {n}")
        return 0
    tasks = [json.loads(line) for line in args.tasks.read_text(encoding="utf-8").splitlines()]
    by_repo = defaultdict(list)
    for task in tasks:
        by_repo[task["repo"]].append(task)
    split = args.tasks.stem
    if args.command == "run":
        for system in args.system:
            with ProcessPoolExecutor(args.workers) as pool:
                got = {k: v for some in pool.map(answer, [(home, n, ts, system, args.exe and args.exe[0].resolve()) for n, ts in by_repo.items()]) for k, v in some.items()}
            out = home / "hops" / split / f"{system}.json"
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_text(json.dumps(got))
        return 0
    if args.command == "words":
        return words(args, home, by_repo)
    answers = {s: json.loads((home / "hops" / split / f"{s}.json").read_text()) for s in args.system}
    with ProcessPoolExecutor(args.workers) as pool:
        rows = [r for some in pool.map(grade, [(home, n, ts, {s: {t["id"]: a.get(t["id"], {"failed": True, "paths": []}) for t in ts} for s, a in answers.items()}) for n, ts in by_repo.items()]) for r in some]
    of = {s: sorted((r for r in rows if r["system"] == s), key=lambda r: r["id"]) for s in args.system}
    show = lambda v: "    -" if v is None else f"{100 * v:5.1f}"
    groups = [("all", lambda r: True), ("  positive", lambda r: r["kind"] in POSITIVE)]
    groups += [(f"  call {h}", lambda r, h=h: r["kind"] == "call" and r["hops"] == h) for h in (2, 3, 4, 5)]
    groups += [(f"  {k}", lambda r, k=k: r["kind"] == k) for k in KINDS[1:]]
    groups += [(f"  {l}", lambda r, l=l: r["script"] == l) for l in ("python", "typescript", "javascript")]
    print(f"{'':26}right found unjudged n")
    for label, fits in groups:
        for s in args.system:
            some = [r for r in of[s] if fits(r)]
            print(f"{label:14}{s:14}{show(mean(r['right'] for r in some))} {show(mean(r['found'] for r in some))} {show(mean(r['unjudged'] for r in some))} {len(some):4}")
    summary = {}
    for s in args.system:
        total = Counter()
        for r in of[s]:
            for k in ("steps", "steps_right", "steps_open", "false_sure", "failed"):
                total[k] += r[k]
            for k, v in zip(("mid_hit", "mid_want", "mid_have"), r.get("middle", ())):
                total[k] += v
        judged = total["steps"] - total["steps_open"]
        ms = sorted(r["ms"] for r in of[s] if r["ms"] is not None)
        at = lambda q: ms[min(len(ms) - 1, int(q * len(ms)))] if ms else None
        abstain = [r["open"] for r in of[s] if r["kind"] == "unresolved" and r["right"]]
        summary[s] = {"steps_precision": round(total["steps_right"] / max(judged, 1), 4), "judged": judged, **total, "said_open_when_unresolved": mean(abstain), "ms": [at(.5), at(.95), at(.99)]}
        print(s, summary[s])
    pairs = {}
    for s in args.system:
        if args.against and s != args.against:
            pairs[s] = {label.strip(): interval([r for r in of[args.against] if fits(r)], [r for r in of[s] if fits(r)], lambda r: r["right"]) for label, fits in groups if any(fits(r) for r in of[s])}
            print(f"{args.against} - {s}: " + "; ".join(f"{k} {v[0]:+} [{v[1]:+}, {v[2]:+}]" for k, v in pairs[s].items()))
    if args.out:
        args.out.write_text(json.dumps({"summary": summary, "against": pairs, "rows": rows}) + "\n", encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
