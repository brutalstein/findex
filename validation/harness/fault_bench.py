#!/usr/bin/env python3
"""Ranks functions for an issue with several systems and scores them against the functions its fix changed.

    python validation/harness/fault_bench.py run   --home DIR --split dev --system bm25 --system findex=PATH
    python validation/harness/fault_bench.py score --home DIR --split dev --system bm25 --system findex --against swerank

Every system reads the same snapshot and issue text and ranks the same units (fault_corpus.py). `run` keeps the first 100 units of
every issue under DIR/runs, `score` reads them with the labels, which no system is ever given. `swerank` is run by fault_rivals.py.
An issue counts when its fix changes at least one function that exists in the snapshot; the others are counted, not scored.
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
import gzip
import json
import math
from pathlib import Path
import random
import re
import subprocess
import time

from fault_corpus import key, load

KEEP = 100
CUTS = (1, 5, 10, 20)
WORD = re.compile(r"[A-Za-z]+|\d+")
CAMEL = re.compile(r"[A-Z]+(?=[A-Z][a-z])|[A-Z]?[a-z]+|[A-Z]+|\d+")


def words(text: str) -> list[str]:
    return [part.lower() for part in CAMEL.findall(text)]


def bodies(tree: Path, cut: dict):
    """(path, first, last, name), text of every unit, in path and line order."""
    for path, units in cut.items():
        lines = (tree / path).read_text(encoding="utf-8-sig", errors="replace").split("\n")
        for first, last, name, *_ in units:
            yield (path, first, last, name), "\n".join(lines[first - 1:last])


# ---------------------------------------------------------------- systems

def bm25(tree: Path, row: dict, exe: str | None) -> list:
    """Every unit as a document of its name and text; k1 = 1.2, b = 0.75."""
    units, bags = [], []
    for unit, text in bodies(tree, row["units"]):
        units.append(unit)
        bags.append(Counter(words(f"{unit[0]} {unit[3]} {text}")))
    asked = Counter(words(row["issue"]))
    lengths = [sum(b.values()) for b in bags]
    mean, n = sum(lengths) / max(1, len(lengths)), len(units)
    found = Counter(w for b in bags for w in asked if w in b)
    idf = {w: math.log(1 + (n - c + 0.5) / (c + 0.5)) for w, c in found.items()}
    scores = [sum(idf[w] * b[w] * 2.2 / (b[w] + 1.2 * (0.25 + 0.75 * length / mean)) for w in idf if w in b) for b, length in zip(bags, lengths)]
    order = sorted(range(n), key=lambda i: (-scores[i], units[i]))
    return [[*units[i], round(scores[i], 4)] for i in order[:KEEP]]


def environment(home: Path, tag: str, split: str, name: str) -> dict:
    import os
    state = home / "state" / tag / split / key(name)
    state.mkdir(parents=True, exist_ok=True)
    return {"PATH": os.environ["PATH"], "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state), "HOME": str(state)}


def matched(rows: list, cut: dict) -> list:
    """Findex's functions as units: the unit of the same name whose lines they share, else the innermost unit around their first line."""
    out, seen = [], set()
    for path, first, last, name, score in rows:
        spans = cut.get(path, [])
        same = [u for u in spans if u[2].split(".")[-1] == name.split(".")[-1] and u[0] <= last and first <= u[1]]
        best = min(same, key=lambda u: abs(u[0] - first) + abs(u[1] - last), default=None) or max((u for u in spans if u[0] <= first <= u[1]), key=lambda u: u[0], default=None)
        if best and (path, best[0], best[1]) not in seen:
            seen.add((path, best[0], best[1]))
            out.append([path, *best[:3], score])
    return out


def locate(tree: Path, row: dict, exe: str, env: dict) -> tuple[list, dict]:
    """The shipped command, asked the way a person would."""
    subprocess.run([exe, "index"], cwd=tree, env=env, check=True, capture_output=True)
    started = time.perf_counter()
    got = subprocess.run([exe, "locate", "--json", "--limit", str(KEEP), "-"], cwd=tree, env=env, input=row["issue"].encode(), check=True, capture_output=True)
    answer = json.loads(got.stdout)
    found = [[f["path"], f["start_line"], f["end_line"], f["name"], f["score"]] for f in answer["functions"]]
    return matched(found, row["units"]), {"ms": round(1000 * (time.perf_counter() - started), 1), "raw": found[:20]}


def one(job: tuple) -> str:
    home, split, row, system, exe, tag = job
    out = home / "runs" / split / tag / (key(row["id"]) + ".json")
    if out.exists():
        return ""
    tree = home / "trees" / split / key(row["id"])
    started, more = time.perf_counter(), {}
    try:
        if system == "bm25":
            ranked = bm25(tree, row, exe)
        else:
            ranked, more = locate(tree, row, exe, environment(home, tag, split, row["id"]))
    except Exception as error:  # noqa: BLE001 - an issue a system fails on scores zero and is reported
        ranked, more = [], {"error": (str(error) + str(getattr(error, "stderr", b"") or b"")[-300:])[:500]}
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps({"id": row["id"], "seconds": round(time.perf_counter() - started, 3), **more, "ranked": ranked}))
    return f"{tag} {row['id']}: {more['error']}" if "error" in more else ""


# ---------------------------------------------------------------- scoring

def grade(ranked: list, wanted: set) -> dict:
    """Metrics of one issue. `all@k`, SWERank's and LocAgent's Acc@k: every changed function is among the first k."""
    hits = [int(tuple(u[:3]) in wanted) for u in ranked[:KEEP]]
    out = {}
    for k in CUTS:
        found = sum(hits[:k])
        ideal = sum(1 / math.log2(i + 2) for i in range(min(k, len(wanted))))
        precision, recall = found / k, found / len(wanted)
        out |= {f"hit@{k}": float(found > 0), f"recall@{k}": recall, f"precision@{k}": precision, f"f1@{k}": 2 * precision * recall / (precision + recall) if found else 0.0,
                f"all@{k}": float(found == len(wanted)), f"ndcg@{k}": sum(h / math.log2(i + 2) for i, h in enumerate(hits[:k])) / ideal}
    out["mrr"] = next((1 / (i + 1) for i, h in enumerate(hits) if h), 0.0)
    out["pool"] = sum(hits) / len(wanted)
    files = {w[0] for w in wanted}
    first = list(dict.fromkeys(u[0] for u in ranked))
    out |= {f"file_hit@{k}": float(any(f in files for f in first[:k])) for k in (1, 5)}
    return out


def mean(rows: list[dict], name: str) -> float:
    return sum(r[name] for r in rows) / max(1, len(rows))


def compare(a: dict, b: dict, repo: dict, name: str) -> list:
    """a - b with a 95% interval from resampling repositories."""
    groups: dict = defaultdict(list)
    for i in a:
        groups[repo[i]].append(a[i][name] - b[i][name])
    sums = [(sum(v), len(v)) for v in groups.values()]
    rng, drawn = random.Random(20261225), []
    for _ in range(4000):
        pick = rng.choices(sums, k=len(sums))
        drawn.append(sum(s for s, _ in pick) / sum(n for _, n in pick))
    drawn.sort()
    return [round(100 * x, 1) for x in (sum(s for s, _ in sums) / sum(n for _, n in sums), drawn[100], drawn[3899])]


SHOWN = ("hit@1", "hit@5", "hit@10", "hit@20", "recall@5", "recall@10", "recall@20", "all@5", "all@10", "mrr", "ndcg@10", "pool", "file_hit@1", "file_hit@5")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("run", "score"))
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", action="append", required=True)
    parser.add_argument("--system", action="append", required=True, help="NAME, or NAME=PATH of a Findex executable")
    parser.add_argument("--against")
    parser.add_argument("--limit", type=int)
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    home = args.home.resolve()
    systems = [(s.split("=", 1) + [None])[:2] for s in args.system]
    if args.command == "run":
        for split in args.split:
            jobs = [(home, split, row, "bm25" if name == "bm25" else "findex", exe and str(Path(exe).resolve()), name)
                    for name, exe in systems for row in load(home, split)[:args.limit]]
            with ProcessPoolExecutor(args.workers) as pool:
                for line in pool.map(one, jobs):
                    if line:
                        print(line)
        return 0
    results, repo, language, left = defaultdict(dict), {}, {}, Counter()
    for split in args.split:
        for row in load(home, split)[:args.limit]:
            wanted = {tuple(f[:3]) for f in row["truth"]["functions"]}
            if not wanted:
                left["no existing function changed"] += 1
                continue
            for name, _ in systems:
                path = home / "runs" / split / name / (key(row["id"]) + ".json")
                if not path.exists():
                    left[f"{name} not run"] += 1
                    continue
                results[name][row["id"]] = grade(json.loads(path.read_text())["ranked"], wanted)
            repo[row["id"]], language[row["id"]] = row["repo"].lower(), row["language"]
    common = set.intersection(*(set(r) for r in results.values()))
    print("scored", len(common), "issues of", len({repo[i] for i in common}), "repositories; left out:", dict(left))
    out: dict = {"issues": len(common), "left_out": dict(left), "systems": {}, "differences": {}, "rows": {n: {i: r[i] for i in sorted(common)} for n, r in results.items()}}
    print(f"{'':24}", *[f"{n:>9}" for n in SHOWN])
    for part in ("all", "macro", *sorted({language[i] for i in common})):
        for name, _ in systems:
            chosen = [i for i in common if part in ("all", "macro") or language[i] == part]
            if part == "macro":
                by = defaultdict(list)
                for i in chosen:
                    by[repo[i]].append(results[name][i])
                rows = [{n: mean(v, n) for n in v[0]} for v in by.values()]
            else:
                rows = [results[name][i] for i in chosen]
            got = {n: round(100 * mean(rows, n), 1) for n in rows[0]}
            out["systems"].setdefault(name, {})[part] = got
            print(f"{part[:10]:10} {name:13}", *[f"{got[n]:9.1f}" for n in SHOWN])
    if args.against:
        for name, _ in systems:
            if name != args.against:
                rows = {n: compare({i: results[name][i] for i in sorted(common)}, results[args.against], repo, n) for n in SHOWN}
                out["differences"][f"{name} - {args.against}"] = rows
                print(f"{name} - {args.against}:", *[f"{n} {d:+.1f} [{lo:+.1f}, {hi:+.1f}]" for n, (d, lo, hi) in rows.items() if n in ("hit@1", "hit@5", "recall@10", "recall@20", "all@10", "mrr")])
    if args.out:
        args.out.write_text(json.dumps(out, indent=1))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
