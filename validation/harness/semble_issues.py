"""Findex (with and without its model) and Semble on the frozen issue sets of localization.py.

A task is a GitHub issue title, asked of the source tree before the fix; the gold files are the
non-test sources the fix changed. Every system sees the same tree. No task here was used to fit
the ranker. `--commits` asks the commit subjects of commits.py (test split) instead.
Usage: semble_issues.py [--commits] [--out DIR]
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import io
import json
from pathlib import Path
import random
import shutil
import subprocess
import tarfile

from common import VALIDATION, results_dir, write_json
from issues import HISTORY
from localization import freeze_binary
from semble_bench import HOME, MODELS, run_findex, run_semble

SETS = {"v1": "issue_localization.jsonl", "v2": "issue_localization_v2.jsonl"}
SYSTEMS = ("findex-model", "findex-lexical", "semble")
KS = (1, 3, 5, 10)


def tree_of(task: dict) -> Path:
    tree = HOME / "issues" / task.get("tree", task["id"])
    if not (tree / ".git").exists():
        shutil.rmtree(tree, ignore_errors=True)
        archive = subprocess.run(["git", "-C", str(HISTORY / task["corpus"]), "archive", task["base_commit"]],
                                 check=True, capture_output=True).stdout
        with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
            tar.extractall(tree, members=[m for m in tar if m.isfile()], filter="data")
        (tree / ".git").mkdir()
    return tree


def summary(rows: list[dict], system: str) -> dict:
    firsts = [r[system] for r in rows]
    return {"n": len(rows), **{f"hit@{k}": round(sum(f is not None and f <= k for f in firsts) / len(rows), 4) for k in KS},
            "mrr": round(sum(1 / f for f in firsts if f) / len(rows), 4)}


def difference(rows: list[dict], system: str, k: int) -> dict:
    hit = [[int(r[s] is not None and r[s] <= k) for s in (system, "semble")] for r in rows]
    diffs, rng = [a - b for a, b in hit], random.Random(20261225)
    means = sorted(sum(rng.choices(diffs, k=len(diffs))) / len(diffs) for _ in range(10_000))
    return {"difference": round(sum(diffs) / len(diffs), 4), "ci95": [round(means[250], 4), round(means[9750], 4)]}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=VALIDATION.parent / "target" / "release" / "findex.exe")
    parser.add_argument("--workers", type=int, default=6)
    parser.add_argument("--commits", action="store_true", help="the test split of commit_localization.jsonl")
    parser.add_argument("--out", default=None)
    args = parser.parse_args()
    out = results_dir(args.out)
    if (out / "semble-issues.json").exists():
        raise ValueError("Preserve attempted measurements; select a new output directory")
    frozen, digest = freeze_binary(args.exe)
    exes = {name: HOME / "bin" / f"{digest[:12]}{suffix}" / "findex.exe"
            for name, suffix in (("findex-model", "-model"), ("findex-lexical", "-lexical"))}
    for name, exe in exes.items():
        exe.parent.mkdir(parents=True, exist_ok=True)
        if not exe.exists():
            shutil.copy2(frozen, exe)
        if name == "findex-model" and not (exe.parent / "findex-model").exists():
            shutil.copytree(MODELS / "blink-code-16M-int8", exe.parent / "findex-model")
    sets = {"commits": "commit_localization.jsonl"} if args.commits else SETS
    tasks = [{**json.loads(line), "set": name} for name, file in sets.items()
             for line in (VALIDATION / "golden" / file).read_text(encoding="utf-8").splitlines()]
    tasks = [t for t in tasks if not args.commits or t["split"] == "test"]

    def one(task: dict) -> dict:
        tree, row = tree_of(task), {k: task[k] for k in ("id", "set", "corpus")}
        for system in SYSTEMS:
            got = run_semble(tree, [task["query"]]) if system == "semble" else run_findex(
                exes[system], tree, HOME / "state" / "issues" / system / task["id"], [task["query"]])
            files = [p.replace("\\", "/") for p in got["rows"][0]["files"]]
            row[system] = next((i + 1 for i, p in enumerate(files) if p in task["gold_files"]), None)
        return row

    with ThreadPoolExecutor(args.workers) as pool:
        rows = list(pool.map(one, tasks))
    parts = {"all": rows, **{name: [r for r in rows if r["set"] == name] for name in sets}}
    result = {name: {**{s: summary(part, s) for s in SYSTEMS},
                     "against_semble": {s: {f"hit@{k}": difference(part, s, k) for k in KS} for s in SYSTEMS[:2]}}
              for name, part in parts.items()}
    write_json(out / "semble-issues.json", {"status": "EXECUTED", "findex_sha256": digest, "results": result, "per_task": rows})
    for name, part in result.items():
        for system in SYSTEMS:
            print(name, system, part[system])
        print(name, part["against_semble"])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
