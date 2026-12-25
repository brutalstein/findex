"""Score Findex and Semble on Semble's own benchmark (63 pinned repositories, 1,251 queries).

Queries, relevance labels, repository pins and the NDCG formula are Semble's
(github.com/MinishLab/semble, benchmarks/, pinned in semble_split.json); Findex wrote none of them.
Every system indexes the same copy of each benchmark directory. The unit is a file: results are
reduced to unique paths, because Semble returns several chunks of one file and Findex returns files.
Semble is also scored with its own chunk-level protocol; the better of its two numbers is the bar.

The split in validation/golden/semble_split.json was fixed before any system was scored. Ranking work
may look at `dev` only; `test` is reported in aggregate.
Usage: semble_bench.py --split dev|test|all [--systems findex,semble] [--no-model] [--exe findex.exe] [--out DIR]
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

from common import VALIDATION, WORK, isolated_env, percentiles, results_dir, sha256_file, write_json
from localization import freeze_binary
import phrasing
from mcp_client import McpProcess

HOME = WORK / "semble"
SOURCE, REPOS, TREES = HOME / "src" / "benchmarks", HOME / "repos", HOME / "trees"
SPLIT = VALIDATION / "golden" / "semble_split.json"
MODELS = WORK / "models"
SEMBLE = r"""
import json, os, sys, time
from semble import SembleIndex
tree, queries = sys.argv[1], json.load(sys.stdin)
from pathlib import Path
started = time.perf_counter()
index = SembleIndex.from_path(Path(tree))
built = time.perf_counter() - started
rows = []
for query in queries:
    index.search(query, top_k=10)
    started = time.perf_counter()
    top = index.search(query, top_k=10)
    seconds = time.perf_counter() - started
    deep = index.search(query, top_k=50)
    rows.append({"seconds": seconds,
                 "chunks": [[r.chunk.file_path, r.chunk.start_line, r.chunk.end_line] for r in top],
                 "files": list(dict.fromkeys(r.chunk.file_path for r in deep))})
print(json.dumps({"index_s": built, "rows": rows}))
"""


def tree_for(spec: dict) -> Path:
    """The benchmark directory alone, as its own project root, shared by every system."""
    tree = TREES / spec["name"]
    if not (tree / ".git").exists():
        source = REPOS / spec["name"] / (spec.get("benchmark_root") or "")
        shutil.rmtree(tree, ignore_errors=True)
        shutil.copytree(source, tree, ignore=lambda d, names: [n for n in names if n == ".git" or (Path(d) / n).is_symlink()])
        (tree / ".git").mkdir()
    return tree


def matches(path: str, target: str) -> bool:
    return path == target or path.endswith("/" + target) or target.endswith("/" + path)


def ndcg(ranks: list[int], relevant: int, k: int = 10) -> float:
    gains = {r for r in ranks if r <= k}
    ideal = sum(1 / math.log2(i + 2) for i in range(min(k, relevant)))
    return sum(1 / math.log2(r + 1) for r in gains) / ideal if ideal else 0.0


def score(paths: list[str], targets: list[dict], spans: list | None = None) -> dict:
    ranks = []
    for target in targets:
        for i, path in enumerate(paths):
            hit = matches(path, target["path"])
            if hit and spans and target.get("start_line") is not None and target.get("end_line") is not None:
                hit = spans[i][1] >= target["start_line"] and spans[i][0] <= target["end_line"]
            if hit:
                ranks.append(i + 1)
                break
    return {"ndcg@10": ndcg(ranks, len(targets)), "hit@1": float(1 in ranks), "first": min(ranks, default=None),
            "recall@10": sum(r <= 10 for r in ranks) / len(targets)}


def run_findex(exe: Path, tree: Path, state: Path, queries: list[str]) -> dict:
    shutil.rmtree(state, ignore_errors=True)
    env = isolated_env(state)
    started = time.perf_counter()
    subprocess.run([str(exe), "index"], cwd=tree, env=env, capture_output=True, check=True, timeout=900)
    built = time.perf_counter() - started
    server, rows = McpProcess(exe, tree, env), []
    try:
        for query in queries:
            payload, text, seconds, error = server.call_tool(
                "findex_context", {"task": query, "budget_tokens": 8000, "format": "json"})
            if error or payload is None:
                raise RuntimeError(f"findex_context failed on {query!r}: {text[:300]}")
            files = dict.fromkeys(payload["ranked"] + [e["path"] for e in payload["evidence"]])
            rows.append({"seconds": seconds, "files": list(files), "intent": payload["intent"]})
    finally:
        server.close()
    return {"index_s": built, "rows": rows}


def run_semble(tree: Path, queries: list[str]) -> dict:
    env = dict(os.environ, SEMBLE_MODEL_NAME=str(MODELS / "blink-code-16M-int8"), HF_HUB_OFFLINE="1", PYTHONUTF8="1",
               SEMBLE_SPARSE_MODEL_NAME=str(MODELS / "shimmer"), SEMBLE_CACHE_LOCATION=str(HOME / "cache"))
    proc = subprocess.run([str(HOME / "venv" / "Scripts" / "python.exe"), "-c", SEMBLE, str(tree)], env=env,
                          input=json.dumps(queries), capture_output=True, text=True, encoding="utf-8", timeout=900)
    if proc.returncode:
        raise RuntimeError(proc.stderr[-800:])
    return json.loads(proc.stdout.splitlines()[-1])


def summarize(rows: list[dict], system: str) -> dict:
    def mean(items: list[dict], key: str) -> float:
        return sum(r[system][key] for r in items) / len(items)

    def group(field: str) -> dict:
        return {v: round(mean([r for r in rows if r[field] == v], "ndcg@10"), 4) for v in sorted({r[field] for r in rows})}

    keys = [k for k in ("ndcg@10", "chunk_ndcg@10", "hit@1", "recall@10") if k in rows[0][system]]
    repos = group("repo")
    return {"n": len(rows), **{k: round(mean(rows, k), 4) for k in keys},
            "ndcg@10_repo_mean": round(sum(repos.values()) / len(repos), 4),
            "latency_ms": percentiles([1000 * r[system]["seconds"] for r in rows]),
            "by_category": group("category"), "by_language": group("language"), "by_repo": repos}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--split", choices=("dev", "test", "all"), default="dev")
    parser.add_argument("--systems", default="findex,semble")
    parser.add_argument("--exe", type=Path, default=VALIDATION.parent / "target" / "release" / "findex.exe")
    parser.add_argument("--no-model", action="store_true", help="score Findex without its optional embedding model")
    parser.add_argument("--phrasing", choices=("original", "dev", "held-out"), default="original", help="see phrasing.py")
    parser.add_argument("--workers", type=int, default=8)
    parser.add_argument("--out", default=None)
    args = parser.parse_args()
    out = results_dir(args.out)
    if (out / "semble-bench.json").exists():
        raise ValueError("Preserve attempted measurements; select a new output directory")
    frozen = json.loads(SPLIT.read_text(encoding="utf-8"))
    names = set(frozen["dev"] + frozen["test"] if args.split == "all" else frozen[args.split])
    specs = [s for s in json.loads((SOURCE / "repos.json").read_text(encoding="utf-8")) if s["name"] in names]
    frozen_exe, digest = freeze_binary(args.exe)
    exe = HOME / "bin" / (digest[:12] + ("-lexical" if args.no_model else "-model")) / "findex.exe"
    exe.parent.mkdir(parents=True, exist_ok=True)
    if not exe.exists():
        shutil.copy2(frozen_exe, exe)
    if not args.no_model and not (exe.parent / "findex-model").exists():
        shutil.copytree(MODELS / "blink-code-16M-int8", exe.parent / "findex-model")
    systems = args.systems.split(",")
    templates = {"dev": phrasing.DEV, "held-out": phrasing.HELD_OUT}.get(args.phrasing)

    def asked(question: str) -> str:
        return phrasing.rewrite(question, templates) if templates else question

    def one(spec: dict) -> list[dict]:
        head = subprocess.run(["git", "-C", str(REPOS / spec["name"]), "rev-parse", "HEAD"], capture_output=True, text=True)
        if head.stdout.strip() != spec["revision"]:
            raise RuntimeError(f"{spec['name']} is not at its pinned revision")
        tasks = json.loads((SOURCE / "annotations" / f"{spec['name']}.json").read_text(encoding="utf-8"))
        tree, queries = tree_for(spec), [asked(t["query"]) for t in tasks]
        root = f"{spec['benchmark_root']}/" if spec.get("benchmark_root") else ""
        results = {}
        for system in systems:
            results[system] = run_semble(tree, queries) if system == "semble" else run_findex(
                exe, tree, HOME / "state" / exe.parent.name / spec["name"], queries)
        rows = []
        for i, task in enumerate(tasks):
            targets = [t if isinstance(t, dict) else {"path": t} for t in task["relevant"] + task.get("secondary", [])]
            row = {"repo": spec["name"], "language": spec["language"], "category": task["category"], "query": task["query"],
                   "targets": [t["path"] for t in targets]}
            for system in systems:
                got = results[system]["rows"][i]
                files = [root + p.replace("\\", "/") for p in got["files"]]
                row[system] = {**score(files, targets), "seconds": got["seconds"], "top": files[:10]}
                if "chunks" in got:
                    row[system]["chunk_ndcg@10"] = score([root + c[0].replace("\\", "/") for c in got["chunks"]], targets,
                                                         [(c[1], c[2]) for c in got["chunks"]])["ndcg@10"]
                if "intent" in got:
                    row[system]["intent"] = got["intent"]
            rows.append(row)
        print(f"[semble-bench] {spec['name']:18} " + " ".join(
            f"{s}={sum(r[s]['ndcg@10'] for r in rows) / len(rows):.3f}" for s in systems), file=sys.stderr, flush=True)
        for row in rows:
            row["index_s"] = {s: round(results[s]["index_s"], 3) for s in systems}
        return rows

    with ThreadPoolExecutor(args.workers) as pool:
        rows = [row for part in pool.map(one, specs) for row in part]
    summary = {s: summarize(rows, s) for s in systems}
    write_json(out / "semble-bench.json", {"status": "EXECUTED", "split": args.split, "phrasing": args.phrasing, "semble_commit": frozen["semble_commit"],
                                           "findex_sha256": digest, "findex_model": None if args.no_model else "minishlab/blink-code-16M-int8@fab6ed20",
                                           "split_sha256": sha256_file(SPLIT), "workers": args.workers,
                                           "latency_note": "measured with parallel workers; not a speed benchmark",
                                           "systems": summary, "per_query": rows})
    for name, values in summary.items():
        print(name, {k: v for k, v in values.items() if k not in ("by_repo", "latency_ms", "by_language")},
              "p50ms", round(values["latency_ms"]["p50"], 1))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
