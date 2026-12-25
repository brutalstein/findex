"""Localize real issue reports on SWE-Explore (arXiv 2606.07297): full issue text in, files and line ranges out.

Labels, regions and metrics are the benchmark's; issue texts come from the three SWE-bench sets it was built on.
None of that is stored in this repository (CC BY-NC-ND): only instance names and our scores are. Repositories are
split once, before any system was scored: every repository Findex was ever tuned on is `dev`, and so is valkey, a
fork of one of them. Ranking work may read `dev` only. Every system sees the same tree and the same text.
Usage: explore_bench.py freeze | fetch [--split S] | score --split S [--systems findex,semble] [--exe E] [--no-model]
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import io
import json
import math
import os
from pathlib import Path
import random
import shutil
import subprocess
import sys
import tarfile
import time

from common import VALIDATION, WORK, isolated_env, percentiles, write_json
from mcp_client import McpProcess
from semble_bench import HOME as SEMBLE_HOME, MODELS

HOME = WORK / "explore"
SPLIT = VALIDATION / "golden" / "explore_split.json"
SEEN = {"fmtlib/fmt", "psf/requests", "burntsushi/ripgrep", "axios/axios", "google/gson", "nlohmann/json",
        "redis/redis", "valkey-io/valkey"}
PER_REPO, REGIONS, LINES = 12, 5, 500
MAX_TASK_BYTES = 8000

SEMBLE = r"""
import json, sys, time
from pathlib import Path
from semble import SembleIndex
query = json.load(sys.stdin)
index = SembleIndex.from_path(Path(sys.argv[1]))
index.search(query, top_k=10)
started = time.perf_counter()
top = index.search(query, top_k=50)
seconds = time.perf_counter() - started
print(json.dumps({"seconds": seconds, "regions": [[r.chunk.file_path.replace("\\", "/"), r.chunk.start_line, r.chunk.end_line] for r in top]}))
"""


def digest(text: str) -> str:
    return hashlib.sha256(f"findex-explore-1:{text}".encode()).hexdigest()


def load() -> tuple[dict, dict]:
    issues = json.loads((HOME / "issues.json").read_text(encoding="utf-8"))
    bench = (json.loads(line) for line in (HOME / "bench.jsonl").read_text(encoding="utf-8").splitlines())
    return issues, {b["instance_id"]: b["ground_truth"] for b in bench if b["instance_id"] in issues}


def freeze() -> None:
    issues, truth = load()
    names: dict[str, list[str]] = {}
    for name, issue in issues.items():
        if truth[name]["main_files"]:
            names.setdefault(issue["repo"].lower(), []).append(name)
    unseen = sorted((r for r in names if r not in SEEN), key=digest)
    dev = SEEN | set(unseen[: len(names) // 2 - len(SEEN)])
    picked = {r: sorted(sorted(ids, key=digest)[:PER_REPO]) for r, ids in sorted(names.items())}
    split = {"rule": f"repositories by sha256('findex-explore-1:'+name), tuned-on ones forced to dev; at most {PER_REPO} issues each",
             "dataset": "SWE-Explore-Bench/SWE-Explore-Bench@bdb0ae45d7c337d9e1dc3ebfe2a0af6bc7c1fbd9",
             "dev": {r: i for r, i in picked.items() if r in dev}, "test": {r: i for r, i in picked.items() if r not in dev}}
    write_json(SPLIT, split)


def git(repo: str, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["git", "-C", str(HOME / "git" / repo.replace("/", "__")), *args], capture_output=True)


def fetch(split: str) -> None:
    issues, _ = load()

    def one(item: tuple[str, list[str]]) -> str:
        repo, ids = item
        store = HOME / "git" / repo.replace("/", "__")
        if not store.exists():
            store.mkdir(parents=True)
            subprocess.run(["git", "init", "-q", "--bare", str(store)], check=True)
        missing = [c for c in {issues[i]["base_commit"] for i in ids} if git(repo, "cat-file", "-e", c).returncode]
        if missing:
            done = git(repo, "fetch", "-q", "--depth", "1", "--no-tags", f"https://github.com/{repo}.git", *missing)
            if done.returncode:
                return f"FAILED {repo}: {done.stderr.decode(errors='replace')[-200:]}"
        return f"ok {repo} {len(ids)}"

    chosen = json.loads(SPLIT.read_text(encoding="utf-8"))[split]
    with ThreadPoolExecutor(6) as pool:
        for line in pool.map(one, chosen.items()):
            print(line, flush=True)


def materialize(repo: str, commit: str, tree: Path) -> None:
    shutil.rmtree(tree, ignore_errors=True)
    done = git(repo, "archive", commit)
    if done.returncode:
        raise RuntimeError(done.stderr.decode(errors="replace")[-300:])
    with tarfile.open(fileobj=io.BytesIO(done.stdout)) as tar:
        for member in tar:
            # Larger files are outside every system's index; names Windows cannot hold are skipped for all alike.
            if member.isfile() and member.size <= 1_000_000 and not set(member.name) & set('<>:"|?*'):
                target = tree / member.name
                if len(str(target)) < 250:
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_bytes(tar.extractfile(member).read())
    (tree / ".git").mkdir(exist_ok=True)


def task_text(issue: dict) -> str:
    return issue["problem_statement"].encode()[:MAX_TASK_BYTES].decode("utf-8", "ignore")


def run_findex(exe: Path, tree: Path, state: Path, text: str) -> dict:
    env = isolated_env(state)
    subprocess.run([str(exe), "index"], cwd=tree, env=env, capture_output=True, check=True, timeout=900)
    server = McpProcess(exe, tree, env)
    try:
        call = {"task": text, "budget_tokens": 8000, "format": "json"}
        server.call_tool("findex_context", call)
        payload, raw, seconds, error = server.call_tool("findex_context", call)
        if error or payload is None:
            raise RuntimeError(raw[:300])
    finally:
        server.close()
    regions = [[e["path"], e["line"], e["end_line"]] for e in payload["evidence"]]
    files = list(dict.fromkeys(payload["ranked"] + [r[0] for r in regions]))
    return {"seconds": seconds, "regions": regions, "files": files, "tokens": len(raw) // 4, "intent": payload["intent"]}


def run_semble(tree: Path, text: str) -> dict:
    env = dict(os.environ, SEMBLE_MODEL_NAME=str(MODELS / "blink-code-16M-int8"), HF_HUB_OFFLINE="1", PYTHONUTF8="1",
               SEMBLE_SPARSE_MODEL_NAME=str(MODELS / "shimmer"), SEMBLE_CACHE_LOCATION=str(tree.parent / "semble-cache"))
    done = subprocess.run([str(SEMBLE_HOME / "venv" / "Scripts" / "python.exe"), "-c", SEMBLE, str(tree)], env=env,
                          input=json.dumps(text), capture_output=True, text=True, encoding="utf-8", timeout=900)
    if done.returncode:
        raise RuntimeError(done.stderr[-500:])
    row = json.loads(done.stdout.splitlines()[-1])
    return {**row, "files": list(dict.fromkeys(r[0] for r in row["regions"]))}


def lines_of(regions: list, tree: Path) -> set:
    out = set()
    for region in regions:
        path, start, end = (region["path"], region["start"], region["end"]) if isinstance(region, dict) else region
        if end == -1 or start < 0:
            try:
                total = len((tree / path).read_bytes().splitlines())
            except OSError:
                continue
            end = total if end == -1 else end
            start = total + start + 1 if start < 0 else start
        out |= {(path, n) for n in range(max(1, start), end + 1)}
    return out


def score(result: dict, truth: dict, tree: Path) -> dict:
    """The benchmark's metrics on the first five regions, and the ranks of the files the fix changed."""
    regions = result["regions"][:REGIONS]
    core_regions = truth["read_core_regions"]
    core = lines_of(core_regions, tree)
    allowed = core | lines_of([r for rs in truth["read_optional_regions_map"].values() for r in rs], tree)
    each = [lines_of([r], tree) for r in regions]
    shown = set().union(*each) if each else set()
    # Gain of a region: core lines it adds, in rank order, within the line budget.
    used, gain, known = 0, 0.0, set()
    for i, lines in enumerate(each):
        if used + len(lines) > LINES:
            break
        used += len(lines)
        gain += len((lines & core) - known) / math.log2(i + 2)
        known |= lines
    ranks = [result["files"].index(f) + 1 if f in result["files"] else None for f in truth["main_files"]]
    core_files = set(truth["read_core_files"])
    first = next((i for i, lines in enumerate(each) if lines & core), None)
    found = [r for r in ranks if r]
    return {**{f"hit@{k}": float(any(r <= k for r in found)) for k in (1, 3, 5, 10)},
            "all@5": float(all(r and r <= 5 for r in ranks)), "all@10": float(all(r and r <= 10 for r in ranks)),
            "mrr": 1 / min(found) if found else 0.0,
            "hit_file": len({r[0] for r in regions} & core_files) / len(core_files) if core_files else 0.0,
            "hit_region": sum(bool(lines_of([r], tree) & shown) for r in core_regions) / max(1, len(core_regions)),
            "precision": len(shown & core) / len(shown) if shown else 0.0,
            "recall": len(shown & core) / len(core) if core else 0.0,
            "context_efficiency": len(shown & allowed) / len(shown) if shown else 0.0,
            "first_useful_hit": 1 - first / len(regions) if first is not None else 0.0, "gain": gain,
            "lines": len(shown)}


def compare(rows: list[dict], a: str, b: str, key: str) -> dict:
    """Difference a - b with a repository-clustered bootstrap interval."""
    repos: dict[str, list[float]] = {}
    for row in rows:
        repos.setdefault(row["repo"], []).append(row[a][key] - row[b][key])
    groups, rng = list(repos.values()), random.Random(20261225)
    means = []
    for _ in range(5000):
        drawn = [d for g in rng.choices(groups, k=len(groups)) for d in g]
        means.append(sum(drawn) / len(drawn))
    means.sort()
    flat = [d for g in groups for d in g]
    return {"difference": round(sum(flat) / len(flat), 4), "ci95": [round(means[125], 4), round(means[4874], 4)]}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("freeze", "fetch", "score"))
    parser.add_argument("--split", choices=("dev", "test"), default="dev")
    parser.add_argument("--systems", default="findex")
    parser.add_argument("--exe", action="append", type=Path, help="NAME is the file stem; may repeat")
    parser.add_argument("--no-model", action="store_true")
    parser.add_argument("--workers", type=int, default=6)
    parser.add_argument("--out", type=Path, default=None)
    args = parser.parse_args()
    if args.command == "freeze":
        freeze()
        return 0
    if args.command == "fetch":
        fetch(args.split)
        return 0
    issues, truth = load()
    chosen = json.loads(SPLIT.read_text(encoding="utf-8"))[args.split]
    base = HOME / "run" / f"{os.getpid()}"
    systems: dict[str, Path | None] = {}
    for exe in args.exe or [VALIDATION.parent / "target" / "release" / "findex.exe"]:
        for model in ([False] if args.no_model else [False, True]):
            name = f"{exe.stem}{'+model' if model else ''}"
            folder = base / "bin" / name
            folder.mkdir(parents=True)
            shutil.copy2(exe, folder / "findex.exe")
            if model:
                shutil.copytree(MODELS / "blink-code-16M-int8", folder / "findex-model")
            systems[name] = folder / "findex.exe"
    if "semble" in args.systems:
        systems["semble"] = None

    def one(job: tuple[str, str]) -> dict:
        repo, name = job
        place = base / digest(name)[:12]
        tree = place / "t"
        row = {"id": name, "repo": repo}
        try:
            materialize(repo, issues[name]["base_commit"], tree)
            text = task_text(issues[name])
            for system, exe in systems.items():
                result = run_semble(tree, text) if exe is None else run_findex(exe, tree, place / system, text)
                row[system] = {**score(result, truth[name], tree), "ms": 1000 * result["seconds"],
                               **{k: result[k] for k in ("tokens", "intent") if k in result}}
        except Exception as error:  # noqa: BLE001 - counted, never dropped silently
            row["error"] = f"{type(error).__name__}: {error}"[:300]
        finally:
            shutil.rmtree(place, ignore_errors=True)
        return row

    started = time.time()
    try:
        with ThreadPoolExecutor(args.workers) as pool:
            every = list(pool.map(one, [(r, i) for r, ids in chosen.items() for i in ids]))
    finally:
        shutil.rmtree(base, ignore_errors=True)
    rows = [r for r in every if "error" not in r]
    keys = [k for k, v in rows[0][next(iter(systems))].items() if isinstance(v, float) and k != "ms"]
    summary = {s: {"n": len(rows), **{k: round(sum(r[s][k] for r in rows) / len(rows), 4) for k in keys},
                   "latency_ms": percentiles([r[s]["ms"] for r in rows])} for s in systems}
    report = {"split": args.split, "issues": len(every), "failed": [r for r in every if "error" in r], "summary": summary,
              "seconds": round(time.time() - started)}
    names = list(systems)
    reference = "semble" if "semble" in systems else names[0]
    report["against_" + reference] = {s: {k: compare(rows, s, reference, k) for k in ("hit@1", "hit@5", "hit_file", "precision", "context_efficiency")}
                                      for s in names if s != reference}
    print(json.dumps({k: v for k, v in report.items()}, indent=1))
    if args.out:
        args.out.mkdir(parents=True)
        write_json(args.out / "explore-bench.json", {**report, "rows": rows})
    return 0


if __name__ == "__main__":
    sys.exit(main())
