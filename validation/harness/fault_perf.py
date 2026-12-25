#!/usr/bin/env python3
"""Time, memory and size of answers to whole reports, for one or two Findex builds, one process at a time.

    python validation/harness/fault_perf.py --home DIR --split dev --new PATH --old PATH [--every 6] [--out FILE]

cold: a new process of the command line. warm: the second of two different reports to one MCP server that is already running.
index: a full index of the snapshot into an empty folder. Run it on an idle machine.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

from fault_corpus import key, load, rank

# A small process between, because a child's peak never falls below its parent's at the fork.
PEAK = "import resource,subprocess,sys;p=subprocess.run(sys.argv[2:],stdin=0,stdout=subprocess.DEVNULL);open(sys.argv[1],'w').write(str(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss));sys.exit(p.returncode)"


def run(command: list, tree: Path, state: Path, text: str = "") -> tuple[float, float, bytes]:
    """Milliseconds, peak MiB, output."""
    env = {"PATH": os.environ["PATH"], "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state), "HOME": str(state)}
    started = time.perf_counter()
    done = subprocess.run(command, cwd=tree, env=env, input=text.encode(), check=True, capture_output=True)
    took = 1000 * (time.perf_counter() - started)
    peak = state / "peak"
    subprocess.run([sys.executable, "-S", "-c", PEAK, str(peak), *command], cwd=tree, env=env, input=text.encode(), check=True)
    return took, int(peak.read_text()) / 1024, done.stdout


def served(exe: str, tree: Path, state: Path, reports: list[str]) -> list[tuple[float, int]]:
    """Milliseconds and used tokens of each answer over MCP."""
    env = {"PATH": os.environ["PATH"], "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state), "HOME": str(state)}
    server = subprocess.Popen([exe, "mcp"], cwd=tree, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    out = []
    for number, report in enumerate(reports, 1):
        call = {"jsonrpc": "2.0", "id": number, "method": "tools/call", "params": {"name": "findex_context", "arguments": {"task": report, "budget_tokens": 2000, "format": "json"}}}
        started = time.perf_counter()
        server.stdin.write((json.dumps(call) + "\n").encode())
        server.stdin.flush()
        line = server.stdout.readline()
        took = 1000 * (time.perf_counter() - started)
        out.append((took, json.loads(json.loads(line)["result"]["content"][0]["text"])["used_tokens"]))
    server.stdin.close()
    server.wait(timeout=20)
    return out


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", default="dev")
    parser.add_argument("--new", required=True)
    parser.add_argument("--old")
    parser.add_argument("--every", type=int, default=6)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    home, rows = args.home.resolve(), sorted(load(args.home.resolve(), args.split), key=lambda r: rank(r["id"]))[::args.every]
    found: dict[str, dict[str, list]] = {}
    for row in rows:
        tree = home / "trees" / args.split / key(row["id"])
        # The task limit of the server; reports are cut the same way for every number here.
        report = row["issue"].encode()[:8000].decode(errors="ignore").replace("\r", "").strip()
        for name, exe in (("new", args.new), ("old", args.old)):
            if not exe:
                continue
            exe, state = str(Path(exe).resolve()), home / "state" / "perf" / key(row["id"])
            shutil.rmtree(state, ignore_errors=True)
            state.mkdir(parents=True)
            got = found.setdefault(name, {})
            add = lambda what, *numbers: [got.setdefault(f"{what} {unit}", []).append(n) for unit, n in numbers]
            env = {"PATH": os.environ["PATH"], "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state), "HOME": str(state)}
            started = time.perf_counter()
            subprocess.run([exe, "index"], cwd=tree, env=env, check=True, capture_output=True)
            add("index", ("ms", 1000 * (time.perf_counter() - started)))
            add("index", ("MB on disk", sum(p.stat().st_size for p in state.rglob("*") if p.is_file()) / 1e6))
            took, peak, _ = run([exe, "context", "--budget", "2000", "--json", report], tree, state)
            add("context, cold", ("ms", took), ("peak MiB", peak))
            if name == "new":
                took, peak, _ = run([exe, "locate", "-"], tree, state, report)
                add("locate, cold", ("ms", took), ("peak MiB", peak))
            answers = served(exe, tree, state, ["The settings page shows an error after an update. " * 9, report])
            add("context, warm", ("ms", answers[1][0]), ("tokens", answers[1][1]))
            shutil.rmtree(state, ignore_errors=True)
    out = {}
    for name, got in found.items():
        for what, values in got.items():
            values.sort()
            at = lambda q: round(values[min(len(values) - 1, int(q * len(values)))], 1)
            out[f"{name}: {what}"] = {"p50": at(0.5), "p95": at(0.95), "p99": at(0.99), "max": round(values[-1], 1)}
            print(f"{name}: {what:28}", out[f"{name}: {what}"])
    if args.out:
        args.out.write_text(json.dumps({"reports": len(rows), "measured": out}, indent=1))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
