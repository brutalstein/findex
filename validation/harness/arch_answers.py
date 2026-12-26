"""Asks each system the architecture questions and counts the key facts its answer names.

    arch_answers.py SYSTEM QUESTIONS.json OUT.jsonl key=value...

SYSTEM: `findex` (arch=<example binary>, repos=, plain=, db=), `findex-before` (bin=<earlier findex>, ...) or
`graphify` (graphs=, plain_graphs=; run with Graphify's Python). `plain` are the snapshots without documents.
Every answer is cut to the budget by one estimate, whichever system gave it. One line per question and budget."""
import gzip, json, os, pathlib, re, subprocess, sys, tempfile, time

BUDGETS = (500, 1000, 2000, 4000, 8000)
PATH = re.compile(r"[\w@.\-]+(?:/[\w@.\-\[\]()+$]+)+")


def tokens(text):
    """Findex's own estimate, for every system: words in sixes, signs in pairs, and never under a quarter of the bytes."""
    words = sum((len(w) + 5) // 6 for w in re.findall(r"\w+", text))
    signs = sum((len(s) + 1) // 2 for s in re.findall(r"[^\w\s]+", text))
    return max(words + signs + text.count("\n"), (len(text.encode()) + 3) // 4)


def cut(text, budget):
    if tokens(text) <= budget:
        return text
    out, used = [], 0
    for line in text.splitlines():
        used += tokens(line) + 1
        if used > budget:
            break
        out.append(line)
    return "\n".join(out)


def names(text, path):
    if "/" in path:
        return re.search(rf"(?<![\w/@-]){re.escape(path)}(?![\w-])", text) is not None
    return re.search(rf"(?<![\w/@.-]){re.escape(path)}/|`{re.escape(path)}`", text) is not None


def judge(question, text):
    hit = [any(names(text, f) for f in fact) for fact in question["facts"]]
    own = question.get("subject")
    paths = [p for p in dict.fromkeys(PATH.findall(text)) if not (own and (p + "/").startswith(own + "/"))]
    right = [any((p + "/").startswith(f + "/") for fact in question["facts"] for f in fact) for p in paths]
    out = {"facts": len(hit), "covered": sum(hit), "tokens": tokens(text), "paths": len(paths), "right": sum(right),
           "first": right.index(True) + 1 if True in right else None}
    if question.get("proof") and any(question["proof"].values()):
        proved = [bool(files) and any(names(text, f) for f in files) for files in question["proof"].values()]
        out["proved"], out["provable"] = sum(proved), sum(bool(f) for f in question["proof"].values())
    return out


LOADED = {}


def findex(question, budget, o):
    split = "plain" if question["kind"] == "document" else "repos"
    root = pathlib.Path(o[split]) / question["repo"]
    db = pathlib.Path(o["plain_db" if split == "plain" else "db"]) / f"{question['repo']}.sqlite3"
    if LOADED.get("at") != root:
        if LOADED:
            LOADED["run"].stdin.close()
        LOADED.update(at=root, run=subprocess.Popen([o["arch"], root, db, "ask"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True))
    if "texts" not in question:
        every = [int(b) for b in o["budgets"].split(",")] if "budgets" in o else BUDGETS
        LOADED["run"].stdin.write(f"{','.join(map(str, every))}\t{' '.join(question['question'].split())}\n")
        LOADED["run"].stdin.flush()
        question["ms"], texts = json.loads(LOADED["run"].stdout.readline())
        question["texts"] = dict(zip(every, texts))
    return question["texts"][budget]


def findex_before(question, budget, o):
    split = "plain" if question["kind"] == "document" else "repos"
    root = pathlib.Path(o[split]) / question["repo"]
    env = {**os.environ, "XDG_CACHE_HOME": str(pathlib.Path(o["home"]) / split)}
    call = [o["bin"], "overview"] if not question["question"] else [o["bin"], "context", question["question"], "--budget", str(budget)]
    return subprocess.run(call, cwd=root, env=env, capture_output=True, text=True, check=True).stdout


def graphify(question, budget, o):
    import networkx  # noqa: F401
    from graphify import serve
    folder = pathlib.Path(o["plain_graphs" if question["kind"] == "document" else "graphs"]) / question["repo"]
    if not question["question"]:
        return (folder / "GRAPH_REPORT.md").read_text("utf-8")
    if LOADED.get("at") != folder:
        with tempfile.TemporaryDirectory() as unpacked:
            path = pathlib.Path(unpacked) / "graph.json"
            path.write_bytes(gzip.open(folder / "graph.json.gz").read())
            LOADED.update(at=folder, graph=serve._load_graph(str(path)))
    return serve._query_graph_text(LOADED["graph"], question["question"], mode=o.get("mode", "bfs"), depth=int(o.get("depth", 2)), token_budget=budget)


def main():
    system, questions, out = sys.argv[1], json.load(open(sys.argv[2])), sys.argv[3]
    o = dict(a.split("=", 1) for a in sys.argv[4:])
    ask = {"findex": findex, "findex-before": findex_before, "graphify": graphify}[system]
    with open(out, "w") as sink:
        for question in questions:
            for budget in [int(b) for b in o["budgets"].split(",")] if "budgets" in o else BUDGETS:
                begun = time.perf_counter()
                try:
                    text, failed = ask(question, budget, o), None
                except Exception as error:
                    text, failed = "", repr(error)[:300]
                ms = question.get("ms") or (time.perf_counter() - begun) * 1e3
                row = {"id": question["id"], "kind": question["kind"], "budget": budget, "ms": round(ms, 1), "asked": tokens(text), **judge(question, cut(text, budget))}
                if failed:
                    row["failed"] = failed
                sink.write(json.dumps(row) + "\n")


if __name__ == "__main__":
    main()
