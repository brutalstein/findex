"""Makes a SCIP index of a Python project from `ty server`, to measure what imported compiler evidence adds.

The answers that grade Findex come from pyright. Importing pyright's own (scip-python) would grade a compiler by itself, so the
imported ones come from another checker with its own code base. Every name that is called or used as a decorator is looked up by
`textDocument/definition`; what it finds inside the project is written as SCIP occurrences for `findex graph-import-scip`.

Usage: python relations_assist.py --home DIR --split dev|holdout --ty EXE [--workers N]
"""
from __future__ import annotations

import argparse
import ast
from concurrent.futures import ProcessPoolExecutor
import json
from pathlib import Path
import subprocess
import sys
import time
from urllib.parse import unquote, urlparse

sys.path.insert(0, str(Path(__file__).resolve().parent))
from relations_bench import key, repositories  # noqa: E402


class Server:
    def __init__(self, exe: Path, root: Path):
        self.process = subprocess.Popen([str(exe), "server"], cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.number = 0
        python = Path(f"{root}.venv")
        settings = {"configuration": {"environment": {"python": str(python)}}} if python.exists() else {}
        self.settings = settings
        started = self.ask("initialize", {"processId": None, "rootUri": root.as_uri(), "workspaceFolders": [{"uri": root.as_uri(), "name": "x"}],
                                          "initializationOptions": settings, "capabilities": {"general": {"positionEncodings": ["utf-8"]}, "workspace": {"configuration": True},
                                                                                               "textDocument": {"definition": {"linkSupport": True}}}})
        assert started["capabilities"].get("positionEncoding") == "utf-8", started
        self.tell("initialized", {})

    def write(self, message: dict) -> None:
        data = json.dumps({"jsonrpc": "2.0", **message}).encode()
        self.process.stdin.write(b"Content-Length: %d\r\n\r\n%s" % (len(data), data))
        self.process.stdin.flush()

    def tell(self, method: str, params: dict) -> None:
        self.write({"method": method, "params": params})

    def read(self) -> dict:
        size = 0
        while (line := self.process.stdout.readline()) != b"\r\n":
            if not line:
                raise RuntimeError("the server stopped")
            if line.lower().startswith(b"content-length:"):
                size = int(line.split(b":")[1])
        return json.loads(self.process.stdout.read(size))

    def ask(self, method: str, params: dict):
        self.number += 1
        self.write({"id": self.number, "method": method, "params": params})
        while True:
            message = self.read()
            if "method" in message and "id" in message:
                items = message["params"].get("items", []) if message["method"] == "workspace/configuration" else None
                self.write({"id": message["id"], "result": None if items is None else [self.settings for _ in items]})
            elif message.get("id") == self.number:
                return message.get("result")


def names(text: str) -> list[tuple[int, int, int]]:
    """Line, first and last byte column of every called or decorating name."""
    out = set()
    for node in ast.walk(ast.parse(text)):
        used = [node.func] if isinstance(node, ast.Call) else getattr(node, "decorator_list", [])
        for one in used:
            if isinstance(one, ast.Name):
                out.add((one.lineno, one.col_offset, one.end_col_offset))
            elif isinstance(one, ast.Attribute):
                out.add((one.end_lineno, one.end_col_offset - len(one.attr.encode()), one.end_col_offset))
    return sorted(out)


def varint(value: int) -> bytes:
    out = b""
    while value > 127:
        out += bytes([value & 127 | 128])
        value >>= 7
    return out + bytes([value])


def field(number: int, value: bytes | str | int) -> bytes:
    if isinstance(value, int):
        return varint(number << 3) + varint(value)
    data = value.encode() if isinstance(value, str) else value
    return varint(number << 3 | 2) + varint(len(data)) + data


def occurrence(line: int, first: int, last: int, symbol: str, role: int) -> bytes:
    return field(1, varint(line - 1) + varint(first) + varint(last)) + field(2, symbol) + (field(3, role) if role else b"")


def build(job: tuple) -> str:
    home, name, exe = job
    root, out = home / "repos" / key(name), home / "scip" / (key(name) + ".scip")
    if out.exists():
        return f"{name}: kept"
    began, server, documents, looked = time.perf_counter(), Server(exe, root), {}, 0
    # Findex leaves hidden folders out, and refuses an index that speaks of files it does not have.
    listed = (home / "truth" / (key(name) + ".list")).read_text().split()
    files = [file for file in listed if not any(part.startswith(".") for part in file.split("/"))]
    for file in files:
        text = (root / file).read_text(encoding="utf-8", errors="replace")
        try:
            wanted = names(text)
        except (SyntaxError, ValueError, RecursionError):
            continue
        uri = (root / file).as_uri()
        server.tell("textDocument/didOpen", {"textDocument": {"uri": uri, "languageId": "python", "version": 1, "text": text}})
        for line, first, last in wanted:
            looked += 1
            found = server.ask("textDocument/definition", {"textDocument": {"uri": uri}, "position": {"line": line - 1, "character": first}}) or []
            for one in found if isinstance(found, list) else [found]:
                target = Path(unquote(urlparse(one.get("targetUri") or one["uri"]).path))
                at = (one.get("targetSelectionRange") or one["range"])["start"]
                ends = (one.get("targetSelectionRange") or one["range"])["end"]
                if target.is_relative_to(root) and (place := target.relative_to(root).as_posix()) in files:
                    symbol = f"ty . . . `{place}:{at['line'] + 1}`#"
                    documents.setdefault(place, set()).add((at["line"] + 1, at["character"], ends["character"], symbol, 1))
                    documents.setdefault(file, set()).add((line, first, last, symbol, 0))
        server.tell("textDocument/didClose", {"textDocument": {"uri": uri}})
    server.process.kill()
    data = field(1, field(2, field(1, "ty")) + field(3, root.as_uri()) + field(4, 1))
    for file, rows in sorted(documents.items()):
        data += field(2, field(1, file) + b"".join(field(2, occurrence(*row)) for row in sorted(rows)) + field(4, "python") + field(6, 1))
    out.parent.mkdir(exist_ok=True)
    out.write_bytes(data)
    return f"{name}: {looked} names, {sum(map(len, documents.values()))} occurrences, {len(data) >> 10} KiB, {time.perf_counter() - began:.0f} s"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", choices=("dev", "holdout", "holdout2"), default="dev")
    parser.add_argument("--ty", type=Path, required=True)
    parser.add_argument("--workers", type=int, default=3)
    parser.add_argument("--repo", action="append")
    args = parser.parse_args()
    jobs = [(args.home.resolve(), name, args.ty.absolute()) for language, name in repositories(args.split) if language == "python" and name in (args.repo or [name])]
    with ProcessPoolExecutor(args.workers) as pool:
        for line in pool.map(build, jobs):
            print(line, flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
