"""`findex look` against real GitHub repositories, in a throwaway state directory.

Uses the network, so it is never part of the offline runs or CI. Default repositories: a small one for every
sub-command, then any named with --also, timed only.
Usage: look_smoke.py [--exe PATH] [--also owner/name ...] [--out DIR]
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

from common import VALIDATION, write_json
from mcp_client import McpProcess

SMALL = "sharkdp/hexyl"
DEAD = "http://127.0.0.1:9"  # a proxy nothing listens on


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=VALIDATION.parent / "target" / "release" / "findex.exe")
    parser.add_argument("--also", nargs="*", default=[])
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    state = Path(tempfile.mkdtemp(prefix="findex-look-"))
    env = dict(os.environ, LOCALAPPDATA=str(state))
    env.pop("FINDEX_STATE_DIR", None)
    exe = str(args.exe.resolve())
    checks: dict[str, bool] = {}
    times: dict[str, dict] = {}

    def look(*rest: str, offline: bool = False) -> tuple[int, str, float]:
        extra = {"HTTPS_PROXY": DEAD, "HTTP_PROXY": DEAD, "ALL_PROXY": DEAD} if offline else {}
        started = time.perf_counter()
        done = subprocess.run([exe, "look", *rest], env={**env, **extra}, cwd=state, capture_output=True, text=True,
                              encoding="utf-8", timeout=1800)
        return done.returncode, done.stdout + done.stderr, round(time.perf_counter() - started, 2)

    def indexes() -> int:
        return len([f for f in (state / "Findex" / "indexes").glob("*") if f.is_dir()])

    copy = state / "Findex" / "repos" / Path(SMALL)
    try:
        for name in ("one-word", "../../x", "https://example.com/a/b", "--upload-pack=x"):
            checks[f"refuses {name}"] = look(name, offline=True)[0] != 0 and not copy.parent.parent.exists()
        code, text, seconds = look(f"https://github.com/{SMALL}")
        times[SMALL] = {"first": seconds}
        checks["saves a copy, an index and a map"] = code == 0 and copy.is_dir() and "## Definitions used most" in text
        code, text, seconds = look(SMALL, offline=True)
        times[SMALL]["again, offline"] = seconds
        checks["shows the map again without the network"] = code == 0 and "# sharkdp/hexyl" in text
        code, text, _ = look(SMALL, "where is the border style chosen", offline=True)
        checks["answers without the network"] = code == 0 and "src/lib.rs" in text
        checks["lists it"] = SMALL in look(offline=True)[1]
        checks["another branch is refused"] = look(f"https://github.com/{SMALL}/tree/other", offline=True)[0] != 0

        server = McpProcess(args.exe.resolve(), state, env)
        try:
            tools = server.request("tools/list")[0]["result"]["tools"]
            context = next(t for t in tools if t["name"] == "findex_context")
            checks["the server offers it"] = context["inputSchema"]["properties"]["repo"]["enum"] == [SMALL]
            call = {"task": "where is the border style chosen", "repo": SMALL, "format": "json"}
            payload, raw, _, error = server.call_tool("findex_context", call)
            checks["the server answers from it"] = not error and "src/lib.rs" in raw
            _, raw, _, error = server.call_tool("findex_context", {**call, "repo": "a/b"})
            checks["the server never fetches"] = bool(error) and "findex look a/b" in raw
            code, _, _ = look("--remove", SMALL, offline=True)
            checks["a copy in use is kept whole"] = code != 0 and copy.is_dir() and look(SMALL, offline=True)[0] == 0
        finally:
            server.close()

        (copy / "mine.txt").write_text("work", encoding="utf-8")
        checks["local work stops an update"] = look("--update", SMALL)[0] != 0
        checks["local work stops a removal"] = look("--remove", SMALL)[0] != 0 and (copy / "mine.txt").exists()
        (copy / "mine.txt").unlink()
        checks["one copy has one index"] = indexes() == 1
        checks["updates"] = look("--update", SMALL)[0] == 0
        checks["the list shows version and size"] = "master" in look()[1] and " MB " in look()[1]
        checks["removes copy, map and index"] = look("--remove", SMALL)[0] == 0 and not copy.exists() and indexes() == 0
        commit = "7a9234c182b19070f8707468c572b5a0e6e704d4"  # v0.14.0
        for ref in ("v0.14.0", commit):
            code, text, _ = look(SMALL, "--ref", ref)
            checks[f"saves {ref[:7]}"] = code == 0 and f"version `{ref}`" in text
            checks[f"{ref[:7]} is not updated"] = look("--update", SMALL)[0] != 0
            checks[f"{ref[:7]} answers"] = "src/lib.rs" in look(SMALL, "--ref", ref, "border style", offline=True)[1]
            checks[f"{ref[:7]} is removed"] = look("--remove", SMALL)[0] == 0 and indexes() == 0
        checks["an unknown ref leaves nothing"] = look(SMALL, "--ref", "no-such-ref")[0] != 0 and not copy.exists()
        for name in args.also:
            code, text, seconds = look(name)
            again = look(name, offline=True)[2]
            question = look(name, "where are errors reported to the user", offline=True)[2]
            index = sum(f.stat().st_size for f in (state / "Findex" / "indexes").rglob("*") if f.is_file())
            times[name] = {"first": seconds, "again, offline": again, "one question": question, "index_mb": round(index / 1e6),
                           "size": next((row for row in text.splitlines() if row.startswith("- Size:")), None),
                           "map_bytes": len(text)}
            checks[f"{name} is saved and removed"] = code == 0 and look("--remove", name)[0] == 0
    finally:
        # Git marks its objects read-only.
        def writable(remove, path, _):
            os.chmod(path, 0o700)
            remove(path)
        shutil.rmtree(state, onerror=writable)
    report = {"checks": checks, "passed": sum(checks.values()), "of": len(checks), "seconds": times}
    for name, good in checks.items():
        print("ok  " if good else "FAIL", name)
    print(times)
    if args.out:
        args.out.mkdir(parents=True, exist_ok=True)
        write_json(args.out / "look-smoke.json", report)
    return 0 if all(checks.values()) else 1


if __name__ == "__main__":
    sys.exit(main())
