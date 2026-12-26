"""Judges Findex's Rust edges by rust-analyzer's index: arch_scip.py REPO GRAPH.json INDEX.scip
or, for all: arch_scip.py REPOS GRAPHS INDEXES OUT.json

An edge is right when some name on its lines is defined in, or is the module of, the file it leads to. A `use`
statement that rust-analyzer binds to another file of the project is found when Findex has a right edge from it.
Build scripts and procedural macros are not run, so what they generate is unknown to both and left out."""
import collections, json, pathlib, re, sys


def varint(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        at += 1
        value |= (byte & 127) << shift
        if byte < 128:
            return value, at
        shift += 7


def fields(data):
    at = 0
    while at < len(data):
        key, at = varint(data, at)
        kind = key & 7
        if kind == 0:
            value, at = varint(data, at)
        elif kind == 2:
            size, at = varint(data, at)
            value, at = data[at:at + size], at + size
        else:
            size = 8 if kind == 1 else 4
            value, at = data[at:at + size], at + size
        yield key >> 3, value


def occurrences(path):
    """(file, line from 1, symbol, defines)"""
    for tag, document in fields(memoryview(pathlib.Path(path).read_bytes())):
        if tag != 2:
            continue
        name, found = "", []
        for tag, value in fields(document):
            if tag == 1:
                name = bytes(value).decode()
            elif tag == 2:
                line, symbol, roles = 0, "", 0
                for tag2, v in fields(value):
                    if tag2 == 1:
                        line = varint(v, 0)[0]
                    elif tag2 == 2:
                        symbol = bytes(v).decode()
                    elif tag2 == 3:
                        roles = v
                found.append((line + 1, symbol, bool(roles & 1)))
        yield name, found


STATEMENT = re.compile(r"^[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(use\s[^;]*;)", re.M)


def judge(root, graph, index):
    documents = dict(occurrences(index))
    home = {s: f for f, all_ in documents.items() for _, s, defines in all_ if defines and not s.startswith("local ")}
    known, tests = set(graph["files"]), {f for f, t in zip(graph["files"], graph["tests"]) if t}
    leads = collections.defaultdict(lambda: collections.defaultdict(set))
    for f, all_ in documents.items():
        for line, s, defines in all_:
            if s in home and home[s] != f and home[s] in known:
                leads[f][line].add(home[s])
    ours = collections.defaultdict(dict)
    for a, b, line, *_ in graph["edges"]:
        if a.endswith(".rs"):
            ours[a].setdefault(b, []).append(line)
    right = wrong = found = missed = unknown = 0
    bad, lost = [], []
    for a in sorted(ours):
        for b, lines in ours[a].items():
            if a not in documents or b not in documents:
                unknown += 1
            elif any(b in to for to in leads[a].values()):
                right += 1
            elif not documents[a]:
                unknown += 1
            else:
                wrong += 1
                bad.append((a, lines[0], b))
    for f in sorted(leads):
        if f not in known:
            continue
        text = (root / f).read_text("utf-8", "replace")
        for hit in STATEMENT.finditer(text):
            first = text.count("\n", 0, hit.start(1)) + 1
            last = first + hit[1].count("\n")
            to = set().union(*(leads[f].get(n, set()) for n in range(first, last + 1)))
            if to:
                # One edge stands for all statements between the same two files.
                ok = bool(to & set(ours[f]))
                found, missed = found + ok, missed + (not ok)
                if not ok:
                    lost.append((f, first, sorted(to)[:2]))
    return {"right": right, "wrong": wrong, "unknown": unknown, "found": found, "missed": missed}, bad, lost


def every(repos, graphs, indexes, out):
    rows = {}
    for index in sorted(pathlib.Path(indexes).glob("*.scip")):
        graph = pathlib.Path(graphs) / f"{index.stem}.json"
        if graph.is_file() and (pathlib.Path(repos) / index.stem).is_dir():
            rows[index.stem] = judge(pathlib.Path(repos) / index.stem, json.load(open(graph)), index)[0]
            print(index.stem, rows[index.stem])
    json.dump(rows, open(out, "w"), indent=1)


if __name__ == "__main__" and len(sys.argv) == 5 and sys.argv[4] != "-v":
    every(*sys.argv[1:])
elif __name__ == "__main__":
    result, bad, lost = judge(pathlib.Path(sys.argv[1]), json.load(open(sys.argv[2])), sys.argv[3])
    print(json.dumps(result))
    for row in (bad[:12] + ["--"] + lost[:12]) if "-v" in sys.argv else []:
        print(row, file=sys.stderr)
