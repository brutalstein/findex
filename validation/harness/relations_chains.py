"""Grades what is built on single relationships: chains of calls and the files a change can reach.

Each tool's own graph (relations_bench.py run) and the compiler's answers are reduced to the same nodes, then walked by the
same code, so only the relationships differ:

  node       a function or method that stands in no other function; what is written inside belongs to it, and a constructor
             to its class. Code at the top of a file is one node per file.
             The compiler lists enclosing functions for calls only, so any other use inside a function without a single
             call belongs to its file, for the compiler and for every tool.
  not judged a tool's edge whose name the compiler could not bind in that caller either; dropped.
  callers    everything that reaches a definition by at most three calls: precision and recall of that set, pooled.
  path       for definitions two to four calls apart: is there a path in the tool's graph, and does every step of the
             shortest one exist for the compiler?
  unions     a name that may be any of several definitions has to be linked to one of them; a link to any is right.
  impact     files holding something that uses the changed file within two steps, by calls, references, types and bases.

  shipped    with --shipped EXE the tools themselves are asked the same questions, so their own walk is graded too:
             `findex_trace` callers of depth 3 and paths, rows it calls inferred; `findex_impact` two steps deep, which lists
             at most 32 files, so its recall is that of the answers it does not call truncated.

Usage: python relations_chains.py --home DIR --split dev|holdout --tool NAME [...] [--out FILE]
"""
from __future__ import annotations

import argparse
from bisect import bisect_right
from collections import Counter, defaultdict, deque
from concurrent.futures import ProcessPoolExecutor
import json
from pathlib import Path
import random
import re
import shutil
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from relations_bench import CALLS, NAMED, Truth, ask, clean_tree, key, named_targets, repositories  # noqa: E402

FUNCTIONS = {"function", "method", "constructor", "__init__", "__new__"}
SAMPLE = 300
CLASS = re.compile(rb"^\s*(@\S+\s+)*((export|default|abstract|declare)\s+)*class\b|=\s*class\b")
INHERITS = {"base", "impl", "inherit", "extends", "implements", "inherits", "INHERITS", "IMPLEMENTS"}


class Nodes:
    """Names of nodes, shared by the compiler's graph and the tools'."""

    def __init__(self, truth: Truth, texts: dict):
        self.spans: dict = defaultdict(dict)
        self.known: dict = defaultdict(set)
        self.inner: dict = truth.constructors
        for file, answers in truth.files.items():
            for site in answers["sites"]:
                chain = site.get("callers") or []
                # A call in the body of a class belongs to the class, but its methods stay nodes of their own.
                outer = [c for c in chain if not CLASS.search(texts[file][c[0] - 1])]
                if outer:
                    declared, first, last = outer[-1][:3]
                    self.spans[file][(min(declared, first), last)] = declared
                for target in site["targets"]:
                    self.known[target[0]].add((target[1], target[4]))
        self.sorted = {file: sorted((a, b, d) for (a, b), d in spans.items()) for file, spans in self.spans.items()}

    def around(self, file: str, line: int) -> int | None:
        spans = self.sorted.get(file, ())
        for first, last, declared in reversed(spans[:bisect_right(spans, (line, 10**9, 0))]):
            if first <= line <= last:
                return declared
        return None

    def node(self, file: str, line: int) -> tuple:
        if line <= 0:
            return file, 0
        line = self.around(file, line) or line
        return self.inner.get((file, line), (file, line))

    def user(self, file: str, line: int) -> tuple:
        return self.node(file, self.around(file, line) or 0)

    def target(self, link: list) -> tuple:
        """A tool may start a definition at its decorator or comment; the compiler gives the line of the name."""
        path, first, last, name = link[6:10]
        name = name.split(".")[-1].strip("#'\"")
        near = [line for line, known in self.known.get(path, ()) if first <= line <= min(max(first, last), first + 30) and known == name]
        return self.node(path, min(near) if near else first)


def reach(graph: dict, start: set, depth: int) -> dict:
    """Distance of everything that leads to `start`."""
    seen, queue = dict.fromkeys(start, 0), deque(start)
    while queue:
        at = queue.popleft()
        if seen[at] < depth:
            for before in graph.get(at, ()):
                if before not in seen:
                    seen[before] = seen[at] + 1
                    queue.append(before)
    return seen


def shortest(graph: dict, start: tuple, end: tuple, depth: int) -> list | None:
    """Nodes from `start` to `end`, walking callers of `end`."""
    came, queue = {end: None}, deque([(end, 0)])
    while queue:
        at, steps = queue.popleft()
        if at == start:
            path = [at]
            while came[path[-1]] is not None:
                path.append(came[path[-1]])
            return path
        if steps < depth:
            for before in sorted(graph.get(at, ())):
                if before not in came:
                    came[before] = at
                    queue.append((before, steps + 1))
    return None


def grade(job: tuple) -> dict:
    home, language, name, tools, shipped = job
    truth = Truth(home / "truth" / (key(name) + ".json"))
    tree = home / "repos" / key(name)
    texts = {f: (tree / f).read_bytes().split(b"\n") for f in truth.files}
    named_targets(truth, texts)
    nodes = Nodes(truth, texts)
    # What has to be found, and (`all_`) what may be.
    calls, uses, all_calls, all_uses = (defaultdict(set) for _ in range(4))
    unknown, options = set(), defaultdict(set)
    for file, answers in truth.files.items():
        for site in answers["sites"]:
            chain = site.get("callers") or []
            caller = nodes.node(file, chain[0][0] if chain else 0) if site["kind"] != "reference" else nodes.user(file, site["line"])
            if site["status"] == "unknown" or site.get("any"):
                unknown.add((caller, site["name"]))
            called = site["kind"] != "reference"
            needed = [t for t in (site["callable"] if "callable" in site and called else site["targets"]) if t[3] in NAMED]
            for target in site["targets"]:
                there = nodes.node(target[0], target[1])
                options[caller].add(there)
                if there == caller:
                    continue
                all_uses[there].add(caller)
                if called:
                    all_calls[there].add(caller)
                if needed and target == needed[0]:
                    uses[there].add(caller)
                    if called and target[3] in ("function", "method", "class"):
                        calls[there].add(caller)
        for base in answers["bases"]:
            for target in base.get("targets", ()):
                there, owner = nodes.node(target[0], target[1]), nodes.node(file, base["owner"][0])
                uses[there].add(owner)
                all_uses[there].add(owner)
                options[owner].add(there)
    rng = random.Random(20261225)
    ends = sorted(t for t in calls if len(reach(calls, {t}, 2)) > 2)
    ends = rng.sample(ends, min(SAMPLE, len(ends)))
    pairs = []
    for end in ends:
        far = sorted(n for n, d in reach(calls, {end}, 4).items() if d >= 2)
        if far:
            pairs.append((rng.choice(far), end))
    changed = sorted({t[0] for t in uses if t[0] in truth.files})
    changed = rng.sample(changed, min(SAMPLE, len(changed)))
    of_file = defaultdict(set)
    for node in {*uses, *(c for cs in uses.values() for c in cs)}:
        of_file[node[0]].add(node)
    out = {"repo": name, "language": language, "tools": {}}
    for tool in tools:
        path = home / "graphs" / tool / (key(name) + ".json")
        if not path.exists():
            continue
        mine, wide, kinds = defaultdict(set), defaultdict(set), CALLS[tool.split("-")[0]]
        skip = {"import", "imports", "IMPORTS", "override", "OVERRIDE", "method_overrides", "method_implements", "defines", "DEFINES", "DEFINES_METHOD", "has_method", "contains"}
        for link in json.loads(path.read_text())["links"]:
            if link[0] in skip or link[1] not in truth.files:
                continue
            called = link[0] in kinds
            inherits = link[0] in INHERITS
            caller = nodes.node(link[1], link[5]) if called or inherits else nodes.user(link[1], link[2] or link[5])
            there = nodes.target(link)
            word = link[9].split(".")[-1].strip("#'\"")
            if caller == there or there not in options[caller] and ((caller, word) in unknown or (caller, link[4]) in unknown):
                continue
            wide[there].add(caller)
            if called:
                mine[there].add(caller)
        count: Counter = Counter()
        for end in ends:
            want, got = set(reach(calls, {end}, 3)) - {end}, set(reach(mine, {end}, 3)) - {end}
            count["callers_hit"] += len(want & got)
            count["callers_good"] += len(got & set(reach(all_calls, {end}, 3)))
            count["callers_want"] += len(want)
            count["callers_got"] += len(got)
        for start, end in pairs:
            found = shortest(mine, start, end, 4)
            good = found and all(b in options[a] for a, b in zip(found, found[1:]))
            count["paths"] += 1
            count["path_right" if good else "path_wrong" if found else "path_missing"] += 1
        for file in changed:
            want = {n[0] for n in reach(uses, of_file[file], 2)} - {file}
            own = {n for n in (*wide, *of_file[file]) if n[0] == file}
            got = {n[0] for n in reach(wide, own, 2)} - {file}
            count["impact_hit"] += len(want & got)
            count["impact_good"] += len(got & {n[0] for n in reach(all_uses, {n for n in (*all_uses, *of_file[file]) if n[0] == file}, 2)})
            count["impact_want"] += len(want)
            count["impact_got"] += len(got)
        out["tools"][tool] = dict(count)
    if shipped:
        state = home / "state" / "impact" / key(name)
        shutil.rmtree(state, ignore_errors=True)
        state.mkdir(parents=True)
        answers, _ = ask(shipped, clean_tree(home, name), state, lambda _: [("findex_impact", {"path": f, "depth": 2, "limit": 32}) for f in changed])
        ask_trace = lambda one: ("findex_trace", {"limit": 5000, "format": "json", **one})
        named = lambda node: f"{node[0]}:{node[1]}"
        reachable = [(a, b) for a, b in pairs if a[1]]
        shutil.rmtree(state)
        state.mkdir(parents=True)
        traced, _ = ask(shipped, clean_tree(home, name), state, lambda _: [
            *(ask_trace({"symbol": named(end), "relationship": "callers", "depth": 3}) for end in ends),
            *(ask_trace({"symbol": named(end), "relationship": "path", "from": named(start), "depth": 4}) for start, end in reachable)])
        shutil.rmtree(state)
        count = Counter()
        for end, answer in zip(ends, traced):
            # The same rule as for the graphs: a step the compiler could not bind either is not judged, nor what only it leads to.
            steps = defaultdict(set)
            for row in answer.get("rows", ()):
                if row["tier"] not in ("inferred", "compiler"):
                    continue
                caller = nodes.node(row["path"], row["from"]["line"] if row.get("from") else 0)
                for to in row["to"]:
                    parts = to["name"].split(".")
                    there = nodes.node(to["path"], to["line"]) if row["depth"] > 1 else end
                    word = parts[-2] if parts[-1] in ("__init__", "__new__", "constructor") and len(parts) > 1 else parts[-1]
                    if there in options[caller] or (caller, word) not in unknown:
                        steps[there].add(caller)
            got = set(reach(steps, {end}, 3)) - {end}
            want = set(reach(calls, {end}, 3)) - {end}
            count["callers_hit"] += len(want & got)
            count["callers_good"] += len(got & set(reach(all_calls, {end}, 3)))
            count["callers_want"] += len(want)
            count["callers_got"] += len(got)
        for answer in traced[len(ends):]:
            count["paths"] += 1
            count["path_found"] += bool(answer.get("rows"))
        for file, answer in zip(changed, answers):
            start = {n for n in (*all_uses, *of_file[file]) if n[0] == file}
            want, may = ({n[0] for n in reach(graph, of, 2)} - {file} for graph, of in ((uses, of_file[file]), (all_uses, start)))
            got = {hit["path"] for hit in answer.get("hits", ()) if hit["interpretation"] != "possible-run-time-dispatch"
                   and not any(s["status"] == "unknown" or s.get("any") for s in truth.lines[(hit["path"], hit["referenced_at_line"])] if s["name"] == hit["via_symbol"].split(".")[-1])} - {file}
            count["got"] += len(got)
            count["good"] += len(got & may)
            count["asked"] += 1
            if answer and not answer.get("truncated"):
                count["whole"] += 1
                count["want"] += len(want)
                count["hit"] += len(want & got)
        out["shipped_impact"] = dict(count)
    return out


def rates(rows: list[dict]) -> dict:
    total: Counter = Counter()
    for row in rows:
        total.update(row)
    share = lambda a, b: round(total[a] / total[b], 4) if total[b] else None
    return {"callers_precision": share("callers_good", "callers_got"), "callers_recall": share("callers_hit", "callers_want"),
            "path_right": share("path_right", "paths"), "path_wrong": share("path_wrong", "paths"), "path_missing": share("path_missing", "paths"),
            "impact_precision": share("impact_good", "impact_got"), "impact_recall": share("impact_hit", "impact_want"), "paths": total["paths"]}


def f1(p: float | None, r: float | None) -> float:
    return 2 * p * r / (p + r) if p and r else 0.0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", choices=("dev", "holdout", "holdout2"), default="dev")
    parser.add_argument("--tool", action="append", required=True)
    parser.add_argument("--against")
    parser.add_argument("--shipped", type=Path, help="a findex executable to ask `findex_impact`")
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with ProcessPoolExecutor(args.workers) as pool:
        rows = list(pool.map(grade, [(args.home.resolve(), l, n, args.tool, args.shipped and args.shipped.resolve()) for l, n in repositories(args.split)]))
    summary = {}
    print(f"{'':36}callers <=3 P/R/F1     path right/wrong/missing   impact P/R/F1")
    show = lambda *v: " ".join(f"{100 * x:5.1f}" if x is not None else "    -" for x in v)
    for language in ("typescript", "python", "all"):
        for tool in args.tool:
            mine = [r["tools"][tool] for r in rows if tool in r["tools"] and language in (r["language"], "all")]
            got = rates(mine)
            summary[f"{language} {tool}"] = got
            print(f"{language:12}{tool:22}{show(got['callers_precision'], got['callers_recall'], f1(got['callers_precision'], got['callers_recall']))}   {show(got['path_right'], got['path_wrong'], got['path_missing'])}   {show(got['impact_precision'], got['impact_recall'], f1(got['impact_precision'], got['impact_recall']))}")
    if args.shipped:
        for language in ("typescript", "python", "all"):
            total: Counter = Counter()
            for row in rows:
                if language in (row["language"], "all"):
                    total.update(row["shipped_impact"])
            got = {"precision": total["good"] / max(total["got"], 1), "recall_of_whole_answers": total["hit"] / max(total["want"], 1), "whole": total["whole"], "asked": total["asked"]}
            summary[f"{language} shipped findex_impact"] = got
            chained = {"callers_precision": total["callers_good"] / max(total["callers_got"], 1), "callers_recall": total["callers_hit"] / max(total["callers_want"], 1), "path_found": total["path_found"] / max(total["paths"], 1)}
            summary[f"{language} shipped findex_trace"] = chained
            print(f"{language:12}shipped findex_trace  callers <=3 {show(chained['callers_precision'], chained['callers_recall'])}   path found {show(chained['path_found'])}")
            print(f"{language:12}shipped findex_impact {show(got['precision'], got['recall_of_whole_answers'])}   {got['whole']} of {got['asked']} answers whole")
    against = {}
    if args.against:
        rng = random.Random(20261225)
        score = {"callers_f1": lambda g: f1(g["callers_precision"], g["callers_recall"]), "path_right": lambda g: g["path_right"] or 0.0, "impact_f1": lambda g: f1(g["impact_precision"], g["impact_recall"])}
        for tool in args.tool:
            both = [r["tools"] for r in rows if tool in r["tools"] and args.against in r["tools"]]
            if tool == args.against or len(both) < 2:
                continue
            draws = [rng.choices(both, k=len(both)) for _ in range(5000)]
            against[tool] = {}
            sides = lambda some: (rates([r[tool] for r in some]), rates([r[args.against] for r in some]))
            drawn = [sides(d) for d in draws]
            for label, of in score.items():
                a, b = sides(both)
                column = sorted(of(x) - of(y) for x, y in drawn)
                against[tool][label] = [round(of(a) - of(b), 4), [round(column[125], 4), round(column[4874], 4)]]
    if args.out:
        args.out.write_text(json.dumps({"split": args.split, "summary": summary, "against": against, "repositories": rows}, indent=1) + "\n", encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
