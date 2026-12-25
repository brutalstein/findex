"""What an answer costs, and whether two builds rank the same files: one worker, builds alternating question by question.

No relevance label is read. For every benchmark question it compares `ranked` and the order of the files shown,
and records latency; per repository it records indexing time, index size and the server's peak memory (Linux only).
Usage: python region_cost.py --semble CHECKOUT --home DIR --split dev|test|all --exe OLD=PATH --exe NEW=PATH --out FILE
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import statistics
import subprocess
import sys
import tempfile
import time

from common import isolated_env, percentiles, sha256_file, write_json
from mcp_client import McpProcess
from token_budget import BUDGETS, SPLIT, tree_for


def peak_mib(server: McpProcess) -> float | None:
    status = Path(f"/proc/{server.proc.pid}/status")
    found = re.search(r"VmHWM:\s+(\d+)", status.read_text()) if status.exists() else None
    return int(found[1]) / 1024 if found else None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--semble", type=Path, required=True)
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", choices=("dev", "test", "all"), default="dev")
    parser.add_argument("--exe", action="append", required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    sys.path.insert(0, str(args.semble.resolve()))
    from benchmarks.data import load_repo_specs, load_tasks
    systems = {name: Path(path).resolve() for name, path in (e.split("=", 1) for e in args.exe)}
    old, new = systems
    frozen, specs = json.loads(SPLIT.read_text(encoding="utf-8")), load_repo_specs()
    names = [n for part in (("dev", "test") if args.split == "all" else (args.split,)) for n in frozen[part]]
    ms = {s: {b: [] for b in BUDGETS} for s in systems}
    repos, asked, ranked, order = [], 0, [], []
    for number, name in enumerate(names):
        spec, row = specs[name], {"repo": name}
        tree, servers = tree_for(args.home, spec), {}
        with tempfile.TemporaryDirectory(dir=args.home) as state:
            # The build that indexes first alternates, so neither always gets the warm file cache.
            for system in sorted(systems, reverse=number % 2 == 1):
                env = isolated_env(Path(state) / system)
                started = time.perf_counter()
                subprocess.run([str(systems[system]), "index"], cwd=tree, env=env, capture_output=True, check=True)
                row[system] = {"index_s": time.perf_counter() - started, "index_mib": sum(
                    f.stat().st_size for f in (Path(state) / system).rglob("index.sqlite3")) / 2**20}
                servers[system] = McpProcess(systems[system], tree, env)
                servers[system].call_tool("findex_context", {"task": "where is the entry point", "budget_tokens": 500})
            for task in load_tasks({name: spec}):
                asked, answers = asked + 1, {}
                for budget in BUDGETS:
                    for system in sorted(systems, reverse=asked % 2 == 1):
                        call = {"task": task.query, "budget_tokens": budget, "format": "json"}
                        answers[system], raw, seconds, error = servers[system].call_tool("findex_context", call)
                        if error or answers[system] is None:
                            raise RuntimeError(raw[:300])
                        ms[system][budget].append(1000 * seconds)
                if answers[old]["ranked"] != answers[new]["ranked"]:
                    ranked.append({"repo": name, "query": task.query, "intent": answers[new]["intent"]})
                seen = {s: list(dict.fromkeys(e["path"] for e in a["evidence"])) for s, a in answers.items()}
                both = set(seen[old]) & set(seen[new])
                if [p for p in seen[old] if p in both] != [p for p in seen[new] if p in both]:
                    order.append({"repo": name, "query": task.query, "intent": answers[new]["intent"]})
            for system, server in servers.items():
                row[system]["peak_mib"] = peak_mib(server)
                server.close()
        repos.append(row)
    summary = {s: {"ms": {str(b): percentiles(v) for b, v in ms[s].items()},
                   "index_s": round(sum(r[s]["index_s"] for r in repos), 2), "index_mib": round(sum(r[s]["index_mib"] for r in repos), 1),
                   "peak_mib": {"median": statistics.median(r[s]["peak_mib"] or 0 for r in repos), "max": max(r[s]["peak_mib"] or 0 for r in repos)}}
               for s in systems}
    write_json(args.out, {"split": args.split, "questions": asked, "sha256": {s: sha256_file(p) for s, p in systems.items()},
                          "ranked_differs": ranked, "file_order_differs_at_4000": order, "summary": summary, "repos": repos})
    for system, got in summary.items():
        print(system, {b: (round(v["p50"], 1), round(v["p95"], 1)) for b, v in got["ms"].items()}, {k: v for k, v in got.items() if k != "ms"})
    print("questions", asked, "ranked differs", len(ranked), "order differs", len(order))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
