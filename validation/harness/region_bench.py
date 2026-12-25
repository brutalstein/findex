"""Line-level quality of what is shown for an issue report, at several token budgets (SWE-Explore, arXiv 2606.07297).

Data, trees and labels come from explore_bench.py. Two things are new: every budget is scored, and there is a third
set of issues, `fresh`: issues of the test repositories that explore_bench.py left out, so no system was ever scored
on them. validation/golden/explore_fresh.json was written before the first region experiment.

Each answer is read twice. `top5` is the benchmark's protocol: the first five regions. `all` takes every region of the
answer that fits the budget in cl100k_base tokens, location line included, which is what an agent pays for.
Trees and indexes are kept between runs under --home, so a variant only pays for its questions.
Usage: python region_bench.py freeze | python region_bench.py score --split dev|test|fresh [--semble] --exe NAME=PATH --out FILE
"""
from __future__ import annotations

import argparse
from concurrent.futures import ProcessPoolExecutor
import json
import math
import os
from pathlib import Path
import random
import subprocess
import sys
import time

from common import VALIDATION, isolated_env, percentiles, sha256_file, write_json
import explore_bench as explore
from mcp_client import McpProcess

BUDGETS = (500, 1000, 2000, 4000)
FRESH = VALIDATION / "golden" / "explore_fresh.json"
FRESH_PER_REPO = 20
KEYS = ("precision", "recall", "f1", "context_efficiency", "hit_file", "hit_region", "ndcg500", "lines", "regions")


def freeze() -> None:
    issues, truth = explore.load()
    split = json.loads(explore.SPLIT.read_text(encoding="utf-8"))
    used = {i for part in ("dev", "test") for ids in split[part].values() for i in ids}
    fresh: dict[str, list[str]] = {}
    for name, issue in issues.items():
        if issue["repo"].lower() in split["test"] and name not in used and truth[name]["main_files"]:
            fresh.setdefault(issue["repo"].lower(), []).append(name)
    write_json(FRESH, {"rule": "issues of the test repositories of explore_split.json that it left out, by "
                               f"sha256('findex-explore-1:'+name), at most {FRESH_PER_REPO} per repository",
                       "dataset": split["dataset"],
                       "fresh": {r: sorted(sorted(ids, key=explore.digest)[:FRESH_PER_REPO]) for r, ids in sorted(fresh.items())}})


def chosen(split: str) -> dict[str, list[str]]:
    return json.loads((FRESH if split == "fresh" else explore.SPLIT).read_text(encoding="utf-8"))[split]


def measure(regions: list, truth: dict, tree: Path) -> dict:
    """The benchmark's own metrics on the regions given; nDCG as in its section 3.4."""
    core_regions = truth["read_core_regions"]
    core = explore.lines_of(core_regions, tree)
    optional = [r for rs in truth["read_optional_regions_map"].values() for r in rs]
    allowed = core | explore.lines_of(optional, tree)
    each = [explore.lines_of([r], tree) for r in regions]
    shown = set().union(*each) if each else set()
    hit = len(shown & core)
    precision, recall = hit / len(shown) if shown else 0.0, hit / len(core) if core else 0.0

    def gain(ordered: list[set]) -> float:
        used, total, known = 0, 0.0, set()
        for i, lines in enumerate(ordered):
            if used + len(lines) > explore.LINES:
                break
            used += len(lines)
            total += len((lines & core) - known) / math.log2(i + 2)
            known |= lines
        return total

    # Ideal: the core regions, longest first, the one crossing the line budget cut to fit.
    ideal, left = [], explore.LINES
    for lines in sorted((explore.lines_of([r], tree) for r in core_regions), key=len, reverse=True):
        lines = set(sorted(lines)[:left])
        left -= len(lines)
        ideal.append(lines)
    best = gain(ideal)
    files = set(truth["read_core_files"])
    return {"precision": precision, "recall": recall, "f1": 2 * precision * recall / (precision + recall) if hit else 0.0,
            "context_efficiency": len(shown & allowed) / len(shown) if shown else 0.0,
            "hit_file": len({r[0] for r in regions} & files) / len(files) if files else 0.0,
            "hit_region": sum(bool(explore.lines_of([r], tree) & shown) for r in core_regions) / max(1, len(core_regions)),
            "ndcg500": min(1.0, gain(each) / best) if best else 0.0, "lines": float(len(shown)), "regions": float(len(regions))}


def fitting(units: list[tuple[list, str]], budget: int, enc) -> list:
    """The first regions whose text and location lines fit the budget."""
    used, kept = 0, []
    for region, text in units:
        used += len(enc.encode(f"{region[0]}:{region[1]}-{region[2]}\n{text}", disallowed_special=()))
        if used > budget:
            break
        kept.append(region)
    return kept


def one(job: tuple) -> dict:
    repo, name, issue, truth, args = job
    import tiktoken
    enc = tiktoken.get_encoding("cl100k_base")
    row = {"id": name, "repo": repo}
    place = args.home / explore.digest(name)[:12]
    tree, text = place / "t", explore.task_text(issue)
    try:
        if not (place / "ready").exists():
            explore.materialize(repo, issue["base_commit"], tree)
            (place / "ready").touch()

        def rate(units: list, budget: int) -> dict:
            return {"top5": measure([r for r, _ in units[: explore.REGIONS]], truth, tree),
                    "all": measure(fitting(units, budget, enc), truth, tree)}

        if args.semble:
            from semble import SembleIndex
            index = SembleIndex.from_path(tree)
            index.search(text, top_k=50)
            started = time.perf_counter()
            found = index.search(text, top_k=50)
            row["semble"] = {"ms": 1000 * (time.perf_counter() - started)}
            units = [([r.chunk.file_path, r.chunk.start_line, r.chunk.end_line], r.chunk.content) for r in found]
            for budget in BUDGETS:
                # An agent that asks for a budget gets the chunks that fit it, never more.
                kept = len(fitting(units, budget, enc))
                row["semble"][str(budget)] = rate(units[:kept], budget)
            files = list(dict.fromkeys(r[0] for r, _ in units))
            row["semble"]["hit@1"] = float(bool(files) and files[0] in truth["main_files"])
        for system, (exe, digest) in args.systems.items():
            env = isolated_env(args.home / "state")
            subprocess.run([str(exe), "index"], cwd=tree, env=env, capture_output=True, check=True, timeout=900)
            server = McpProcess(exe, tree, env)
            try:
                server.call_tool("findex_context", {"task": text, "budget_tokens": 500})
                got: dict = {"ms": []}
                for budget in BUDGETS:
                    call = {"task": text, "budget_tokens": budget}
                    payload, raw, seconds, error = server.call_tool("findex_context", {**call, "format": "json"})
                    if error or payload is None:
                        raise RuntimeError(raw[:300])
                    _, answer, _, _ = server.call_tool("findex_context", call)
                    units = [([e["path"], e["line"], min(e["end_line"], e["line"] + e["text"].count("\n"))], e["text"]) for e in payload["evidence"]]
                    got[str(budget)] = {**rate(units, budget), "answer_tokens": len(enc.encode(answer, disallowed_special=())),
                                        "shown": [r for r, _ in units]}
                    got["ms"].append(1000 * seconds)
                files = list(dict.fromkeys(payload["ranked"] + [u[0][0] for u in units]))
                ranks = [files.index(f) + 1 for f in truth["main_files"] if f in files]
                got.update({"hit@1": float(1 in ranks), "hit@5": float(any(r <= 5 for r in ranks)),
                            "ms": sum(got["ms"]) / len(got["ms"]), "ranked": payload["ranked"], "intent": payload["intent"]})
                row[system] = got
            finally:
                server.close()
    except Exception as error:  # noqa: BLE001 - counted, never dropped silently
        row["error"] = f"{type(error).__name__}: {error}"[:300]
    return row


def compare(rows: list[dict], a: str, b: str, budget: str, view: str, key: str) -> dict:
    """Difference a - b with a repository-clustered bootstrap interval."""
    repos: dict[str, list[float]] = {}
    for row in rows:
        repos.setdefault(row["repo"], []).append(row[a][budget][view][key] - row[b][budget][view][key])
    groups, rng = [(sum(v), len(v)) for v in repos.values()], random.Random(20261225)
    means = []
    for _ in range(5000):
        drawn = rng.choices(groups, k=len(groups))
        means.append(sum(s for s, _ in drawn) / sum(n for _, n in drawn))
    means.sort()
    return {"difference": round(sum(s for s, _ in groups) / len(rows), 4), "ci95": [round(means[125], 4), round(means[4874], 4)]}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("freeze", "fetch", "score"))
    parser.add_argument("--split", choices=("dev", "test", "fresh"), default="dev")
    parser.add_argument("--exe", action="append", default=[], help="NAME=PATH; the first one is the reference")
    parser.add_argument("--semble", action="store_true", help="also score Semble; run with a Python that has it")
    parser.add_argument("--home", type=Path, default=explore.HOME / "kept")
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--out", type=Path, default=None)
    args = parser.parse_args()
    if args.command == "freeze":
        freeze()
        return 0
    picked = chosen(args.split)
    issues, truth = explore.load()
    if args.command == "fetch":
        explore.fetch(picked)
        return 0
    if args.out and args.out.exists():
        raise SystemExit("Preserve attempted measurements; select a new output file")
    paths = {name: Path(path).resolve() for name, path in (e.split("=", 1) for e in args.exe)}
    args.systems = {name: (path, sha256_file(path)) for name, path in paths.items()}
    jobs = [(r, i, issues[i], truth[i], args) for r, ids in picked.items() for i in ids]
    with ProcessPoolExecutor(args.workers) as pool:
        every = list(pool.map(one, jobs))
    rows = [r for r in every if "error" not in r]
    failed = [r for r in every if "error" in r]
    systems = [*(["semble"] if args.semble else []), *args.systems]
    summary = {}
    for system in systems:
        table = {b: {v: {k: round(sum(r[system][b][v][k] for r in rows) / len(rows), 4) for k in KEYS} for v in ("top5", "all")}
                 for b in map(str, BUDGETS)}
        summary[system] = {"hit@1": round(sum(r[system]["hit@1"] for r in rows) / len(rows), 4),
                           "latency_ms": percentiles([r[system]["ms"] for r in rows]), "budgets": table}
        for view in ("top5", "all"):
            for b, views in table.items():
                print(f"{system:12} {view:4} {b:>5} " + " ".join(f"{k}={v:.3f}" if v < 2 else f"{k}={v:.0f}" for k, v in views[view].items()))
        print(system, "hit@1", summary[system]["hit@1"], "ms", summary[system]["latency_ms"])
    against = {s: {b: {v: {k: compare(rows, s, systems[0], b, v, k) for k in KEYS} for v in ("top5", "all")}
                   for b in map(str, BUDGETS)} for s in systems[1:]}
    print("issues", len(every), "failed", failed)
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        write_json(args.out, {"split": args.split, "issues": len(every), "failed": failed, "reference": systems[0],
                              "findex_sha256": {n: d for n, (_, d) in args.systems.items()}, "summary": summary,
                              "against_reference": against, "rows": rows})
    return 0


if __name__ == "__main__":
    sys.exit(main())
