"""What the relationship tools cost: index time, memory and size, one-file updates, and "who calls this" over MCP.

Every tool gets its own fresh copy of the same tree and the same questions: functions the compiler saw called by name. Times
are of the machine this runs on; run nothing else beside it. `first_ms` is the first question to a new server, `ms` the others
asked for the first time, `repeated_ms` the same ones again. Tokens are UTF-8 bytes of the answer divided by four for all
tools. `shown` is the share of calling files (compiler) that the answer names, so that a short answer that leaves callers
out, or an error, is not taken for a cheap one.

Usage: python relations_perf.py --home DIR --repo owner/name [...] --tool findex=EXE --tool codegraph=EXE [...] --out FILE
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import random
import shutil
import statistics
import subprocess
import sys
import time

import psutil

sys.path.insert(0, str(Path(__file__).resolve().parent))
from mcp_client import McpProcess  # noqa: E402
from relations_bench import Truth, clean_tree, key, named_targets  # noqa: E402

QUESTIONS, EDITS = 80, 5


def resident(process: int, exe: str) -> int:
    """Memory of a process, its children and, where the tool leaves the work to a daemon, that daemon."""
    mine = psutil.Process(process)
    all_ = {p.pid: p for p in (mine, *mine.children(recursive=True))}
    if "codebase-memory" in exe:
        for other in psutil.process_iter(["exe"]):
            if other.info["exe"] == exe:
                all_[other.pid] = other
    total = 0
    for one in all_.values():
        try:
            total += one.memory_info().rss
        except psutil.Error:
            pass
    return total


def run(argv: list, cwd: Path, env: dict) -> dict:
    """Wall time and the highest sum of resident memory over the process and its children."""
    began = time.perf_counter()
    process = subprocess.Popen([str(a) for a in argv], cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    peak = 0
    import threading
    lines: list = []
    reader = threading.Thread(target=lambda: lines.append(process.stdout.read()))
    reader.start()
    while process.poll() is None:
        try:
            peak = max(peak, resident(process.pid, str(argv[0])))
        except psutil.Error:
            pass
        time.sleep(0.02)
    reader.join()
    if process.returncode:
        raise RuntimeError(f"{argv[0]}: exit {process.returncode}: {lines[0][-400:]!r}")
    return {"seconds": round(time.perf_counter() - began, 3), "peak_mb": round(peak / 2**20, 1)}


class Server(McpProcess):
    def _read(self, timeout: float) -> dict | None:
        while (message := super()._read(timeout)) is not None and "id" not in message:
            pass  # a notification
        return message


class Tool:
    def __init__(self, exe: Path, tree: Path, state: Path):
        self.exe, self.tree, self.state = exe, tree, state
        self.env = {**os.environ, "HOME": str(state), "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state),
                    "KIT_CONFIG_DIR": str(state), "KIT_DATA_DIR": str(state), "DO_NOT_TRACK": "1"}

    index, serve, again = [], ["mcp"], None

    def size(self) -> int:
        roots = [self.state, self.tree / ".repowise"]
        return sum(p.stat().st_size for root in roots if root.exists() for p in root.rglob("*") if p.is_file())


class Findex(Tool):
    index = ["index"]

    def question(self, path, line, name):
        return "findex_trace", {"symbol": f"{path}:{line}", "relationship": "callers"}


class Before(Findex):
    def question(self, path, line, name):
        return "findex_context", {"task": f"callers of `{name}`"}


class Codegraph(Tool):
    index = ["index", "."]

    def question(self, path, line, name):
        return "codegraph_callers", {"symbol": f"{path}:{line}", "depth": 1}


def dotted(path: str) -> str:
    """`src/click/core.py` as Codebase Memory writes it, `src.click.core`."""
    return path.rsplit(".", 1)[0].replace("/", ".").removesuffix(".__init__")


class Memory(Tool):
    index, serve = ["cli", "index_repository", "--repo-path", "."], []

    def question(self, path, line, name):
        if not hasattr(self, "project"):
            files = [p for p in self.state.rglob("*.db") if p.name not in ("_config.db", "activity.db")]
            self.project = max(files, key=lambda p: p.stat().st_size).stem
        return "trace_path", {"function_name": f"{self.project}.{dotted(path)}.{name}", "project": self.project, "direction": "inbound", "depth": 1}


class Repowise(Tool):
    index = ["init", ".", "--mode", "fast", "--no-prose", "--no-editor-setup", "--no-claude-md", "--no-agents", "--no-codex",
             "--no-distill-hook", "--no-hook", "--no-save-key", "--no-workspace", "--embedder", "mock", "-y"]
    again, serve = ["update", "."], ["mcp", "."]

    def question(self, path, line, name):
        return "get_context", {"targets": [f"{path}::{name}"], "include": ["callers"]}


TOOLS = {"findex": Findex, "before": Before, "codegraph": Codegraph, "cbm": Memory, "repowise": Repowise}


def questions(home: Path, name: str) -> list[tuple]:
    truth = Truth(home / "truth" / (key(name) + ".json"))
    tree = home / "repos" / key(name)
    named_targets(truth, {f: (tree / f).read_bytes().split(b"\n") for f in truth.files})
    called: dict = {}
    for file, answers in truth.files.items():
        for site in answers["sites"]:
            for target in site["targets"]:
                if target[3] == "function" and target[4] == site["name"] and site["kind"] != "reference":
                    called.setdefault((target[0], target[1], target[4]), set()).add(file)
    asked = random.Random(20261225).sample(sorted(called), min(QUESTIONS, len(called)))
    return [(*q, called[q]) for q in asked]


def at(ordered: list, share: float) -> float:
    return ordered[min(len(ordered) - 1, int(share * len(ordered)))]


def measure(tool: Tool, asked: list[tuple]) -> dict:
    out: dict = {"cold": run([tool.exe, *tool.index], tool.tree, tool.env), "index_mb": round(tool.size() / 2**20, 2)}
    edited, times = tool.tree / asked[0][0], []
    for number in range(EDITS):
        comment = "#" if edited.suffix.startswith(".py") else "//"
        with edited.open("a", encoding="utf-8") as file:
            file.write(f"\n{comment} edit {number}\n")
        times.append(run([tool.exe, *(tool.again or tool.index)], tool.tree, tool.env)["seconds"])
    out["one_file_s"] = round(statistics.median(times), 3)
    server = Server(tool.exe, tool.tree, tool.env, server_args=tool.serve)
    try:
        spent, tokens, shown = [], [], []
        for turn in range(2):
            for path, line, name, files in asked:
                call, arguments = tool.question(path, line, name)
                _, text, seconds, failed = server.call_tool(call, arguments)
                if turn == 0 and not spent:
                    out["first_ms"] = round(1000 * seconds, 1)
                spent.append(1000 * seconds)
                if turn == 0:
                    text = text or ""
                    tokens.append(len(text.encode()) / 4)
                    shown.append(0.0 if failed else sum(f in text or dotted(f) in text for f in files) / len(files))
        second = sorted(spent[len(asked):])
        fresh = sorted(spent[1:len(asked)])
        out |= {"ms": {str(p): round(at(fresh, p / 100), 1) for p in (50, 95, 99)}, "repeated_ms": {str(p): round(at(second, p / 100), 1) for p in (50, 95, 99)}, "server_mb": round(resident(server.proc.pid, str(tool.exe)) / 2**20, 1),
                "tokens_mean": round(statistics.mean(tokens)), "tokens_p95": round(at(sorted(tokens), 0.95)), "shown": round(statistics.mean(shown), 3), "questions": len(asked)}
    finally:
        server.close()
    return out


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--repo", action="append", required=True)
    parser.add_argument("--tool", action="append", required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    home, results = args.home.resolve(), {}
    for name in args.repo:
        asked = questions(home, name)
        for label, exe in (item.split("=", 1) for item in args.tool):
            work = home / "perf" / label / key(name)
            shutil.rmtree(work, ignore_errors=True)
            (work / "state").mkdir(parents=True)
            shutil.copytree(clean_tree(home, name), work / "tree")
            try:
                got = measure(TOOLS[label](Path(exe).absolute(), work / "tree", work / "state"), asked)
            except Exception as error:  # noqa: BLE001 - reported, never dropped
                got = {"failed": repr(error)[:600]}
            shutil.rmtree(work, ignore_errors=True)
            results.setdefault(name, {})[label] = got
            print(name, label, json.dumps(got), flush=True)
            args.out.write_text(json.dumps(results, indent=1) + "\n", encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
