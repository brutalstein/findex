"""Projects whose own developers say which files belong to which component.

Many projects tell a bot which label a pull request gets: `.github/labeler.yml` maps names of components to path patterns.
Nobody wrote these for an architecture tool, and no tool measured here reads them. This script turns such files into
reference components.

  arch_corpus.py draw --cand DIR --trees DIR --used FILE --out corpus.json    pick projects, split by hash
  arch_corpus.py fetch --corpus corpus.json --home DIR                        download the snapshots, without the labels
"""
import argparse
import collections
import concurrent.futures
import hashlib
import io
import json
import pathlib
import re
import subprocess
import tarfile
import tempfile
import urllib.request

import yaml

LANGUAGES = {"Python", "TypeScript", "JavaScript", "Rust"}
CODE = (".py", ".pyi", ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".rs")
# Labels that say what kind of change it is, not which part of the project it touches.
KIND = re.compile(
    r"\b(docs?|documentation|readme|tests?|testing|specs?|e2e|ci|cd|ci/cd|cicd|github|actions?|workflows?|builds?|deps|dependenc(y|ies)|lock(file)?|"
    r"config(uration)?s?|chores?|release|changelog|changes?|size|bug|fix|feature|enhancement|breaking|refactor|style|lint(ing)?|meta|repo|root|misc|others?|"
    r"python|py|javascript|js|typescript|ts|rust|css|html|scss|java|go|c\+\+|shell|bash|docker|nix|sql|code|source|src|"
    r"translations?|i18n|l10n|locali[sz]ation|examples?|samples?|demos?|benchmarks?|perf(ormance)?|tooling|scripts?|infra(structure)?|"
    r"maintenance|internal|skip.*|no[- ].*|needs?.*|do[- ]not.*|risk.*|review.*|priority.*|language.*|lang.*|semver.*|major|minor|patch|assets?)\b", re.I)
TESTS = re.compile(r"(^|/)(tests?|testing|__tests__|spec|specs|e2e|fixtures?|__mocks__|mocks?|examples?|samples?|demos?|docs?|benches|benchmarks?|"
                   r"vendor|vendored|third_party|node_modules|dist|build|generated|migrations|stories)/|(^|/)(test_|conftest)|(_test|\.test|\.spec|\.stories|\.d|\.min)\.[a-z]+$", re.I)


def regex(glob):
    out, i = "", 0
    while i < len(glob):
        c = glob[i]
        if glob.startswith("**/", i):
            out, i = out + "(?:.*/)?", i + 3
        elif glob.startswith("**", i):
            out, i = out + ".*", i + 2
        elif c == "*":
            out, i = out + "[^/]*", i + 1
        elif c == "?":
            out, i = out + "[^/]", i + 1
        elif c in "{" and "}" in glob[i:]:
            j = glob.index("}", i)
            out, i = out + "(?:" + "|".join(regex(p) for p in glob[i + 1:j].split(",")) + ")", j + 1
        else:
            out, i = out + re.escape(c), i + 1
    return out


def globs(node):
    """The patterns that give a label; `all` patterns and exclusions make a rule too fine to use, except `!` ones."""
    if isinstance(node, str):
        yield node
    elif isinstance(node, list):
        for child in node:
            yield from globs(child)
    elif isinstance(node, dict):
        for key, child in node.items():
            if key in ("changed-files", "any", "any-glob-to-any-file", "all"):
                yield from globs(child)


def rules(text):
    try:
        data = yaml.safe_load(text)
    except (yaml.YAMLError, ValueError, RecursionError):
        return {}
    out = {}
    for label, node in (data or {}).items() if isinstance(data, dict) else ():
        label = str(label)
        if KIND.search(re.sub(r"^[^:/]*[:/]\s*", "", label)):
            continue
        found = list(globs(node))
        yes = [g.lstrip("./") if g.startswith("./") else g for g in found if not g.startswith("!")]
        no = [g[1:] for g in found if g.startswith("!")]
        if yes:
            out[label] = (re.compile("(?:" + "|".join(regex(g) for g in yes) + r")\Z"),
                          re.compile("(?:" + "|".join(regex(g) for g in no) + r")\Z") if no else None)
    return out


def components(text, paths):
    """Component of each code file. Where several labels fit, the one that covers least is meant."""
    fits = collections.defaultdict(list)
    for label, (yes, no) in rules(text).items():
        files = [p for p in paths if yes.match(p) and not (no and no.match(p))]
        for path in files:
            fits[path].append((len(files), label))
    member = {path: min(found)[1] for path, found in fits.items()}
    size = collections.Counter(member.values())
    return {p: c for p, c in member.items() if size[c] >= 2}


def source(path):
    return path.endswith(CODE) and not TESTS.search(path)


def draw(args):
    used = {line.strip().lower() for line in open(args.used)}
    owners = collections.Counter()
    rows, why = [], collections.Counter()
    for meta in sorted(pathlib.Path(args.cand).glob("*.json")):
        try:
            info = json.loads(meta.read_text())
        except json.JSONDecodeError:
            why["no metadata"] += 1
            continue
        text = meta.with_suffix(".yml")
        if "r" not in info or info["fork"] or info["lang"] not in LANGUAGES or not text.exists():
            why["fork, other language or no file"] += 1
            continue
        if info["r"].lower() in used:
            why["used in an earlier phase"] += 1
            continue
        if info["stars"] < 100 or not info["lic"] or info["lic"] == "NOASSERTION" or info["size"] > 400_000:
            why["under 100 stars, no licence or above 400 MB"] += 1
            continue
        found = rules(text.read_text(errors="replace"))
        if len(found) < 4:
            why["fewer than 4 components named"] += 1
            continue
        rows.append((info, text.read_text(errors="replace")))

    def tree(row):
        info, _ = row
        file = pathlib.Path(args.trees) / (info["r"].replace("/", "__") + ".json")
        if not file.exists():
            with tempfile.TemporaryDirectory() as tmp:
                clone = ["git", "clone", "-q", "--depth", "1", "--filter=blob:none", "--no-checkout", f"https://github.com/{info['r']}", tmp]
                if subprocess.run(clone, capture_output=True, timeout=100).returncode:
                    return None
                git = lambda *a: subprocess.run(["git", "-C", tmp, *a], capture_output=True, text=True, check=True).stdout
                file.write_text(json.dumps({"sha": git("rev-parse", "HEAD").strip(), "paths": git("ls-tree", "-r", "-z", "--name-only", "HEAD").split("\0")[:-1]}))
        return json.loads(file.read_text())

    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        trees = list(pool.map(tree, rows))
    out = []
    for (info, text), data in zip(rows, trees):
        if not data:
            why["cannot be cloned"] += 1
            continue
        paths = [p for p in data["paths"] if source(p)]
        member = components(text, paths)
        size = collections.Counter(member.values())
        if len(paths) > 6000 or len(paths) < 40:
            why["under 40 or above 6,000 source files"] += 1
        elif len(size) < 4 or len(member) < 30 or len(member) < 0.4 * len(paths) or max(size.values()) > 0.7 * len(member):
            why["labels cover under 40%, under 4 parts, or one part has 70%"] += 1
        elif owners[info["r"].split("/")[0]] >= 2:
            why["third project of one owner"] += 1
        else:
            owners[info["r"].split("/")[0]] += 1
            half = int(hashlib.sha256(info["r"].lower().encode()).hexdigest(), 16) % 5
            out.append({"repo": info["r"], "sha": data["sha"], "language": info["lang"], "license": info["lic"], "files": len(paths), "labelled": len(member),
                        "parts": len(size), "split": "dev" if half < 2 else "held", "component": member})
    pathlib.Path(args.out).write_text(json.dumps(out, indent=1))
    print(dict(why))
    for split in ("dev", "held"):
        these = [r for r in out if r["split"] == split]
        print(split, len(these), dict(collections.Counter(r["language"] for r in these)), "files", sorted(r["files"] for r in these), "parts", sorted(r["parts"] for r in these))


def fetch(args):
    def one(row):
        root = pathlib.Path(args.home) / row["split"] / row["repo"].replace("/", "__")
        if root.exists():
            return row["repo"], "kept"
        with urllib.request.urlopen(f"https://codeload.github.com/{row['repo']}/tar.gz/{row['sha']}", timeout=100) as reply:
            data = reply.read()
        part = root.with_name(root.name + ".part")
        with tarfile.open(fileobj=io.BytesIO(data)) as tar:
            for entry in tar:
                name = entry.name.split("/", 1)[-1]
                # The labels, and who owns what, are the answer: no system sees them.
                if not entry.isfile() or entry.size > 2_000_000 or ".." in name.split("/") or re.search(r"(^|/)(labeler\.ya?ml|CODEOWNERS)$", name):
                    continue
                target = part / name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(tar.extractfile(entry).read())
        part.rename(root)
        return row["repo"], len(data)

    rows = [r for r in json.load(open(args.corpus)) if args.split in (None, r["split"])]
    with concurrent.futures.ThreadPoolExecutor(6) as pool:
        for name, state in pool.map(one, rows):
            print(name, state)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(required=True)
    p = commands.add_parser("draw")
    for name in ("cand", "trees", "used", "out"):
        p.add_argument("--" + name, required=True)
    p.set_defaults(run=draw)
    p = commands.add_parser("fetch")
    p.add_argument("--corpus", required=True)
    p.add_argument("--home", required=True)
    p.add_argument("--split")
    p.set_defaults(run=fetch)
    args = parser.parse_args()
    args.run(args)
