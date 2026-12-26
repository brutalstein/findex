"""Questions in plain words about chains the compiler found, for hops_bench.py.

`sheet` picks chains and prints each with the source of its functions, for an author who has never seen the tool under test;
the author writes one question per chain that names nothing on it. `check` refuses questions that give a name away and joins
the rest with their chains.
Usage: python hops_words.py sheet --home DIR --tasks FILE --count N --out FOLDER [--parts N]
       python hops_words.py check --tasks FILE --written FILE [...] --out FILE
"""
from __future__ import annotations

import argparse
from collections import defaultdict
import json
from pathlib import Path
import random
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from relations_bench import key  # noqa: E402

KINDS = ("call", "dispatch", "pass")
LINES = 15
# Written like a name, but nobody's in particular.
COMMON = {"TypeScript", "JavaScript", "NaN", "GitHub", "WebSocket", "WebSockets", "HTTPie"}


def plain(name: str) -> str:
    return re.sub(r"[^a-z0-9]", "", name.lower())


def named(tree: Path, node: list) -> str:
    """The name a node is declared under, read from its line."""
    line = (tree / node[0]).read_text(encoding="utf-8", errors="replace").split("\n")[node[1] - 1]
    found = re.search(r"(?:def|class|function\*?|const|let|var)\s+([\w$]+)", line) or re.search(r"([\w$]+)\s*[(=:<]", line)
    return found[1] if found else ""


def sheet(args) -> None:
    rng = random.Random(20261226)
    tasks = [json.loads(l) for l in args.tasks.read_text(encoding="utf-8").splitlines()]
    by_repo = defaultdict(list)
    for task in tasks:
        # Code of tests is asked about by nobody.
        if task["kind"] in KINDS and not re.search(r"(^|/|_|\.)(tests?|specs?|testing|examples?|bench\w*|__tests__)(/|_|\.|$)", task["from"][0] + " " + task["to"][0]):
            by_repo[task["repo"]].append(task)
    for some in by_repo.values():
        rng.shuffle(some)
    picked = []
    while len(picked) < args.count and any(by_repo.values()):
        for repo in sorted(by_repo):
            if by_repo[repo] and len(picked) < args.count:
                picked.append(by_repo[repo].pop())
    args.out.mkdir(parents=True, exist_ok=True)
    for part in range(args.parts):
        text = []
        for task in picked[part::args.parts]:
            tree = args.home / "repos" / key(task["repo"])
            names = [named(tree, n) for n in task["route"]]
            text.append(f"### {task['id']}\nproject: {task['repo']}\nnames you must not write: {', '.join(dict.fromkeys(n for n in names if n))}\n")
            for step, node in enumerate(task["route"], 1):
                lines = (tree / node[0]).read_text(encoding="utf-8", errors="replace").split("\n")
                text.append(f"[{step}] {node[0]}:{node[1]}\n" + "\n".join(l[:150] for l in lines[max(0, node[1] - 4):node[1] + LINES]) + "\n")
        (args.out / f"sheet-{part + 1}.md").write_text("\n".join(text), encoding="utf-8")
    print(len(picked), "chains of", len({t["repo"] for t in picked}), "repositories")


def check(args) -> None:
    tasks = {t["id"]: t for t in map(json.loads, args.tasks.read_text(encoding="utf-8").splitlines())}
    out, refused = [], []
    for file in args.written:
        for line in file.read_text(encoding="utf-8").splitlines():
            if not line.strip():
                continue
            one = json.loads(line)
            task, question = tasks[one["id"]], one["question"].strip()
            words = re.findall(r"[A-Za-z_$][\w$]*", question)
            glued = {plain(w) for w in words} | {plain(a + b) for a, b in zip(words, words[1:])} | {plain(a + b + c) for a, b, c in zip(words, words[1:], words[2:])}
            tree = args.home / "repos" / key(task["repo"])
            names = {named(tree, n) for n in task["route"]} | {task["from"][2], task["to"][2]}
            # One plain word such as `parse` may be needed to say anything; a compound name may not appear, however it is split.
            compound = {plain(n) for n in names if re.search(r"[a-z\d][A-Z]|[A-Za-z]_[A-Za-z]", n)}
            coded = [w for w in words if re.search(r"[a-z][A-Z]|\w_\w", w) and w not in COMMON]
            if compound & glued or coded or "`" in question:
                refused.append((one["id"], sorted(compound & glued) + coded))
            else:
                out.append({**task, "question": question})
    args.out.write_text("".join(json.dumps(t, separators=(",", ":")) + "\n" for t in out), encoding="utf-8", newline="\n")
    print(len(out), "kept;", len(refused), "refused:")
    for one in refused:
        print(" ", *one)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("sheet", "check"))
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--tasks", type=Path, required=True)
    parser.add_argument("--written", type=Path, nargs="*", default=[])
    parser.add_argument("--count", type=int, default=72)
    parser.add_argument("--parts", type=int, default=1)
    parser.add_argument("--out", type=Path, required=True)
    options = parser.parse_args()
    sheet(options) if options.command == "sheet" else check(options)
