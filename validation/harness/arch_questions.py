"""Architecture questions with key facts that no compared system had a hand in.

    arch_questions.py CORPUS.json REPOS GRAPHS GOLD OUT.json

Four kinds. `label`: the developers' own component labels (their labeler file is not in the snapshots); facts are the
folders they assign. `document`: sentences of the project's documents that describe one path, with the path taken out;
asked of snapshots without any document. `uses` / `used_by`: what a compiler or cargo says about packages. `whole`:
the folders of the declared packages. A fact is covered when the answer names that path or one below it.
GRAPHS is read for the list of source files and manifests only."""
import collections, hashlib, json, os, pathlib, re, subprocess, sys

sys.path.insert(0, str(pathlib.Path(__file__).parent))
from arch_deps import truth  # noqa: E402

MOST = 4


def order(repo, items, key=str):
    return sorted(items, key=lambda x: hashlib.sha256(f"{repo}|{key(x)}".encode()).hexdigest())


def above(path):
    parts = path.split("/")[:-1]
    return ["/".join(parts[: i + 1]) for i in range(len(parts))]


def heads(chosen, files):
    """The topmost folders that belong to a component whole (90 %), largest first, until they hold 80 % of it."""
    size, own = collections.Counter(a for f in files for a in above(f)), collections.Counter(a for f in chosen for a in above(f))
    pure = {d for d in own if own[d] >= 0.9 * size[d]}
    top = sorted((d for d in pure if not any(a in pure for a in above(d))), key=lambda d: (-own[d], d))
    out, held = [], 0
    for d in top:
        if held >= 0.8 * len(chosen):
            break
        out.append(d)
        held += own[d]
    return out if held >= 0.8 * len(chosen) and len(out) <= 5 else []


def label_words(label):
    label = re.sub(r"[^\x00-\x7f]", "", label).strip()
    label = re.sub(r"^(?:[A-Z]|(?:area|pkg|package|crate|component|comp|module|scope|app|dev|core|plugin|theme|integration|c|a|t)s?)\s*[-:/]\s*", "", label, flags=re.I)
    return re.sub(r"[-_:/.]+", " ", label).strip()


def labels(row, files):
    groups = collections.defaultdict(list)
    for f, label in row["component"].items():
        groups[label].append(f)
    out = []
    for label, chosen in groups.items():
        facts, words = heads(chosen, files), label_words(label)
        if len(chosen) >= 3 and facts and len(words) > 1:
            out.append({"kind": "label", "question": f"Which part of the project is responsible for {words}, and where does it live?", "facts": [[f] + ([f.rsplit("/", 1)[0]] if f.endswith(("/src", "/lib")) else []) for f in facts]})
    return out


SAID = re.compile(r"^\s*(?:[-*+]|\|)\s*\**\[?`([\w@.\-/]+)`\]?(?:\([^)]*\))?\**\s*(?:[-–—:|]|\s)+(.{20,300})$")


def documents(repo, root, files, folders):
    out, seen = [], set()
    for path in sorted(root.rglob("*.md")):
        if path.is_symlink() or not path.is_file() or path.stat().st_size > 400_000 or "node_modules" in path.parts or "CHANGELOG" in path.name.upper():
            continue
        base = path.parent.relative_to(root).as_posix()
        for line in path.read_text("utf-8", "replace").splitlines():
            hit = SAID.match(line)
            if not hit:
                continue
            written, said = hit[1].strip("/").removeprefix("./"), hit[2].split(" | ")[0].strip(" |")
            places = [p for p in ([written] if base == "." else [f"{base}/{written}", written]) if p in folders or p in files]
            said = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", said).replace("`", "").replace("**", "")
            if not places or places[0] in seen or "/" not in places[0] and places[0] in files:
                continue
            name = places[0].rsplit("/", 1)[-1].split(".")[0]
            if len(re.findall(r"[A-Za-z]{3,}", said)) < 5 or places[0] in said or re.search(rf"\b{re.escape(name)}\b", said, re.I):
                continue
            seen.add(places[0])
            out.append({"kind": "document", "question": said, "facts": [[places[0]]], "source": path.relative_to(root).as_posix()})
    return out


def unit_of(units):
    return lambda path: next((a for a in reversed(above(path) + [path]) if a in units), None)


def cargo(root):
    """Dependencies between workspace members as cargo reads the manifests; nothing is built."""
    call = subprocess.run(["cargo", "metadata", "--no-deps", "--offline", "--format-version", "1"], cwd=root, capture_output=True, text=True, timeout=60,
                          env={**os.environ, "RUSTUP_TOOLCHAIN": "stable"})  # never the one a project asks for: that would be downloaded
    if call.returncode:
        return None
    packages = json.loads(call.stdout)["packages"]
    inside = lambda p: pathlib.Path(p).resolve().relative_to(root.resolve()).as_posix()
    out = {}
    for p in packages:
        try:
            out[inside(pathlib.Path(p["manifest_path"]).parent)] = {inside(d["path"]) for d in p["dependencies"] if d.get("path") and d["kind"] is None}
        except ValueError:
            pass
    return out


def dependencies(repo, root, graph, gold):
    units = {p["dir"] for p in graph["packages"] if p["dir"]}
    needs, shown = collections.defaultdict(set), collections.defaultdict(set)
    tests = {f for f, t in zip(graph["files"], graph["tests"]) if t}
    known = set(graph["files"])
    if (root / "Cargo.toml").is_file() and (made := cargo(root)):
        for a, all_ in made.items():
            needs[a] |= {b for b in all_ if b != a}
    elif gold:
        if len(units) < 3:
            units = {a for f in known - tests for a in above(f)[:2] if len(above(f)) >= 2 and a.count("/") == 1}
        unit = unit_of(units)
        for a, b in gold:
            if b and a in known and b in known and a not in tests and b not in tests and unit(a) and unit(b) and unit(a) != unit(b):
                needs[unit(a)].add(unit(b))
                shown[unit(a), unit(b)].add(a)
    back = collections.defaultdict(set)
    for a, all_ in needs.items():
        for b in all_:
            back[b].add(a)
    out = []
    for kind, table, text in (("uses", needs, "Which other parts of the project does `{}` depend on?"), ("used_by", back, "Which parts of the project depend on `{}`?")):
        some = [{"kind": kind, "question": text.format(a), "subject": a, "facts": [[b] for b in sorted(all_)],
                 "proof": {b: sorted(shown.get((a, b) if kind == "uses" else (b, a), [])) for b in sorted(all_)}} for a, all_ in table.items() if 1 <= len(all_) <= 12]
        out += order(repo, some, lambda q: q["subject"])[:2]
    return out


def main():
    corpus, repos, graphs, gold, out = json.load(open(sys.argv[1])), *map(pathlib.Path, sys.argv[2:6])
    made = []
    for row in corpus:
        name = row["repo"].replace("/", "__")
        if not (graphs / f"{name}.json").is_file():
            continue
        graph, root = json.load(open(graphs / f"{name}.json")), repos / name
        files = set(graph["files"])
        folders = {a for f in files for a in above(f)}
        pairs = sorted(truth(gold, name)[0])
        all_ = order(name, labels(row, files), lambda q: q["question"])[:MOST] + order(name, documents(name, root, files, folders), lambda q: q["question"])[:MOST]
        all_ += dependencies(name, root, graph, pairs)
        declared = sorted({p["dir"] for p in graph["packages"] if p["dir"] and any(f.startswith(p["dir"] + "/") for f in files)})
        if 3 <= len(declared) <= 40:
            all_.append({"kind": "whole", "question": "", "facts": [[d] for d in declared]})
        made += [{"repo": name, "id": f"{name}#{i}", **q} for i, q in enumerate(all_)]
    json.dump(made, open(out, "w"), indent=1)
    print(collections.Counter(q["kind"] for q in made), len(made), "questions", len({q["repo"] for q in made}), "projects")


if __name__ == "__main__":
    main()
