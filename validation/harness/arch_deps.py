"""How right the dependencies between files and between components are, against the compilers' own resolution.

  arch_deps.py gold --tools DIR --home DIR --out DIR [--jobs 3]     ask the TypeScript compiler and Pyright
  arch_deps.py score --corpus corpus.json --split dev --graphs DIR --gold DIR
An edge that stands on a statement the compiler cannot resolve either (a package that is not built, a generated file) is not judged and counted apart.
"""
import argparse
import collections
import concurrent.futures
import json
import pathlib
import subprocess
import sys

HERE = pathlib.Path(__file__).parent


def gold(args):
    def one(job):
        project, kind = job
        out = pathlib.Path(args.out) / f"{project.name}.{kind}.json"
        if out.exists():
            return project.name, kind, "kept"
        command = ["node", str(HERE / "arch_oracle.mjs")] if kind == "ts" else [sys.executable, "-W", "ignore", str(HERE / "arch_oracle.py")]
        try:
            run = subprocess.run([*command, args.tools, str(project), str(out)], capture_output=True, text=True, timeout=args.limit)
        except subprocess.TimeoutExpired:
            return project.name, kind, "timed out"
        return project.name, kind, "ok" if run.returncode == 0 else run.stderr[-300:]

    pathlib.Path(args.out).mkdir(parents=True, exist_ok=True)
    jobs = [(p, k) for p in sorted(pathlib.Path(args.home).iterdir()) for k in ("ts", "py")]
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        for row in pool.map(one, jobs):
            if row[2] not in ("ok", "kept"):
                print(*row)


def truth(folder, name):
    """Edges the compiler has, and lines whose statement it could not resolve."""
    edges, open_lines = {}, set()
    file = pathlib.Path(folder) / f"{name}.ts.json"
    for source, target, line, _ in json.loads(file.read_text()) if file.exists() else ():
        if target is None:
            open_lines.add((source, line))
        elif target and target != source and target.endswith((".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs")):
            edges.setdefault((source, target), line)
    file = pathlib.Path(folder) / f"{name}.py.json"
    rows = json.loads(file.read_text()) if file.exists() else ()
    whole = {}
    for source, line, module, part, places in rows:
        if part is None and places and places[0][0]:
            whole[source, module] = places[0][0]
    for source, line, module, part, places in rows:
        inside = [p for p in places if p[0]]
        if not places:
            open_lines.add((source, line))
        elif not inside:
            continue
        elif part is None:
            # `from a.b import c` needs `a/b.py` for whatever is not a module of its own; decided at the names.
            if not any(r[0] == source and r[2] == module and r[3] for r in by_file(rows, source)):
                edges.setdefault((source, inside[0][0]), line)
        elif inside[0][1]:
            edges.setdefault((source, inside[0][0]), line)
        elif (source, module) in whole:
            edges.setdefault((source, whole[source, module]), line)
        elif module.strip("."):
            open_lines.add((source, line))
        else:
            own = pathlib.PurePosixPath(source).parent
            for _ in range(len(module) - 1):
                own = own.parent
            edges.setdefault((source, (own / "__init__.py").as_posix()), line)
    return {k: v for k, v in edges.items() if k[0] != k[1]}, open_lines


CACHE = {}


def by_file(rows, source):
    if id(rows) not in CACHE:
        table = collections.defaultdict(list)
        for row in rows:
            table[row[0]].append(row)
        CACHE[id(rows)] = table
    return CACHE[id(rows)][source]


def judge(name, graph, gold_dir, component):
    want, open_lines = truth(gold_dir, name)
    ends = (".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".py")
    files = set(graph["files"])
    made = {(e[0], e[1]): e[2] for e in graph["edges"] if e[0].endswith(ends) and e[1].endswith(ends)}
    sources = {k[0] for k in want} | {s for s, _ in open_lines}
    want = {k: v for k, v in want.items() if k[0] in files and k[1] in files}
    right = sum(k in want for k in made)
    unjudged = {k for k, line in made.items() if k not in want and ((k[0], line) in open_lines or k[0] not in sources)}
    wrong = [k for k in made if k not in want and k not in unjudged]
    missed = [k for k in want if k not in made]
    lift = lambda edges: {(component[a], component[b]) for a, b in edges if a in component and b in component and component[a] != component[b]}
    parts, true_parts = lift(k for k in made if k not in unjudged), lift(want)
    return {"right": right, "wrong": len(wrong), "missed": len(missed), "unjudged": len(unjudged), "parts_right": len(parts & true_parts), "parts_wrong": len(parts - true_parts),
            "parts_missed": len(true_parts - parts), "parts_reversed": len({(b, a) for a, b in parts - true_parts} & true_parts)}, wrong, missed


def score(args):
    total = collections.Counter()
    rows = {}
    for row in json.load(open(args.corpus)):
        name = row["repo"].replace("/", "__")
        file = pathlib.Path(args.graphs) / f"{name}.json"
        if row["split"] != args.split or not file.exists():
            continue
        got, wrong, missed = judge(name, json.loads(file.read_text()), args.gold, row["component"])
        rows[name] = got
        total.update(got)
        if got["right"] + got["missed"] == 0:
            continue
        print(f"{name[:38]:39}", {k: v for k, v in got.items() if v}, *(["wrong", wrong[:args.show], "missed", missed[:args.show]] if args.show else []))
    for level in ("", "parts_"):
        r, w, m = total[level + "right"], total[level + "wrong"], total[level + "missed"]
        if r:
            print(level or "files", f"precision {100 * r / (r + w):.2f} recall {100 * r / (r + m):.2f} of {r + m}; unjudged {total['unjudged']}")
    if args.out:
        pathlib.Path(args.out).write_text(json.dumps(rows, indent=1))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(required=True)
    p = commands.add_parser("gold")
    for name in ("tools", "home", "out"):
        p.add_argument("--" + name, required=True)
    p.add_argument("--jobs", type=int, default=3)
    p.add_argument("--limit", type=int, default=400)
    p.set_defaults(run=gold)
    p = commands.add_parser("score")
    for name in ("corpus", "split", "graphs", "gold"):
        p.add_argument("--" + name, required=True)
    p.add_argument("--show", type=int, default=0)
    p.add_argument("--out")
    p.set_defaults(run=score)
    args = parser.parse_args()
    args.run(args)
