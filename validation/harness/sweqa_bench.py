"""Evidence for questions of SWE-QA (LREC-COLING 2026, github.com/lailanelkoussy/swe-qa): are the chunks its authors call the oracle shown?

Not the published task: there a language model picks one of four answers from chunks it is given. Here nobody answers; a tool
gets the question alone, without the options, and the project, and it is measured which of the two or three oracle chunks its
answer shows a line of. The projects are rebuilt from the chunks the data set ships,
which lost the indentation of their first lines; `mended` gives it back where Python's parser can tell. It has no licence file, so no text of it
is stored: results hold numbers of questions and scores.
Usage: python sweqa_bench.py --data CHECKOUT --questions mcq_dataset.json --home DIR --system NAME=EXE ... --out FILE [--each 30]
"""
from __future__ import annotations

import argparse
import ast
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import json
import os
from pathlib import Path
import random
import subprocess
import sys
import time
import warnings
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from hops_bench import interval, mean, shown_by_text  # noqa: E402
from mcp_client import McpProcess  # noqa: E402

BUDGETS = (1000, 2000, 4000)


def mended(text: list, body: list) -> list:
    """The chunks were stripped, which took the indentation of their first line: give back the one with which Python reads furthest."""
    def reads(indent: int) -> int:
        try:
            with warnings.catch_warnings():
                warnings.simplefilter("ignore")
                ast.parse("\n".join([*text, " " * indent + body[0], *body[1:], ""]))
            return 1 << 30
        except SyntaxError as error:
            return error.lineno or 0
        except ValueError:
            return 0
    if not text or body[0][:1].isspace():
        return body
    after = next((len(l) - len(l.lstrip()) for l in body[1:] if l.strip()), 0)
    best = max(dict.fromkeys((after, max(0, after - 4), 0, 4, 8, 12, 16)), key=reads)
    return [" " * best + body[0], *body[1:]]


def rebuild(data: Path, name: str, tree: Path) -> dict:
    """Writes the files of a project and returns the lines of each chunk."""
    if (tree.parent / f"{name}.json").exists():
        return json.loads((tree.parent / f"{name}.json").read_text())
    chunks = json.loads(zipfile.ZipFile(data / "datasets" / "repos" / f"{name}.zip").read(f"{name}.json"))
    files, spans = defaultdict(list), {}
    for chunk in chunks:
        files[chunk["path"]].append(chunk)
    for path, some in files.items():
        parts = Path(path).parts
        if Path(path).is_absolute() or ".." in parts or any(p.lower() == ".git" for p in parts):
            continue
        line, text = 1, []
        for chunk in sorted(some, key=lambda c: int(c["order_in_file"])):
            body = chunk["content"].rstrip("\n").split("\n")
            spans[chunk["id"]] = (path, line, line + len(body) - 1)
            if path.endswith(".py"):
                body = mended(text, body)
            line += len(body)
            text += body
        target = tree / path
        target.parent.mkdir(parents=True, exist_ok=True)
        if not target.exists():
            target.write_text("\n".join(text) + "\n", encoding="utf-8")
    (tree.parent / f"{name}.json").write_text(json.dumps(spans))
    return spans


def shown(spans: list, lines: dict, places: set) -> list[bool]:
    def hit(path, first, last):
        return any(first <= l <= last for l in lines.get(path, ())) or any(p == path and first <= a <= last for p, a, _ in places)
    return [hit(*s) for s in spans]


def one(job: tuple) -> list[dict]:
    data, home, name, asked, systems = job
    tree = home / "tree" / name
    spans, out = rebuild(data, name, tree), []
    asked = [(i, q, [spans[c] for c in ids if c in spans]) for i, q, ids in asked]
    for system, exe in systems:
        def add(i, wanted, budget, text, lines, places, ms, failed=False):
            there = shown(wanted, lines, places)
            out.append({"id": i, "repo": name, "system": system, "budget": budget, "chunks": mean(there), "all": bool(there) and all(there), "tokens": len(text) // 4, "ms": round(ms, 1), "failed": failed})
        if system.startswith("locagent"):
            command = [exe, str(Path(__file__).with_name("locagent_tools.py")), "serve", "--locagent", os.environ["LOCAGENT"], "--tree", str(tree)]
            server = subprocess.Popen(["timeout", "900", *command], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, encoding="utf-8")
            ready = server.stdout.readline()
            for i, question, wanted in asked:
                for budget in BUDGETS:
                    reply = None
                    if ready:
                        began = time.perf_counter()
                        server.stdin.write(json.dumps({"question": question, "budget": budget}) + "\n")
                        server.stdin.flush()
                        reply = json.loads(server.stdout.readline() or "null")
                    if reply:
                        add(i, wanted, budget, reply["text"], {p: set(l) for p, l in reply["lines"].items()}, {tuple(p) for p in reply["places"]}, 1000 * (time.perf_counter() - began))
                    else:
                        add(i, wanted, budget, "", {}, set(), 0, True)
            server.kill()
            server.wait(20)
            continue
        state = home / "state" / system / name
        state.mkdir(parents=True, exist_ok=True)
        env = {**os.environ, "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state)}
        subprocess.run([exe, "index"], cwd=tree, env=env, check=True, capture_output=True)
        server = McpProcess(Path(exe), tree, env)
        for i, question, wanted in asked:
            for budget in BUDGETS:
                tool, key = ("findex_context", "task") if system.startswith("context") else ("findex_investigate", "question")
                began = time.perf_counter()
                reply = server.request("tools/call", {"name": tool, "arguments": {key: question, "budget_tokens": budget}})[0]["result"]
                text = reply["content"][0]["text"]
                add(i, wanted, budget, text, *shown_by_text(text), 1000 * (time.perf_counter() - began), bool(reply.get("isError")))
        server.proc.stdin.close()
        server.proc.wait(20)
    return out


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--data", type=Path, required=True)
    parser.add_argument("--questions", type=Path, required=True)
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--system", action="append", required=True)
    parser.add_argument("--each", type=int, default=30)
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--only", nargs="*")
    parser.add_argument("--against", default="investigate")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    by_repo = defaultdict(list)
    for number, item in enumerate(json.loads(args.questions.read_text(encoding="utf-8"))):
        by_repo[item["repo"].split("/")[-1]].append((number, item["question"], [c["id"] for c in item["chunks"]]))
    rng, systems = random.Random(20261226), [(s.split("=", 1)[0], str(Path(s.split("=", 1)[1]).absolute())) for s in args.system]
    jobs = [(args.data, args.home, name, sorted(rng.sample(some, min(args.each, len(some)))), systems) for name, some in sorted(by_repo.items())]
    with ProcessPoolExecutor(args.workers) as pool:
        rows = [r for some in pool.map(one, [j for j in jobs if not args.only or j[2] in args.only]) for r in some]
    if args.out.exists():
        old = json.loads(args.out.read_text())
        new = {(r["system"], r["repo"]) for r in rows}
        rows += [r for r in old if (r["system"], r["repo"]) not in new]
    args.out.write_text(json.dumps(rows))
    for budget in BUDGETS:
        of = {s: sorted((r for r in rows if r["system"] == s and r["budget"] == budget), key=lambda r: r["id"]) for s in dict.fromkeys(r["system"] for r in rows)}
        for s, some in of.items():
            ms = sorted(r["ms"] for r in some)
            print(f"{budget:5} {s:14} chunks {100 * mean(r['chunks'] for r in some):5.1f}  all {100 * mean(r['all'] for r in some):5.1f}  tokens {mean(r['tokens'] for r in some):5.0f}  ms {ms[len(ms) // 2]:5.0f}  failed {sum(r['failed'] for r in some)}  n {len(some)}")
        for s in of:
            if s != args.against and len(of[s]) == len(of.get(args.against, ())):
                print(f"      {args.against} - {s}: " + "; ".join("{} {:+} [{:+}, {:+}]".format(m, *interval(of[args.against], of[s], lambda r, m=m: r[m])) for m in ("chunks", "all")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
