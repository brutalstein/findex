"""Recall at fixed token budgets: Semble's own benchmark, with Findex added.

Queries, labels, repository pins, tokenizer (cl100k_base), curve and recall functions are imported from
MinishLab/semble's `benchmarks` package, never copied, so both systems are scored by the same code. Both read the
same copy of each benchmark directory. Semble returns one ranked list of 50 chunks, cut at each budget, as in the
official script. Findex is asked once per budget, because a budget is an argument of `findex_context`; its answer is
then cut at the same budget by the same function.

Three readings of every answer:
  content    the official rule: only the source text of a unit costs tokens
  located    each unit also pays for its own `path:first-last` line, the same way for every system
  delivered  Findex pays for its whole rendered answer: if that exceeds the budget it scores zero. Semble pays for
             its own JSON result, entry by entry

The labels are whole files for 1,462 of 1,496 targets, so a system gains recall by showing less of each file. The
control `semble-N` (Semble's chunks cut to their first N lines, its own `max_snippet_lines` option) tells how much of
a difference is only that.
Usage: python token_budget.py --semble CHECKOUT --home DIR --split dev|test|all --exe NAME=PATH ... --out FILE
"""
from __future__ import annotations

import argparse
from concurrent.futures import ProcessPoolExecutor
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

BUDGETS = (500, 1000, 2000, 4000)
KINDS = ("content", "located", "delivered")
TRIMS = (3, 5, 10)
HERE = Path(__file__).resolve().parent
SPLIT = HERE.parent / "golden" / "semble_split.json"


def tree_for(home: Path, spec) -> Path:
    tree = home / "trees" / spec.name
    if not (tree / ".git").exists():
        shutil.copytree(spec.benchmark_dir, tree, dirs_exist_ok=True, ignore=lambda d, names: [
            n for n in names if n == ".git" or (Path(d) / n).is_symlink()])
        (tree / ".git").mkdir()
    return tree


def one(job: tuple) -> list[dict]:
    name, args = job
    sys.path[:0] = [str(args.semble), str(HERE)]
    import tiktoken
    from benchmarks.data import load_repo_specs, load_tasks
    from benchmarks.token_efficiency import _curve, _recall_at, _semble_units, _tokens_to_first_hit
    from semble import SembleIndex
    from semble.types import Chunk
    from semble.utils import format_results
    from common import isolated_env
    from mcp_client import McpProcess

    enc = tiktoken.get_encoding("cl100k_base")
    spec = load_repo_specs()[name]
    head = subprocess.run(["git", "-C", str(spec.checkout_dir), "rev-parse", "HEAD"], capture_output=True, text=True)
    if head.stdout.strip() != spec.revision:
        raise RuntimeError(f"{name} is not at its pinned revision")
    tasks, tree = load_tasks({name: spec}), tree_for(args.home, spec)
    rows = [{"repo": name, "language": t.language, "category": t.category, "query": t.query,
             "targets": len(t.all_relevant)} for t in tasks]

    def unit(chunk, content: str, end: int | None = None) -> Chunk:
        return Chunk(content=content, file_path=chunk.file_path, start_line=chunk.start_line, end_line=end or chunk.end_line)

    def located(units: list) -> list:
        return [unit(u, f"{u.file_path}:{u.start_line}-{u.end_line}\n{u.content}") for u in units]

    if not args.no_semble:
        index = SembleIndex.from_path(tree)
        for row, task in zip(rows, tasks):
            total = len(task.all_relevant)

            def recalls(units: list) -> dict:
                curve = _curve(units, task.all_relevant, enc)
                return {str(b): _recall_at(curve, b, total) for b in BUDGETS}

            started = time.perf_counter()
            units = _semble_units(index, task.query)
            seconds = time.perf_counter() - started
            for trim in (None, *TRIMS):
                shown = units if trim is None else [
                    unit(u, "\n".join(u.content.splitlines()[:trim]), min(u.end_line, u.start_line + trim - 1)) for u in units]
                row["semble" if trim is None else f"semble-{trim}"] = {
                    "content": recalls(shown), "located": recalls(located(shown)),
                    "first_hit": _tokens_to_first_hit(_curve(shown, task.all_relevant, enc)), "ms": 1000 * seconds}
            results = index.search(task.query, top_k=50)
            entries = format_results(task.query, results)["results"]
            row["semble"]["delivered"] = recalls([unit(r.chunk, json.dumps(e)) for r, e in zip(results, entries)])
    for system, exe in args.systems.items():
        env = isolated_env(args.home / "state" / f"{int(args.started)}-{os.getpid()}-{system}" / name)
        started = time.perf_counter()
        subprocess.run([str(exe), "index"], cwd=tree, env=env, capture_output=True, check=True, timeout=900)
        built = time.perf_counter() - started
        server = McpProcess(exe, tree, env)
        try:
            for row, task in zip(rows, tasks):
                total = len(task.all_relevant)
                got = {k: {} for k in (*KINDS, "units", "files", "lines", "answer_tokens", "ms")}
                for budget in BUDGETS:
                    call = {"task": task.query, "budget_tokens": budget}
                    payload, text, seconds, error = server.call_tool("findex_context", {**call, "format": "json"})
                    if error or payload is None:
                        raise RuntimeError(f"findex_context failed on {task.query!r}: {text[:300]}")
                    _, answer, _, _ = server.call_tool("findex_context", call)
                    units = [Chunk(content=e["text"], file_path=e["path"], start_line=e["line"],
                                   # A long definition names its whole span but shows its first lines.
                                   end_line=min(e["end_line"], e["line"] + e["text"].count("\n")))
                             for e in payload["evidence"]]
                    key, whole = str(budget), len(enc.encode(answer, disallowed_special=()))
                    curve = _curve(units, task.all_relevant, enc)
                    got["content"][key] = _recall_at(curve, budget, total)
                    got["located"][key] = _recall_at(_curve(located(units), task.all_relevant, enc), budget, total)
                    got["delivered"][key] = curve[-1][1] / total if whole <= budget else 0.0
                    got["answer_tokens"][key], got["ms"][key] = whole, 1000 * seconds
                    got["units"][key], got["files"][key] = len(units), len({u.file_path for u in units})
                    got["lines"][key] = sum(u.end_line - u.start_line + 1 for u in units)
                    got["intent"], got["first_hit"] = payload["intent"], _tokens_to_first_hit(curve)
                row[system] = {**got, "index_s": round(built, 3)}
        finally:
            server.close()
    return rows


def bootstrap(rows: list[dict], a: str, b: str, kind: str, budget: str) -> dict:
    """Difference a - b, 10,000 resamples of repositories."""
    import numpy as np
    repos: dict[str, list[float]] = {}
    for row in rows:
        repos.setdefault(row["repo"], []).append(row[a][kind][budget] - row[b][kind][budget])
    sums, sizes = np.array([sum(v) for v in repos.values()]), np.array([len(v) for v in repos.values()])
    drawn = np.random.default_rng(20261225).integers(0, len(sums), (10_000, len(sums)))
    means = sums[drawn].sum(1) / sizes[drawn].sum(1)
    low, high = np.percentile(means, [2.5, 97.5])
    return {"difference": round(float(sums.sum() / sizes.sum()), 4), "ci95": [round(float(low), 4), round(float(high), 4)]}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--semble", type=Path, required=True, help="MinishLab/semble at the commit in semble_split.json")
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", choices=("dev", "test", "all"), default="dev")
    parser.add_argument("--exe", action="append", default=[], help="NAME=PATH; the model is read from beside PATH")
    parser.add_argument("--no-semble", action="store_true")
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--out", type=Path, default=None)
    args = parser.parse_args()
    frozen = json.loads(SPLIT.read_text(encoding="utf-8"))
    commit = subprocess.run(["git", "-C", str(args.semble), "rev-parse", "HEAD"], capture_output=True, text=True)
    if commit.stdout.strip() != frozen["semble_commit"]:
        raise SystemExit("semble checkout is not at the pinned commit")
    if args.out and args.out.exists():
        raise SystemExit("Preserve attempted measurements; select a new output file")
    args.systems = {name: Path(path).resolve() for name, path in (e.split("=", 1) for e in args.exe)}
    args.semble, args.started = args.semble.resolve(), time.time()
    names = [n for part in (("dev", "test") if args.split == "all" else (args.split,)) for n in frozen[part]]
    with ProcessPoolExecutor(args.workers) as pool:
        rows = [row for part in pool.map(one, [(n, args) for n in names]) for row in part]

    def mean(system: str, key: str, digits: int) -> dict:
        return {str(b): round(sum(r[system][key][str(b)] for r in rows) / len(rows), digits) for b in BUDGETS}

    systems, summary = [k for k in rows[0] if isinstance(rows[0][k], dict)], {}
    for system in systems:
        summary[system] = {k: mean(system, k, 4) for k in KINDS if k in rows[0][system]}
        shown = "  ".join(k + " " + " ".join(f"{v:.3f}" for v in values.values()) for k, values in summary[system].items())
        for k in ("units", "files", "lines", "answer_tokens"):
            if k in rows[0][system]:
                summary[system][f"mean_{k}"] = mean(system, k, 1)
        print(f"{system:12} {shown}", list(summary[system].get("mean_lines", {}).values()), flush=True)
    against = {s: {k: {str(b): bootstrap(rows, s, "semble", k, str(b)) for b in BUDGETS} for k in KINDS}
               for s in args.systems} if "semble" in systems else {}
    for system, kinds in against.items():
        print(system, "- semble, content:", {b: (v["difference"], v["ci95"]) for b, v in kinds["content"].items()})
    if args.out:
        from common import sha256_file, write_json
        args.out.parent.mkdir(parents=True, exist_ok=True)
        write_json(args.out, {"split": args.split, "semble_commit": frozen["semble_commit"], "queries": len(rows),
                              "tokenizer": "cl100k_base", "findex_sha256": {n: sha256_file(p) for n, p in args.systems.items()},
                              "summary": summary, "against_semble": against, "per_query": rows})
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
