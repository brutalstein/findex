"""Which file each import of a Python project leads to, as Pyright resolves it. Nothing of the project is imported or run.

Usage: python arch_oracle.py <folder with node_modules/pyright> <project> <out.json>
"""
import ast
import json
from pathlib import Path
import sys
import urllib.parse

from relations_oracle import Server

SKIP = {"node_modules", ".git"}


def column(line, name, start):
    """Where `name` stands in a line, in UTF-16 units."""
    while (at := line.find(name, start)) >= 0:
        end = at + len(name)
        if not (at and (line[at - 1].isalnum() or line[at - 1] == "_")) and not (end < len(line) and (line[end].isalnum() or line[end] == "_")):
            return len(line[:at].encode("utf-16-le")) // 2
        start = at + 1
    return None


def main():
    tools, repo, out = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), Path(sys.argv[3])
    roots = {repo}
    for manifest in [*repo.rglob("pyproject.toml"), *repo.rglob("setup.py"), *repo.rglob("setup.cfg")]:
        if not SKIP & set(manifest.relative_to(repo).parts):
            roots |= {manifest.parent, manifest.parent / "src"}
    server = Server(tools, repo, sys.executable, sorted(str(r) for r in roots if r.is_dir()))
    edges, asked = [], {}
    for path in sorted(repo.rglob("*.py")):
        name = path.relative_to(repo).as_posix()
        if SKIP & set(path.parts) or path.stat().st_size > 500_000:
            continue
        try:
            text = path.read_text(encoding="utf-8")
            tree = ast.parse(text)
        except (SyntaxError, ValueError):
            continue
        lines, wanted = text.split("\n"), []
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                for alias in node.names:
                    at = column(lines[alias.lineno - 1], alias.name.split(".")[-1], alias.col_offset)
                    wanted.append((alias.lineno, at, alias.name, None))
            elif isinstance(node, ast.ImportFrom):
                module = "." * node.level + (node.module or "")
                if node.module:
                    wanted.append((node.lineno, column(lines[node.lineno - 1], node.module.split(".")[-1], node.col_offset + 5), module, None))
                for alias in node.names:
                    if alias.name != "*":
                        wanted.append((alias.lineno, column(lines[alias.lineno - 1], alias.name, alias.col_offset), module, alias.name))
        wanted = [w for w in wanted if w[1] is not None]
        if not wanted:
            continue
        server.tell("textDocument/didOpen", {"textDocument": {"uri": path.as_uri(), "languageId": "python", "version": 1, "text": text}})
        for line, col, module, part in wanted:
            number = server.ask("textDocument/definition", {"textDocument": {"uri": path.as_uri()}, "position": {"line": line - 1, "character": col}})
            asked[number] = (name, line, module, part)
        for number, found in server.wait(len(wanted)).items():
            places = []
            for place in found or []:
                file = Path(urllib.parse.unquote(urllib.parse.urlparse(place["uri"]).path))
                inside = file.is_relative_to(repo)
                start = place["range"]["start"]
                places.append([file.relative_to(repo).as_posix() if inside else False, start["line"] == 0 and start["character"] == 0])
            edges.append([*asked[number], places])
        server.tell("textDocument/didClose", {"textDocument": {"uri": path.as_uri()}})
    server.proc.kill()
    out.write_text(json.dumps(edges))


if __name__ == "__main__":
    main()
