"""What each piece of Findex's cut is worth, on saved groupings and graphs: arch_ablate.py GROUPS_DIR GRAPHS_DIR
   (fresh projects) or arch_ablate.py GROUPS_DIR PROCESSED --academic. A Python twin of parts.rs; `product` must score as it does."""
import collections, csv, gzip, json, pathlib, sys

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import arch_metrics as metrics  # noqa: E402
from arch_report import interval, show  # noqa: E402


def cut(files, pairs, packages=(), gamma=0.8, gain=0.02, package_gain=0.05, hub=True, apart=True):
    folders = lambda f: [f[:i] for i, c in enumerate(f) if c == "/"]
    near = lambda f: f.rsplit("/", 1)[0] if "/" in f else ""
    degree = collections.Counter(x for pair in pairs for x in pair)
    children, own, size = collections.defaultdict(set), collections.defaultdict(list), collections.Counter()
    inside, flat, ends, own_ends = (collections.Counter() for _ in range(4))
    for f in files:
        above = ""
        size[""] += 1
        for d in folders(f):
            children[above].add(d)
            size[d] += 1
            above = d
        own[near(f)].append(f)
    total = 0.0
    for a, b in pairs:
        w = (degree[a] * degree[b]) ** -0.5 if hub else 1.0
        total += w
        for x, y in zip(["", *folders(a)], ["", *folders(b)]):
            if x != y:
                break
            inside[x] += w
        for f in (a, b):
            for d in ["", *folders(f)]:
                ends[d] += w
            own_ends[near(f)] += w
        if near(a) == near(b):
            flat[near(a)] += w
    total = total or 1e-300
    quality = lambda i, e: i / total - gamma * (e / (2 * total)) ** 2
    packages = {p for p in packages if p and size[p]}

    def best(d):
        whole = quality(inside[d], ends[d])
        if not children[d]:
            return whole, [(d, False)]
        value, parts = 0.0, []
        for c in sorted(children[d]):
            more, found = best(c)
            value, parts = value + more, parts + found
        if own[d]:
            value, parts = value + quality(flat[d], own_ends[d]), [*parts, (d, True)]
        in_package = any(d == p or d.startswith(p + "/") for p in packages)
        split = size[d] == len(files) and len(children[d]) > 1 or apart and sum(p != d and (not d or p.startswith(d + "/")) for p in packages) > 1
        return (value, parts) if split or value > whole + (package_gain if in_package else gain) else (whole, [(d, False)])

    chosen = best("")[1]
    whole = {d for d, loose in chosen if not loose}
    return {f: next((d for d in ["", *folders(f)] if d in whole), near(f) + "/*") for f in files}


def louvain(files, pairs):
    import networkx
    graph = networkx.Graph()
    graph.add_nodes_from(files)
    graph.add_edges_from(pairs)
    return {f: str(i) for i, group in enumerate(networkx.community.louvain_communities(graph, seed=42)) for f in group}


def connected(files, pairs):
    import networkx
    graph = networkx.Graph()
    graph.add_nodes_from(files)
    graph.add_edges_from(pairs)
    return {f: str(i) for i, group in enumerate(networkx.connected_components(graph)) for f in group}


WAYS = {
    "product": cut,
    "no dependencies (folders and packages)": lambda f, e, p: cut(f, [], p),
    "no package metadata": lambda f, e, p: cut(f, e),
    "packages not kept apart": lambda f, e, p: cut(f, e, p, apart=False),
    "hubs count fully": lambda f, e, p: cut(f, e, p, hub=False),
    "split at any gain": lambda f, e, p: cut(f, e, p, gain=0, package_gain=0),
    "plain modularity (gamma 1)": lambda f, e, p: cut(f, e, p, gamma=1.0),
    "gamma 0.6": lambda f, e, p: cut(f, e, p, gamma=0.6),
    "no folders: Louvain": lambda f, e, p: louvain(f, e),
    "no folders: connected components": lambda f, e, p: connected(f, e),
}


def main():
    groups, source, academic = pathlib.Path(sys.argv[1]), sys.argv[2], "--academic" in sys.argv
    rows = collections.defaultdict(dict)
    for path in sorted(groups.glob("*.json.gz")):
        name, saved = path.name.split(".")[0], json.load(gzip.open(path))
        if academic:
            csv.field_size_limit(10 ** 9)
            files, packages, edges = sorted(saved["truth"]), (), set()
            for r in csv.DictReader(open(f"{source}/{name}_deps.csv", errors="replace")):
                edges.add((r["Source_File"].replace("\\", "/"), r["Target_File"].replace("\\", "/")))
        else:
            graph = json.load(open(f"{source}/{name}.json"))
            files = sorted(f for f, test in zip(graph["files"], graph["tests"]) if not test)
            packages, edges = [p["dir"] for p in graph["packages"]], [(e[0], e[1]) for e in graph["edges"]]
        known = set(files)
        pairs = sorted({(min(a, b), max(a, b)) for a, b in edges if a in known and b in known and a != b})
        for way, run in WAYS.items():
            rows[way][name] = metrics.score(run(files, pairs, packages), saved["truth"])
        rows["product (Rust)"][name] = metrics.score(saved["groups"]["findex"], saved["truth"])
    print("| Variant | pair F1 | against product | ARI | MoJoFM | c2c | groups |\n|---|---:|---:|---:|---:|---:|---:|")
    base = rows["product"]
    for way, row in rows.items():
        mean = metrics.mean(list(row.values()))
        print(f"| {way} | {100 * mean['f1']:.1f} | {show(interval([row[n]['f1'] - base[n]['f1'] for n in base]), True)} | {100 * mean['ari']:.1f} | {100 * mean['mojofm']:.1f} | {100 * mean['c2c']:.1f} | {mean['groups']:.0f} |")


if __name__ == "__main__":
    main()
