"""Time and memory of findex_investigate over MCP: first question, the same session warm, after an edit, several sessions at once.

Usage: python hops_perf.py --exe FILE --tree PROJECT --tasks known-ends.jsonl [--words words.jsonl] --repo OWNER/NAME --out FILE   (Linux; reads /proc)
The project is copied; the copy is edited, never the original.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from mcp_client import McpProcess  # noqa: E402


def peak(server: McpProcess) -> float:
    rows = Path(f"/proc/{server.proc.pid}/status").read_text().split("\n")
    return round(int(next(r for r in rows if r.startswith("VmHWM")).split()[1]) / 1024, 1)


def percentiles(values: list) -> dict:
    values = sorted(values)
    return {p: round(values[min(len(values) - 1, int(len(values) * q))], 1) for p, q in (("p50", 0.5), ("p95", 0.95), ("p99", 0.99), ("max", 1))} | {"n": len(values)}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("exe", "tree", "tasks", "words", "out"):
        parser.add_argument(f"--{name}", type=Path, required=name != "words")
    parser.add_argument("--repo", required=True)
    args = parser.parse_args()
    exe = args.exe.resolve()
    read = lambda file: [t for t in map(json.loads, file.read_text(encoding="utf-8").splitlines()) if t["repo"] == args.repo]  # noqa: E731
    known = [{"from": f"{t['from'][0]}:{t['from'][1]}", "to": f"{t['to'][0]}:{t['to'][1]}"} for t in read(args.tasks)]
    words = [{"question": t["question"], "budget_tokens": 2000} for t in (read(args.words) if args.words else [])]
    # Worst cases: one far end that nothing leads to, and names that many definitions have.
    out = {"repo": args.repo}
    with tempfile.TemporaryDirectory() as folder:
        tree, state = Path(folder) / "tree", Path(folder) / "state"
        shutil.copytree(args.tree, tree, ignore=shutil.ignore_patterns(".git"))
        state.mkdir()
        env = {**os.environ, "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state)}

        def ask(server: McpProcess, arguments: dict) -> float:
            began = time.perf_counter()
            reply = server.request("tools/call", {"name": "findex_investigate", "arguments": arguments})[0]
            assert not reply["result"].get("isError"), reply
            return 1000 * (time.perf_counter() - began)

        began = time.perf_counter()
        subprocess.run([str(exe), "index"], cwd=tree, env=env, check=True, capture_output=True)
        out["index_s"] = round(time.perf_counter() - began, 2)
        out["index_mb"] = round(sum(f.stat().st_size for f in state.rglob("*") if f.is_file()) / 1e6, 1)
        out["files"] = sum(1 for f in tree.rglob("*") if f.is_file())
        cold = []
        for arguments in (known + words)[:12]:
            server = McpProcess(exe, tree, env)
            cold.append(ask(server, arguments))
            server.proc.stdin.close()
            server.proc.wait(20)
        out["first_question_ms"] = percentiles(cold)
        server = McpProcess(exe, tree, env)
        for arguments in known + words:
            ask(server, arguments)
        out["warm_known_ms"] = percentiles([ask(server, a) for _ in range(3) for a in known])
        if words:
            out["warm_words_ms"] = percentiles([ask(server, a) for _ in range(3) for a in words])
        edited = []
        for index, arguments in enumerate(known[:10]):
            file = tree / arguments["from"].rsplit(":", 1)[0]
            with file.open("a", encoding="utf-8") as handle:
                handle.write("\n" if index % 2 else "\n\n")
            edited.append(ask(server, arguments))
        out["after_an_edit_ms"] = percentiles(edited)
        out["peak_mb"] = peak(server)
        # A long session: does memory keep growing?
        for index in range(400):
            ask(server, known[index % len(known)])
        out["peak_mb_after_400_more"] = peak(server)
        server.proc.stdin.close()
        server.proc.wait(20)
        servers, times = [McpProcess(exe, tree, env) for _ in range(4)], []
        threads = [threading.Thread(target=lambda s=s: times.extend(ask(s, a) for a in known)) for s in servers]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        out["four_sessions_ms"] = percentiles(times)
        for s in servers:
            s.proc.stdin.close()
            s.proc.wait(20)
    rows = json.loads(args.out.read_text()) if args.out.exists() else []
    args.out.write_text(json.dumps([r for r in rows if r["repo"] != args.repo] + [out], indent=1) + "\n")
    print(json.dumps(out))


if __name__ == "__main__":
    main()
