"""Groups the files of each project by every compared method and scores the groups against the developers' components.

    arch_group.py corpus CORPUS.json SPLIT GRAPHS GRAPHIFY OUT FINDEX_PARTS CUT_BINARY GRAPHIFY_SOURCE
    arch_group.py academic PROCESSED OUT CUT_BINARY GRAPHIFY_SOURCE NAME... [--sarif DIR]
    arch_group.py within OUT SYSTEM                    scores all again on the files SYSTEM placed, as the protocol asks for SARIF
    arch_group.py edges CORPUS.json SPLIT GRAPHS GRAPHIFY OUT

Fixed before the held-out projects were opened:
* `graphify` is Graphify's own result, code only. A file goes to the community that holds most of its symbols (the lower
  number on a tie); a file without a symbol in the graph is unassigned and counts as a group of its own.
* `graphify-same-graph` and `leiden` get the file graph Findex reads, tests left out, as Findex's own cut does.
* `folder-1` and `folder-2` cut paths at that depth below the folder all files share; `package` is the innermost manifest.
* No method is told the number of components, and none has a setting chosen on these projects.
`edges` writes Graphify's file dependencies in the form of `arch_graph`, so that the same judges read both: `imports`
are its import relations, `all` every relation between symbols of two files."""
import collections, gzip, json, pathlib, subprocess, sys

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import arch_metrics as metrics  # noqa: E402

SEED = 42


def folder(files, depth):
    split = [f.split("/")[:-1] for f in files]
    shared = 0
    while split and all(len(p) > shared for p in split) and len({p[shared] for p in split}) == 1:
        shared += 1
    return {f: "/".join(p[shared:][:depth]) or "." for f, p in zip(files, split)}


def package(files, packages):
    dirs = {p["dir"] for p in packages}
    def home(f):
        parts = f.split("/")[:-1]
        return next((d for n in range(len(parts), -1, -1) if (d := "/".join(parts[:n])) in dirs), "-")
    return {f: home(f) for f in files}


def undirected(files, edges):
    known = set(files)
    return sorted({(min(a, b), max(a, b)) for a, b in edges if a in known and b in known and a != b})


def leiden(files, pairs):
    import graspologic_native as native
    if not pairs:
        return {}
    return {f: str(c) for f, c in native.leiden(edges=[(a, b, 1.0) for a, b in pairs], starting_communities=None, resolution=1.0, randomness=0.001,
                                                iterations=2, use_modularity=True, seed=SEED, trials=1)[1].items()}


def graphify_cluster(files, pairs):
    import networkx
    from graphify.cluster import cluster
    graph = networkx.Graph()
    graph.add_nodes_from(files)
    graph.add_edges_from(pairs, weight=1.0)
    return {f: str(c) for c, members in cluster(graph).items() for f in members}


def graphify_native(path):
    count = collections.defaultdict(collections.Counter)
    for node in json.load(gzip.open(path))["nodes"]:
        if node.get("source_file") and node.get("community") is not None:
            count[node["source_file"].replace("\\", "/")][int(node["community"])] += 1
    return {f: str(min(c, key=lambda k: (-c[k], k))) for f, c in count.items()}


def cut(binary, files, pairs):
    return json.loads(subprocess.run([binary, "cut"], input=json.dumps([files, pairs]), capture_output=True, text=True, check=True).stdout)


def save(out, name, made, truth):
    out.mkdir(parents=True, exist_ok=True)
    keep = {system: {f: g for f, g in groups.items() if f in truth} for system, groups in made.items()}
    with gzip.open(out / f"{name}.json.gz", "wt") as sink:
        json.dump({"truth": truth, "groups": keep}, sink, sort_keys=True)
    return {system: metrics.score(groups, truth) for system, groups in keep.items()}


def table(rows):
    systems = list(dict.fromkeys(s for row in rows.values() for s in row))
    for system in systems:
        some = metrics.mean([row[system] for row in rows.values() if system in row])
        print(f"{system:20} n={sum(system in r for r in rows.values()):2}", " ".join(f"{k}={some[k] * (1 if 'groups' in k else 100):.1f}" for k in ("mojofm", "ari", "a2a", "c2c", "precision", "recall", "f1", "assigned", "groups")))


def corpus(args):
    listed, split, graphs, rival, out, parts, binary, source = args
    sys.path.insert(0, source)
    rows = {}
    for row in json.load(open(listed)):
        name = row["repo"].replace("/", "__")
        if row["split"] != split or not (pathlib.Path(graphs) / f"{name}.json").is_file():
            continue
        graph = json.load(open(pathlib.Path(graphs) / f"{name}.json"))
        files = sorted(f for f, test in zip(graph["files"], graph["tests"]) if not test)
        pairs = undirected(files, [(e[0], e[1]) for e in graph["edges"]])
        made = {"findex": json.load(open(pathlib.Path(parts) / f"{name}.json"))["parts"], "graphify": {}, "graphify-same-graph": graphify_cluster(files, pairs),
                "leiden": leiden(files, pairs), "folder-1": folder(files, 1), "folder-2": folder(files, 2), "package": package(files, graph["packages"])}
        native = pathlib.Path(rival) / name / "graph.json.gz"
        if native.is_file():
            made["graphify"] = graphify_native(native)
        rows[name] = save(pathlib.Path(out), name, made, row["component"])
    json.dump(rows, open(pathlib.Path(out) / "scores.json", "w"), indent=1, sort_keys=True)
    table(rows)


def academic(args):
    import csv
    csv.field_size_limit(10 ** 9)
    sarif = pathlib.Path(args[args.index("--sarif") + 1]) if "--sarif" in args else None
    processed, out, binary, source, *names = args[:args.index("--sarif")] if sarif else args
    sys.path.insert(0, source)
    rows = {}
    for name in names:
        truth, edges = {}, set()
        for r in csv.DictReader(open(f"{processed}/{name}.csv", errors="replace")):
            if r["Module"] and r["Module"] != "nan":
                truth.setdefault(r["File"].replace("\\", "/"), r["Module"])
        for r in csv.DictReader(open(f"{processed}/{name}_deps.csv", errors="replace")):
            edges.add((r["Source_File"].replace("\\", "/"), r["Target_File"].replace("\\", "/")))
        files = sorted(truth)
        pairs = undirected(files, edges)
        made = {"findex": cut(binary, files, pairs), "graphify-same-graph": graphify_cluster(files, pairs), "leiden": leiden(files, pairs),
                "folder-1": folder(files, 1), "folder-2": folder(files, 2)}
        if sarif and (sarif / f"{name}.json").is_file():
            made["sarif"] = json.load(open(sarif / f"{name}.json"))
        rows[name] = save(pathlib.Path(out), name, made, truth)
    json.dump(rows, open(pathlib.Path(out) / "scores.json", "w"), indent=1, sort_keys=True)
    table(rows)
    for name, row in rows.items():
        print(name, {s: [round(100 * v[k]) for k in ("mojofm", "a2a", "c2c", "ari")] for s, v in row.items()})


def within(args):
    out, system = pathlib.Path(args[0]), args[1]
    rows = {}
    for path in sorted(out.glob("*.json.gz")):
        saved = json.load(gzip.open(path))
        if system in saved["groups"]:
            truth = {f: g for f, g in saved["truth"].items() if f in saved["groups"][system]}
            rows[path.name.split(".")[0]] = {s: metrics.score({f: g for f, g in groups.items() if f in truth}, truth) for s, groups in saved["groups"].items()}
    json.dump(rows, open(out / f"scores-{system}.json", "w"), indent=1, sort_keys=True)
    table(rows)


def edges(args):
    listed, split, graphs, rival, out = args
    for row in json.load(open(listed)):
        name = row["repo"].replace("/", "__")
        native = pathlib.Path(rival) / name / "graph.json.gz"
        if row["split"] != split or not native.is_file():
            continue
        base = json.load(open(pathlib.Path(graphs) / f"{name}.json"))
        graph = json.load(gzip.open(native))
        home = {n["id"]: (n.get("source_file") or "").replace("\\", "/") for n in graph["nodes"]}
        for kind in ("imports", "all"):
            found = {}
            for link in graph["links"]:
                a, b = home.get(link["source"]), home.get(link["target"])
                if a and b and a != b and (kind == "all" or link["relation"] in ("imports", "imports_from", "re_exports")):
                    line = str(link.get("source_location") or "L0").lstrip("L").split("-")[0]
                    found.setdefault((a, b), int(line) if line.isdigit() else 0)
            place = pathlib.Path(out) / kind
            place.mkdir(parents=True, exist_ok=True)
            json.dump({**base, "edges": [[a, b, line, "import", []] for (a, b), line in sorted(found.items())]}, open(place / f"{name}.json", "w"))


if __name__ == "__main__":
    {"corpus": corpus, "academic": academic, "edges": edges, "within": within}[sys.argv[1]](sys.argv[2:])
