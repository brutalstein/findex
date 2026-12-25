#!/usr/bin/env python3
"""Issues, snapshots and modified functions for function-level fault localization.

    python validation/harness/fault_corpus.py sources --home DIR            download the public tables
    python validation/harness/fault_corpus.py freeze  --home DIR            write validation/golden/fault_corpus.json (once)
    python validation/harness/fault_corpus.py fetch   --home DIR --split S  check out snapshots, cut units, label them

Splits `train`, `dev`, `holdout` and `holdout2` share no repository, neither with each other nor with any repository of an
earlier Findex benchmark or of a public localization benchmark. They come from SWE-rebench-V2 (CC-BY-4.0). `lite`, `loc` and `poly-*` are the
public benchmarks: SWE-bench Lite and LocBench as SWERank reads them, SWE-PolyBench as SpIDER reads it.

A unit is a function or method of the snapshot, cut by `ast` (Python) or tree-sitter (TypeScript, JavaScript), never by Findex.
Only the issue text and the snapshot before the fix are inputs. Patches are read here and nowhere else.
"""
from __future__ import annotations

import argparse
import ast
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import csv
import gzip
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess

GOLDEN = Path(__file__).resolve().parents[1] / "golden"
MANIFEST = GOLDEN / "fault_corpus.json"
HUB = "https://huggingface.co/datasets/"
SOURCES = {
    "v2.parquet": "nebius/SWE-rebench-V2/resolve/d7608f017a/data/train-00000-of-00001.parquet",
    "lite.parquet": "czlll/SWE-bench_Lite/resolve/97f9af8814/data/test-00000-of-00001.parquet",
    "loc.parquet": "czlll/Loc-Bench_V1/resolve/c44cf3b74e/data/test-00000-of-00001.parquet",
    "poly.csv": "AmazonScience/SWE-PolyBench/resolve/d56445f994/test.csv",
    "live_js.parquet": "SWE-bench-Live/MultiLang/resolve/dd79647e74/data/js-00000-of-00001.parquet",
    "live_ts.parquet": "SWE-bench-Live/MultiLang/resolve/dd79647e74/data/ts-00000-of-00001.parquet",
}
LANGUAGES = {"python": "python", "ts": "typescript", "js": "javascript"}
# Repositories of public localization benchmarks and of Semble's corpus, which are not listed in our own golden files.
PUBLIC = """astropy/astropy django/django matplotlib/matplotlib mwaskom/seaborn pallets/flask psf/requests pydata/xarray pylint-dev/pylint
pytest-dev/pytest scikit-learn/scikit-learn sphinx-doc/sphinx sympy/sympy ant-design/ant-design vuejs/core ag-grid/ag-grid
anuraghazra/github-readme-stats axios/axios expressjs/express iamkun/dayjs dayjs/dayjs kong/insomnia sveltejs/svelte darkreader/darkreader
pallets/click fastapi/fastapi tiangolo/fastapi pydantic/pydantic samuelcolvin/pydantic vitest-dev/vitest aio-libs/aiohttp encode/httpx
encode/starlette minishlab/model2vec reduxjs/redux trpc/trpc colinhacks/zod pybind/pybind11""".split()
PER_LANGUAGE = {"holdout": 32, "holdout2": 32, "dev": 40}
PER_REPO = {"holdout": 4, "holdout2": 4, "dev": 4, "train": 12}
MIN_WORDS = 25
MAX_FILE = 512 * 1024


def rank(name: str) -> str:
    return hashlib.sha256(f"findex-fault-1:{name}".encode()).hexdigest()


def key(name: str) -> str:
    return re.sub(r"[^\w.-]", "_", name)


def table(home: Path, name: str, columns: list | None = None) -> list[dict]:
    if name.endswith(".csv"):
        csv.field_size_limit(10**9)
        with (home / "tables" / name).open(encoding="utf-8", newline="") as file:
            return list(csv.DictReader(file))
    import pyarrow.parquet as parquet
    return parquet.read_table(home / "tables" / name, columns=columns).to_pylist()


def used_before(home: Path) -> set[str]:
    """Repositories any earlier work or public benchmark has seen."""
    seen = set(PUBLIC)
    for name in ("explore_split", "explore_fresh", "relations_corpus"):
        def walk(node):
            for k, v in node.items():
                if "/" in k:
                    seen.add(k.lower())
                elif isinstance(v, dict):
                    walk(v)
        walk(json.loads((GOLDEN / f"{name}.json").read_text(encoding="utf-8")))
    for name in ("loc.parquet", "live_js.parquet", "live_ts.parquet"):
        seen.update(row["repo"].lower() for row in table(home, name, ["repo"]))
    seen.update(row["repo"].lower() for row in table(home, "poly.csv"))
    return seen


def freeze(home: Path) -> None:
    if MANIFEST.exists():
        raise SystemExit("The split is frozen")
    seen = used_before(home)
    pool: dict = defaultdict(lambda: defaultdict(list))
    for row in table(home, "v2.parquet", ["repo", "language", "instance_id", "problem_statement", "meta"]):
        kinds = ((row["meta"] or {}).get("llm_metadata") or {}).get("pr_categories") or []
        if row["language"] in LANGUAGES and row["repo"].lower() not in seen and any("bug" in k for k in kinds) \
                and len((row["problem_statement"] or "").split()) >= MIN_WORDS:
            pool[LANGUAGES[row["language"]]][row["repo"]].append(row["instance_id"])
    # A repository listed under two languages would leak between splits.
    owner = {}
    for language in ("typescript", "javascript", "python"):
        for repo in list(pool[language]):
            if owner.setdefault(repo.lower(), language) != language:
                del pool[language][repo]
    out: dict = {"rule": f"SWE-rebench-V2 issues marked as a bug, {MIN_WORDS} words or more, of repositories no earlier Findex benchmark and no public "
                 "localization benchmark uses; per language repositories in the order of sha256('findex-fault-1:'+name), first 32 holdout, next 32 holdout2, "
                 "next 40 dev, the rest train; at most 4 issues of one repository (train 12), in the same order",
                 "sources": SOURCES, **{split: {} for split in PER_REPO}}
    for language, repos in sorted(pool.items()):
        order = iter(sorted(repos, key=rank))
        for split in ("holdout", "holdout2", "dev", "train"):
            chosen = [r for _, r in zip(range(PER_LANGUAGE.get(split, 10**6)), order)]
            out[split][language] = {r: sorted(repos[r], key=rank)[:PER_REPO[split]] for r in chosen}
    MANIFEST.write_text(json.dumps(out, indent=1) + "\n", encoding="utf-8")
    for split in PER_REPO:
        print(split, {k: (len(v), sum(map(len, v.values()))) for k, v in out[split].items()})


# ---------------------------------------------------------------- inputs and labels

def instances(home: Path, split: str) -> list[dict]:
    """id, repo, commit, language, issue, patch and, for public benchmarks, their own labels."""
    if split in ("lite", "loc"):
        return [{"id": r["instance_id"], "repo": r["repo"], "commit": r["base_commit"], "language": "python", "issue": r["problem_statement"],
                 "patch": r["patch"], "official": list(r["edit_functions"])} for r in table(home, f"{split}.parquet")]
    if split.startswith("poly-"):
        return [{"id": r["instance_id"], "repo": r["repo"], "commit": r["base_commit"], "language": r["language"].lower(), "issue": r["problem_statement"],
                 "patch": r["patch"], "official": json.loads(r["modified_nodes"] or "[]")}
                for r in table(home, "poly.csv") if r["language"].lower() == split[5:]]
    chosen = {i: (repo, language) for language, repos in json.loads(MANIFEST.read_text(encoding="utf-8"))[split].items() for repo, ids in repos.items() for i in ids}
    rows = table(home, "v2.parquet", ["instance_id", "base_commit", "problem_statement", "patch"])
    return [{"id": r["instance_id"], "repo": chosen[r["instance_id"]][0], "commit": r["base_commit"], "language": chosen[r["instance_id"]][1],
             "issue": r["problem_statement"], "patch": r["patch"], "official": None} for r in rows if r["instance_id"] in chosen]


SUFFIXES = {"python": (".py",), "typescript": (".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts")}
SUFFIXES["javascript"] = SUFFIXES["typescript"]
TEST = re.compile(r"(^|/)(tests?|testing|__tests__|__mocks__|specs?|e2e|cypress|fixtures?)(/|$)|(^|/)(test_[^/]*|conftest|[^/]*_tests?)\.py$|\.(test|spec|e2e|cy)\.\w+$", re.I)
SKIP = re.compile(r"(^|/)(node_modules|\.git|dist|build|out|vendor|third_party|\.yarn)(/|$)|\.min\.js$|\.d\.ts$")


def python_units(text: str) -> list[tuple]:
    """(first, last, name, container): functions and methods; one defined inside a function belongs to it."""
    found, lines = [], text

    def walk(body, prefix):
        for node in body:
            if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
                first = min([node.lineno, *(d.lineno for d in node.decorator_list)])
                found.append((first, node.end_lineno, ".".join([*prefix, node.name]), node.lineno))
            elif isinstance(node, ast.ClassDef):
                walk(node.body, [*prefix, node.name])
            else:
                for field in ("body", "orelse", "finalbody", "handlers"):
                    inner = getattr(node, field, None)
                    if isinstance(inner, list):
                        walk([b for h in inner for b in (h.body if isinstance(h, ast.ExceptHandler) else [h])], prefix)
    walk(ast.parse(lines).body, [])
    return found


def script_units(data: bytes, suffix: str) -> list[tuple]:
    """Named functions and methods. A named function inside another is a unit of its own: whole modules live in one closure."""
    import tree_sitter
    import tree_sitter_typescript as grammar
    language = grammar.language_tsx() if suffix in (".tsx", ".jsx", ".js", ".mjs", ".cjs") else grammar.language_typescript()
    parser = tree_sitter.Parser(tree_sitter.Language(language))
    found, functions = [], ("arrow_function", "function_expression", "generator_function")
    named = lambda node, field: (n := node.child_by_field_name(field)) and n.text.decode("utf-8", "replace")
    stack = [(parser.parse(data).root_node, ())]
    while stack:
        node, prefix = stack.pop()
        kind, name, value = node.type, None, None
        if kind in ("function_declaration", "generator_function_declaration", "method_definition"):
            name, value = named(node, "name"), node
        elif kind in ("variable_declarator", "public_field_definition", "pair", "assignment_expression"):
            fields = {"variable_declarator": ("name", "value"), "public_field_definition": ("name", "value"), "pair": ("key", "value"), "assignment_expression": ("left", "right")}[kind]
            inner = node.child_by_field_name(fields[1])
            while inner is not None and inner.type in ("parenthesized_expression", "as_expression", "satisfies_expression"):
                inner = inner.named_children[0] if inner.named_children else None
            if inner is not None and inner.type in functions:
                name, value = named(node, fields[0]), node
        if name and value is not None:
            name = name.split(".")[-1].strip("'\"#[]")
            # A declaration starts where its statement does: `export const f = ...`.
            whole = node.parent if kind == "variable_declarator" and node.parent and node.parent.named_child_count == 1 else node
            while whole.parent is not None and whole.parent.type in ("export_statement", "expression_statement"):
                whole = whole.parent
            found.append((whole.start_point[0] + 1, whole.end_point[0] + 1, ".".join([*prefix, name]), node.start_point[0] + 1))
            prefix = (*prefix, name)
        elif kind in ("class_declaration", "class", "abstract_class_declaration"):
            prefix = (*prefix, named(node, "name") or "")
        stack += [(c, prefix) for c in reversed(node.named_children)]
    return sorted(set(found))


def units(tree: Path, language: str) -> dict[str, list]:
    out = {}
    for path in sorted(tree.rglob("*")):
        if path.suffix not in SUFFIXES[language] or path.is_symlink() or not path.is_file() or path.stat().st_size > MAX_FILE:
            continue
        name = path.relative_to(tree).as_posix()
        if SKIP.search(name):
            continue
        data = path.read_bytes()
        try:
            got = python_units(data.decode("utf-8-sig")) if language == "python" else script_units(data, path.suffix)
        except (SyntaxError, ValueError, UnicodeDecodeError, RecursionError):
            continue
        if got:
            out[name] = got
    return out


def edits(patch: str) -> list[tuple]:
    """(old path or None, [old line numbers touched], [gaps: added after this old line])."""
    import unidiff
    found = []
    for file in unidiff.PatchSet(patch.splitlines(keepends=True)):
        old = None if file.is_added_file else file.source_file.removeprefix("a/")
        removed, gaps = [], []
        for hunk in file:
            at = hunk.source_start - 1
            for line in hunk:
                if line.is_added:
                    if line.value.strip():
                        gaps.append(at)
                else:
                    at = line.source_line_no or at  # none on "No newline at end of file"
                    if line.is_removed and line.value.strip():
                        removed.append(at)
        found.append((old, removed, gaps))
    return found


def label(patch: str, cut: dict, language: str) -> dict:
    """Which existing units the fix changes, and what it does that no unit of the snapshot can stand for."""
    out = {"functions": [], "files": [], "outside": 0, "new_files": 0, "other_files": 0}
    for path, removed, gaps in edits(patch):
        if path is None:
            out["new_files"] += 1
            continue
        if not path.endswith(SUFFIXES[language]) or TEST.search(path) or SKIP.search(path):
            out["other_files"] += 1
            continue
        out["files"].append(path)
        spans, hit, loose = cut.get(path, []), set(), 0
        inner = lambda ok: max((u for u in spans if ok(u)), key=lambda u: (u[0], -u[1]), default=None)
        # A line added right after a function, or right before one, is not in it.
        for unit in [inner(lambda u, n=n: u[0] <= n <= u[1]) for n in removed] + [inner(lambda u, n=n: u[0] <= n < u[1]) for n in gaps]:
            if unit:
                hit.add(tuple(unit))
            else:
                loose += 1
        out["functions"] += [[path, *unit[:3]] for unit in sorted(hit)]
        out["outside"] += loose > 0
    return out


def fetch_one(job: tuple) -> str:
    home, split, row = job
    out = home / "units" / split / (key(row["id"]) + ".json.gz")
    if out.exists():
        return ""
    tree = home / "trees" / split / key(row["id"])
    try:
        checkout(tree, row["repo"], row["commit"])
        cut = units(tree, row["language"])
        body = {**{k: row[k] for k in ("id", "repo", "commit", "language", "issue", "official")}, "units": cut, "truth": label(row["patch"], cut, row["language"])}
    except Exception as error:  # noqa: BLE001 - counted and reported, never dropped in silence
        shutil.rmtree(tree, ignore_errors=True)
        return f"FAILED {row['id']}: {str(error)[:160]}"
    out.parent.mkdir(parents=True, exist_ok=True)
    with gzip.open(out, "wt", encoding="utf-8", compresslevel=3) as file:
        json.dump(body, file)
    return ""


def checkout(tree: Path, repo: str, commit: str) -> None:
    """The snapshot alone: no history, no hooks, nothing run."""
    if (tree / ".ready").exists():
        return
    shutil.rmtree(tree, ignore_errors=True)
    tree.mkdir(parents=True)
    git = lambda *args: subprocess.run(["git", "-c", "core.hooksPath=/dev/null", "-c", "core.symlinks=false", "-c", "filter.lfs.smudge=", "-c", "filter.lfs.required=false", *args],
                                       cwd=tree, check=True, capture_output=True, timeout=600)
    git("init", "-q")
    git("fetch", "-q", "--depth", "1", f"https://github.com/{repo}", commit)
    git("checkout", "-q", "FETCH_HEAD")
    shutil.rmtree(tree / ".git")
    for path in tree.rglob("*"):
        # Over every tool's size limit; pictures and archives would only fill the disk.
        if path.is_file() and not path.is_symlink() and path.stat().st_size > 2 * MAX_FILE:
            path.unlink()
    (tree / ".ready").touch()


def read(home: Path, split: str, name: str) -> dict:
    with gzip.open(home / "units" / split / (key(name) + ".json.gz"), "rt", encoding="utf-8") as file:
        return json.load(file)


def load(home: Path, split: str) -> list[dict]:
    rows = []
    for path in sorted((home / "units" / split).glob("*.json.gz")):
        with gzip.open(path, "rt", encoding="utf-8") as file:
            rows.append(json.load(file))
    return rows


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("sources", "freeze", "fetch"))
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", action="append", default=[])
    parser.add_argument("--limit", type=int, help="fetch: only the first N by the same hash order")
    parser.add_argument("--workers", type=int, default=6)
    args = parser.parse_args()
    home = args.home.resolve()
    if args.command == "sources":
        (home / "tables").mkdir(parents=True, exist_ok=True)
        for name, where in SOURCES.items():
            if not (home / "tables" / name).exists():
                subprocess.run(["curl", "-sSfL", "-o", str(home / "tables" / name), HUB + where], check=True)
    elif args.command == "freeze":
        freeze(home)
    else:
        for split in args.split:
            rows = sorted(instances(home, split), key=lambda r: rank(r["id"]))[:args.limit]
            with ProcessPoolExecutor(args.workers) as pool:
                said = [line for line in pool.map(fetch_one, [(home, split, r) for r in rows]) if line]
            print(split, len(rows), "failed", len(said), *said[:8], sep="\n  ")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
