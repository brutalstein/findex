"""Pyright's answers for Python: what every call, reference, base and import binds to.

Python's own `ast` lists the sites, so a reference is only a call where the syntax says so. pyright-langserver then answers
`textDocument/definition` for each. Nothing of the repository is imported or run.
Usage: python relations_oracle.py <folder with node_modules/pyright> <repository> <venv python> <list of files> <out.json>
"""
from __future__ import annotations

import ast
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import threading

BUILTIN = {"None", "True", "False"}


class Server:
    def __init__(self, tools: Path, repo: Path, python: str, extra: list[str]):
        self.proc = subprocess.Popen(["node", str(tools / "node_modules/pyright/langserver.index.js"), "--stdio"],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, cwd=repo)
        self.settings = {"python": {"pythonPath": python, "analysis": {"extraPaths": extra, "diagnosticMode": "openFilesOnly", "typeCheckingMode": "off",
                                                                       "autoSearchPaths": True, "useLibraryCodeForTypes": True, "indexing": False}}, "pyright": {}}
        self.answers: queue.Queue = queue.Queue()
        self.next = 0
        threading.Thread(target=self._read, daemon=True).start()
        self.ask("initialize", {"processId": os.getpid(), "rootUri": repo.as_uri(), "workspaceFolders": [{"uri": repo.as_uri(), "name": "r"}],
                                "capabilities": {"workspace": {"configuration": True, "workspaceFolders": True},
                                                 "textDocument": {"definition": {"linkSupport": False}}, "general": {"positionEncodings": ["utf-16"]}}})
        self.wait(1)
        self.tell("initialized", {})
        self.tell("workspace/didChangeConfiguration", {"settings": self.settings})

    def _write(self, message: dict) -> None:
        body = json.dumps({"jsonrpc": "2.0", **message}).encode()
        self.proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.proc.stdin.flush()

    def ask(self, method: str, params: dict) -> int:
        self.next += 1
        self._write({"id": self.next, "method": method, "params": params})
        return self.next

    def tell(self, method: str, params: dict) -> None:
        self._write({"method": method, "params": params})

    def _read(self) -> None:
        stream = self.proc.stdout
        while True:
            size = 0
            while (line := stream.readline()) not in (b"\r\n", b""):
                if line.lower().startswith(b"content-length:"):
                    size = int(line.split(b":")[1])
            if not size:
                self.answers.put(None)
                return
            message = json.loads(stream.read(size))
            if "method" in message and "id" in message:
                wanted = message["params"].get("items", []) if message["method"] == "workspace/configuration" else []
                found = []
                for item in wanted:
                    at: object = self.settings
                    for part in (item.get("section") or "").split("."):
                        at = at.get(part, {}) if isinstance(at, dict) else {}
                    found.append(at)
                self._write({"id": message["id"], "result": found if message["method"] == "workspace/configuration" else None})
            elif "id" in message:
                self.answers.put(message)

    def wait(self, count: int) -> dict[int, object]:
        out = {}
        for _ in range(count):
            message = self.answers.get(timeout=600)
            if message is None:
                raise RuntimeError("pyright stopped")
            out[message["id"]] = message.get("result")
        return out


class Declarations:
    """What stands at a position a definition points to."""

    def __init__(self, text: str):
        self.at: dict[tuple[int, int], tuple[str, int]] = {}
        self.alias: dict[tuple[int, int], tuple[int, int, bool]] = {}
        lines = text.split("\n")
        def visit(node: ast.AST, parent: str) -> None:
            for child in ast.iter_child_nodes(node):
                if isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                    word = child.name
                    row = child.lineno
                    keyword = "class " if isinstance(child, ast.ClassDef) else "def "
                    col = lines[row - 1].find(keyword, child.col_offset)
                    col = lines[row - 1].find(word, col + len(keyword)) if col >= 0 else child.col_offset
                    kind = "class" if isinstance(child, ast.ClassDef) else "method" if parent == "class" else "function"
                    self.at[(row, col)] = (kind, child.lineno)
                    visit(child, "class" if kind == "class" else "function")
                else:
                    if isinstance(child, ast.Assign) and all(isinstance(t, ast.Name) for t in child.targets) and isinstance(child.value, (ast.Name, ast.Attribute)):
                        value = child.value
                        end = value.end_col_offset - 1
                        for one in child.targets:
                            self.alias[(one.lineno, one.col_offset)] = (value.end_lineno, end, parent == "module")
                    visit(child, parent)
        visit(ast.parse(text), "module")


def main() -> None:
    tools, repo, python, listed, out = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), sys.argv[3], Path(sys.argv[4]), Path(sys.argv[5])
    files = [f for f in listed.read_text().split("\n") if f]
    texts, trees, declared, failed = {}, {}, {}, []
    for name in files:
        try:
            texts[name] = (repo / name).read_text(encoding="utf-8")
            trees[name] = ast.parse(texts[name])
            declared[name] = Declarations(texts[name])
        except (SyntaxError, ValueError, OSError) as error:
            failed.append([name, str(error)[:200]])
    server = Server(tools, repo, python, [str(repo / d) for d in ("src", "lib") if (repo / d).is_dir()])
    result: dict = {"files": {}, "failed": failed, "compiler": "pyright " + json.loads((tools / "node_modules/pyright/package.json").read_text())["version"]}

    def answer(found: object) -> dict:
        found = [found] if isinstance(found, dict) else found or []
        if not found:
            return {"status": "unknown"}
        inside, seen = [], set()
        for one in found:
            uri, start = one["uri"], one["range"]["start"]
            from urllib.parse import unquote, urlparse
            path = Path(unquote(urlparse(uri).path))
            try:
                name = path.relative_to(repo).as_posix()
            except ValueError:
                continue
            if name not in texts:
                continue
            line = texts[name].split("\n")[start["line"]] if texts[name] else ""
            col = len(line.encode("utf-16-le")[: 2 * start["character"]].decode("utf-16-le", "ignore").encode())
            chars = len(line.encode()[:col].decode("utf-8", "ignore"))
            kind = declared[name].at.get((start["line"] + 1, chars), ("module" if start["line"] == 0 and start["character"] == 0 else "variable", 0))[0]
            target = [name, start["line"] + 1, col, kind]
            if str(target) not in seen:
                seen.add(str(target))
                inside.append(target)
        return {"status": "internal", "targets": inside} if inside else {"status": "external"}

    opened: set[str] = set()

    def behind(site: dict) -> None:
        """`ib = attrib`: what the name on the right stands for, asked of pyright too."""
        fixed, via, at = len(site["targets"]) == 1, [], site["targets"][0]
        for _ in range(5):
            if at[3] != "variable" or (at[1], at[2]) not in declared[at[0]].alias:
                break
            line, col, module = declared[at[0]].alias[(at[1], at[2])]
            fixed = fixed and module
            if (at[0], line, col) not in known:
                uri = (repo / at[0]).as_uri()
                if at[0] not in opened:
                    server.tell("textDocument/didOpen", {"textDocument": {"uri": uri, "languageId": "python", "version": 1, "text": texts[at[0]]}})
                    opened.add(at[0])
                row = texts[at[0]].split("\n")[line - 1]
                character = len(row.encode()[:col].decode("utf-8", "ignore").encode("utf-16-le")) // 2
                number = server.ask("textDocument/definition", {"textDocument": {"uri": uri}, "position": {"line": line - 1, "character": character}})
                known[(at[0], line, col)] = answer(server.wait(1)[number])
            got = known[(at[0], line, col)]
            if got["status"] != "internal" or got["targets"][0] in via:
                break
            at = got["targets"][0]
            via += got["targets"]
        if via:
            site["via"], site["fixed"] = via, fixed

    known: dict = {}

    for name, tree in trees.items():
        text, lines = texts[name], texts[name].split("\n")
        uri = (repo / name).as_uri()
        asked: list[tuple[dict, str]] = []
        sites, bases, imports = [], [], []

        def end_of(node: ast.expr) -> tuple[int, int, str] | None:
            """Position (line, utf-8 column) and name of the last name of a dotted expression."""
            if isinstance(node, ast.Name):
                return node.lineno, node.col_offset, node.id
            if isinstance(node, ast.Attribute):
                return node.end_lineno, node.end_col_offset - len(node.attr.encode()), node.attr
            return None

        def walk(node: ast.AST, chain: list) -> None:
            if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                first = min([d.lineno for d in node.decorator_list] + [node.lineno])
                inner = [[node.lineno, first, node.end_lineno, node.name], *chain]
                for one in node.decorator_list:
                    if (at := end_of(one)):
                        sites.append({"line": at[0], "col": at[1], "name": at[2], "kind": "decorator", "callers": chain})
                        done.add(id(one))
                    walk(one, chain)
                if isinstance(node, ast.ClassDef):
                    for base in node.bases:
                        plain = base.value if isinstance(base, ast.Subscript) else base
                        if (at := end_of(plain)):
                            row = lines[node.lineno - 1]
                            col = row.find(node.name, row.find("class ") + 6)
                            bases.append({"owner": [node.lineno, len(row[:col].encode()), node.name], "line": at[0], "col": at[1], "name": at[2], "kind": "extends"})
                for field, value in ast.iter_fields(node):
                    if field == "decorator_list":
                        continue
                    outside = field in ("bases", "keywords", "args", "returns", "type_params")
                    for child in value if isinstance(value, list) else [value]:
                        if isinstance(child, ast.AST):
                            walk(child, chain if outside else inner)
                return
            if isinstance(node, ast.Call) and (at := end_of(node.func)):
                sites.append({"line": at[0], "col": at[1], "start": node.lineno, "name": at[2], "kind": "call", "callers": chain})
                done.add(id(node.func))
            elif isinstance(node, (ast.Name, ast.Attribute)) and isinstance(node.ctx, ast.Load) and id(node) not in done:
                at = end_of(node)
                sites.append({"line": at[0], "col": at[1], "name": at[2], "kind": "reference"})
            elif isinstance(node, ast.ImportFrom):
                for alias in node.names:
                    if alias.name != "*":
                        row = lines[alias.lineno - 1].encode()
                        imports.append({"line": alias.lineno, "col": alias.col_offset, "name": alias.name})
            for child in ast.iter_child_nodes(node):
                walk(child, chain)

        done: set[int] = set()
        walk(tree, [])
        server.tell("textDocument/didOpen", {"textDocument": {"uri": uri, "languageId": "python", "version": 1, "text": text}})
        for group in (sites, bases, imports):
            for start in range(0, len(group), 400):
                part, ids = group[start:start + 400], {}
                for site in part:
                    row = lines[site["line"] - 1]
                    character = len(row.encode()[: site["col"]].decode("utf-8", "ignore").encode("utf-16-le")) // 2
                    ids[server.ask("textDocument/definition", {"textDocument": {"uri": uri}, "position": {"line": site["line"] - 1, "character": character}})] = site
                for number, found in server.wait(len(part)).items():
                    ids[number].update(answer(found))
        server.tell("textDocument/didClose", {"textDocument": {"uri": uri}})
        opened.discard(name)
        for group in (sites, imports):
            for site in group:
                if site["status"] == "internal" and site["targets"][0][3] == "variable":
                    behind(site)
        result["files"][name] = {"sites": sites, "bases": bases, "imports": imports, "overrides": []}

    # Methods that replace one of an in-repository ancestor, from the bases pyright resolved.
    classes: dict[tuple[str, int], tuple[dict, list]] = {}
    for name, tree in trees.items():
        for node in ast.walk(tree):
            if isinstance(node, ast.ClassDef):
                own = {m.name: m.lineno for m in node.body if isinstance(m, (ast.FunctionDef, ast.AsyncFunctionDef))}
                classes[(name, node.lineno)] = (own, [])
        for base in result["files"][name]["bases"]:
            for path, line, _, kind in base.get("targets", []):
                if kind == "class":
                    classes[(name, base["owner"][0])][1].append((path, line))
    for (name, line), (own, direct) in classes.items():
        for method, row in own.items():
            targets, seen, pending = [], set(), list(direct)
            while pending:
                at = pending.pop(0)
                if at in seen or at not in classes:
                    continue
                seen.add(at)
                if method in classes[at][0]:
                    targets.append([at[0], classes[at][0][method], 0, "method"])
                else:
                    pending += classes[at][1]
            if targets:
                result["files"][name]["overrides"].append({"line": row, "col": 0, "name": method, "targets": targets})
    out.write_text(json.dumps(result), encoding="utf-8")
    server.proc.kill()
    every = [s for f in result["files"].values() for s in f["sites"]]
    calls = [s for s in every if s["kind"] != "reference"]
    print(repo.name, "files", len(result["files"]), "calls", len(calls), "internal", sum(s["status"] == "internal" for s in calls),
          "unknown", sum(s["status"] == "unknown" for s in calls), "references", len(every) - len(calls), "failed", len(failed))


if __name__ == "__main__":
    main()
