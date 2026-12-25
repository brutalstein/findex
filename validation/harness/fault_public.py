#!/usr/bin/env python3
"""Runs a Findex build on public function-localization benchmarks and scores it by their own rules and labels.

    python validation/harness/fault_public.py run   --home DIR --split lite --system findex=PATH
    python validation/harness/fault_public.py score --home DIR --split lite --system findex [--left-out SweRank/src/refactored_eval_localization.py]

Splits: `lite` (SWE-bench Lite) and `loc` (Loc-Bench V1) with the labels of LocAgent, which SWERank uses; `poly-python`, `poly-javascript`,
`poly-typescript` (SWE-PolyBench) with its `modified_nodes`, which SpIDER uses. A snapshot is fetched, indexed, asked and deleted again.

Functions are compared by the benchmarks' own names, `path:Class.method`. Acc@k is SWERank's: every labelled function among the first k (the first k all labelled
when there are more than k), `C.__init__` counts as `C`, and --left-out skips the
issues its evaluator lists (its published Loc-Bench numbers fit all 560, so not there). `accuracy@20`
is SpIDER's, without that allowance. SpIDER drops labels outside its own candidate pool; here every labelled function counts.
"""
from __future__ import annotations

import argparse
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import json
from pathlib import Path
import re
import shutil
import subprocess
import time

from fault_bench import KEEP, compare, environment, mean
from fault_corpus import checkout, instances, key, rank

FUNCTION = {"function_definition", "function_declaration", "method_definition", "method_declaration", "constructor_definition", "constructor_declaration",
            "arrow_function", "function_expression", "generator_function_declaration", "function", "method"}
CLASS = {"class_definition", "class_declaration", "interface_declaration", "enum_declaration"}


def one(job: tuple) -> str:
    home, split, row, exe, tag = job
    out = home / "runs" / split / tag / (key(row["id"]) + ".json")
    if out.exists():
        return ""
    tree, env = home / "trees" / (split + "-" + tag) / key(row["id"]), environment(home, tag, split, row["id"])
    body: dict = {"id": row["id"], "ranked": []}
    try:
        checkout(tree, row["repo"], row["commit"])
        started = time.perf_counter()
        subprocess.run([exe, "index"], cwd=tree, env=env, check=True, capture_output=True)
        indexed = time.perf_counter()
        got = subprocess.run([exe, "locate", "--json", "--limit", str(KEEP), "-"], cwd=tree, env=env, input=row["issue"].encode(), check=True, capture_output=True)
        body |= {"index_s": round(indexed - started, 2), "locate_s": round(time.perf_counter() - indexed, 2),
                 "ranked": [[f["path"], f["name"], f["start_line"], f["end_line"]] for f in json.loads(got.stdout)["functions"]]}
    except Exception as error:  # noqa: BLE001 - scored zero and reported
        body["error"] = (str(error) + str(getattr(error, "stderr", b"") or b"")[-300:])[:500]
        if "fetch" in body["error"]:
            return f"NOT FETCHED {row['id']}: {body['error'][:200]}"
    finally:
        shutil.rmtree(tree, ignore_errors=True)
        shutil.rmtree(home / "state" / tag / split / key(row["id"]), ignore_errors=True)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(body))
    return f"{row['id']}: {body['error']}" if "error" in body else ""


def labels(row: dict, split: str) -> set[str]:
    if not split.startswith("poly-"):
        return {name.removesuffix(".__init__") for name in row["official"]}
    out = set()
    for node in row["official"]:
        path, *steps = node.split("->")
        steps = [s.split(":", 1) for s in steps if ":" in s]
        kinds = [kind for kind, _ in steps if kind in FUNCTION | CLASS]
        if kinds and kinds[-1] in FUNCTION:
            out.add(f"{path}:{'.'.join(name for _, name in steps)}")
    return out


def grade(ranked: list, wanted: set, split: str) -> dict:
    names = [f"{path}:{name}" for path, name, *_ in ranked]
    if not split.startswith("poly-"):
        names = [n.removesuffix(".__init__") for n in names]
    # A getter and its setter, or two versions of a function, have one name.
    hits = [int(n in wanted) for n in dict.fromkeys(names)]
    out = {f"hit@{k}": float(any(hits[:k])) for k in (1, 5, 10, 20)}
    out |= {f"acc@{k}": float(sum(hits[:k]) == min(k, len(wanted))) for k in (5, 10, 20)}
    out |= {f"recall@{k}": sum(hits[:k]) / len(wanted) for k in (5, 10, 20)}
    out["accuracy@20"] = float(sum(hits[:20]) == len(wanted))
    out["mrr@20"] = next((1 / (i + 1) for i, h in enumerate(hits[:20]) if h), 0.0)
    out["pool"] = sum(hits) / len(wanted)
    return out


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("run", "score"))
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", action="append", required=True)
    parser.add_argument("--system", required=True, help="NAME, for `run` NAME=PATH")
    parser.add_argument("--left-out", type=Path)
    parser.add_argument("--workers", type=int, default=3)
    parser.add_argument("--limit", type=int)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    home, (tag, _, exe) = args.home.resolve(), args.system.partition("=")
    skipped = set(re.findall(r"'([\w.-]+__[\w.-]+-\d+)'", args.left_out.read_text(encoding="utf-8"))) if args.left_out else set()
    out: dict = {}
    for split in args.split:
        rows = sorted((r for r in instances(home, split) if labels(r, split)), key=lambda r: rank(r["id"]))[:args.limit]
        if args.command == "run":
            with ProcessPoolExecutor(args.workers) as pool:
                for line in pool.map(one, [(home, split, row, str(Path(exe).resolve()), tag) for row in rows]):
                    if line:
                        print(line, flush=True)
            continue
        graded, repo, missing = {}, {}, 0
        for row in rows:
            path = home / "runs" / split / tag / (key(row["id"]) + ".json")
            if row["id"] in skipped or not path.exists():
                missing += row["id"] not in skipped
                continue
            graded[row["id"]], repo[row["id"]] = grade(json.loads(path.read_text())["ranked"], labels(row, split), split), row["repo"].lower()
        zero = {i: dict.fromkeys(g, 0.0) for i, g in graded.items()}
        by = defaultdict(list)
        for i, g in graded.items():
            by[repo[i]].append(g)
        names = list(next(iter(graded.values())))
        out[split] = {"issues": len(graded), "repositories": len(by), "not_run": missing, "mean": {n: round(100 * mean(list(graded.values()), n), 2) for n in names},
                      "interval": {n: compare(graded, zero, repo, n)[1:] for n in names}, "by_repository": {r: {"issues": len(v)} | {n: round(100 * mean(v, n), 1) for n in ("acc@10", "recall@20")} for r, v in sorted(by.items())},
                      "rows": graded}
        print(split, {k: out[split][k] for k in ("issues", "repositories", "not_run")})
        print("   ", " ".join(f"{n}={v} {out[split]['interval'][n]}" for n, v in out[split]["mean"].items()))
    if args.out:
        args.out.write_text(json.dumps(out, indent=1))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
