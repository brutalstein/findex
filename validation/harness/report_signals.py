"""Signals and weights for issue reports, on the development half of explore_bench.py only.

Indexes each dev issue's tree once (kept under WORK/explore/index, reused while the index format stays the same),
reads the signals the Rust code computes, and fits the `report` weights of ranker_weights.rs with the loss of
fit_ranker.py. Scores are cross-validated over repositories. Test issues are never opened here.
Usage: report_signals.py [--write] [--ablate] | --regions 8000   (build with `cargo build --release --examples` first)
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import re
import shutil
import subprocess

import numpy as np
import torch

from common import REPO, isolated_env
from explore_bench import HOME, SPLIT, digest, load, materialize, score, task_text
from fit_ranker import BUILD, L2, OUT
from semble_bench import MODELS

FOLDS = 8
# Issues of one repository share their code; more of them would mostly repeat it, and an index can take 200 MB.
PER_REPO = 5


def tools():
    home = HOME / "signals"
    for name in ("lexical", "model"):
        (home / name).mkdir(parents=True, exist_ok=True)
        for example in ("rank_signals.exe", "context_at.exe"):
            shutil.copy2(BUILD / "examples" / example, home / name / example)
        shutil.copy2(BUILD / "findex.exe", home / name / "findex.exe")
    if not (home / "model" / "findex-model").exists():
        shutil.copytree(MODELS / "blink-code-16M-int8", home / "model" / "findex-model")
    return home


def each(work, workers: int) -> list[dict]:
    """`work` on every issue; a tree Windows cannot hold is named and left out."""
    def one(job: tuple[str, str]) -> dict | None:
        try:
            return work(*job)
        except (RuntimeError, subprocess.SubprocessError) as error:
            print(f"left out {job[1]}: {error}"[:200], flush=True)
            return None

    with ThreadPoolExecutor(workers) as pool:
        return [row for row in pool.map(one, jobs()) if row]


def jobs() -> list[tuple[str, str]]:
    dev = json.loads(SPLIT.read_text(encoding="utf-8"))["dev"]
    return [(repo, name) for repo, names in dev.items() for name in names[:PER_REPO]]


def index_of(home, repo: str, name: str, commit: str):
    """The database of one issue's tree, built with the model so that both modes can read it."""
    database = HOME / "index" / f"{digest(name)[:12]}.sqlite3"
    if not database.exists():
        if shutil.disk_usage(HOME).free < 6e9:
            raise RuntimeError("less than 6 GB free")
        place = HOME / "index" / digest(name)[:12]
        shutil.rmtree(place, ignore_errors=True)
        try:
            materialize(repo, commit, place / "t")
            subprocess.run([str(home / "model" / "findex.exe"), "index"], cwd=place / "t", check=True, capture_output=True,
                           env=isolated_env(place / "s"), timeout=900)
            found = next((place / "s").rglob("index.sqlite3"))
            database.parent.mkdir(exist_ok=True)
            subprocess.run(["python", "-c", "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); "
                            "c.execute('pragma wal_checkpoint(truncate)')", str(found)], check=True)
            shutil.move(found, database)
        finally:
            shutil.rmtree(place, ignore_errors=True)
    return database


def collect(workers: int) -> list[dict]:
    issues, truth = load()
    home = tools()

    def one(repo: str, name: str) -> dict:
        database = index_of(home, repo, name, issues[name]["base_commit"])
        row = {"id": name, "repo": repo, "targets": truth[name]["main_files"]}
        for mode in ("lexical", "model"):
            done = subprocess.run([str(home / mode / "rank_signals.exe"), str(database)], capture_output=True, check=True,
                                  input=json.dumps(task_text(issues[name])), text=True, encoding="utf-8")
            files = json.loads(done.stdout)
            row[mode] = {"files": [f for f, _ in files], "signals": np.array([s for _, s in files], np.float32),
                         "relevant": np.array([f in row["targets"] for f, _ in files], bool)}
        return row

    return each(one, workers)


def regions(workers: int, budget: int) -> None:
    """The benchmark's own metrics for whole answers, on the kept indexes; ranking weights are those compiled in."""
    issues, truth = load()
    home = tools()

    def one(repo: str, name: str) -> dict:
        database = index_of(home, repo, name, issues[name]["base_commit"])
        tree = HOME / "trees" / digest(name)[:12]
        out = {"repo": repo, "id": name}
        try:
            materialize(repo, issues[name]["base_commit"], tree)
            for mode in ("lexical", "model"):
                done = subprocess.run([str(home / mode / "context_at.exe"), str(tree), str(database), str(budget)], check=True,
                                      capture_output=True, input=task_text(issues[name]), text=True, encoding="utf-8")
                report = json.loads(done.stdout)
                shown = [[e["path"], e["line"], e["end_line"]] for e in report["evidence"]]
                files = list(dict.fromkeys(report["ranked"] + [r[0] for r in shown]))
                out[mode] = {**score({"regions": shown, "files": files}, truth[name], tree), "tokens": report["used_tokens"]}
        finally:
            shutil.rmtree(tree, ignore_errors=True)
        return out

    rows = each(one, workers)
    for mode in ("lexical", "model"):
        print(mode, {k: round(sum(r[mode][k] for r in rows) / len(rows), 3) for k in rows[0][mode]})


def tensors(rows: list[dict], mode: str):
    longest = max(len(r[mode]["files"]) for r in rows)
    width = max(r[mode]["signals"].shape[-1] for r in rows)
    x, y = torch.zeros(len(rows), longest, width), torch.zeros(len(rows), longest)
    mask = torch.zeros(len(rows), longest, dtype=torch.bool)
    for i, row in enumerate(rows):
        n = len(row[mode]["files"])
        if n:
            x[i, :n], y[i, :n] = torch.from_numpy(row[mode]["signals"]), torch.from_numpy(row[mode]["relevant"]).float()
            mask[i, :n] = True
    return x, y, mask


def fit(x, y, mask, l2: float = L2, steps: int = 300) -> torch.Tensor:
    used = y.sum(1) > 0
    x, y, mask = x[used], y[used], mask[used]
    weights = torch.zeros(x.shape[2], requires_grad=True)
    optimizer = torch.optim.Adam([weights], lr=0.05)
    for _ in range(steps):
        logits = torch.log_softmax((x @ weights).masked_fill(~mask, -1e9), 1).masked_fill(~mask, 0)
        loss = -((logits * y).sum(1) / y.sum(1)).mean() + l2 * (weights**2).sum()
        optimizer.zero_grad()
        loss.backward()
        optimizer.step()
    return weights.detach()


def ranks(row: dict, mode: str, weights) -> list[int]:
    order = np.argsort(-(row[mode]["signals"] @ np.asarray(weights)), kind="stable") if len(row[mode]["files"]) else []
    return [r + 1 for r, j in enumerate(order) if row[mode]["relevant"][j]]


def measures(rows: list[dict], found: dict[int, list[int]]) -> dict:
    n = len(found)
    out = {f"hit@{k}": sum(any(r <= k for r in v) for v in found.values()) / n for k in (1, 3, 5, 10)}
    out["mrr"] = sum(1 / min(v) if v else 0 for v in found.values()) / n
    out["recall@5"] = sum(sum(r <= 5 for r in v) / len(rows[i]["targets"]) for i, v in found.items()) / n
    out["not a candidate"] = sum(not v for v in found.values()) / n
    return {k: round(v, 3) for k, v in out.items()}


def cross_validate(rows: list[dict], mode: str, drop: list[int], l2: float = L2) -> tuple[dict, dict]:
    x, y, mask = tensors(rows, mode)
    x[:, :, drop] = 0
    repos = sorted({r["repo"] for r in rows}, key=digest)
    found: dict[int, list[int]] = {}
    for fold in range(FOLDS):
        held = set(repos[fold::FOLDS])
        train = [i for i, r in enumerate(rows) if r["repo"] not in held]
        weights = fit(x[train], y[train], mask[train], l2)
        weights[drop] = 0
        found |= {i: ranks(r, mode, weights) for i, r in enumerate(rows) if r["repo"] in held}
    return measures(rows, found), found


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help=f"write the report weights into {OUT.name}")
    parser.add_argument("--ablate", action="store_true", help="refit without each signal")
    parser.add_argument("--workers", type=int, default=8)
    parser.add_argument("--regions", type=int, metavar="TOKENS", help="score whole answers of this budget instead of fitting")
    args = parser.parse_args()
    if args.regions:
        regions(args.workers, args.regions)
        return 0
    source = (REPO / "crates" / "findex-index" / "src" / "ranker.rs").read_text(encoding="utf-8")
    names = re.findall(r'"(\w+)"', source.split("pub const SIGNALS")[1].split("];")[0])
    rows = collect(args.workers)
    text = OUT.read_text(encoding="utf-8")
    for table, mode in (("LEXICAL", "lexical"), ("WITH_MODEL", "model")):
        head = text.index(f"const {table}")
        start = text.index("report: [", head) + len("report: [")
        end = text.index("]", start)
        current = [float(v) for v in text[start:end].split(",") if v.strip()]
        print(mode, "current weights ", measures(rows, {i: ranks(r, mode, current) for i, r in enumerate(rows)}))
        print(mode, "cross-validated ", cross_validate(rows, mode, [])[0], flush=True)
        if args.ablate:
            for i, name in enumerate(names):
                print(f"{mode} without {name:15}", cross_validate(rows, mode, [i])[0], flush=True)
        weights = fit(*tensors(rows, mode))
        print(mode, {n: round(float(w), 2) for n, w in zip(names, weights)})
        text = text[:start] + ", ".join(f"{w:.3f}" for w in weights) + text[end:]
    if args.write:
        OUT.write_text(text, encoding="utf-8", newline="\n")
        subprocess.run(["rustfmt", str(OUT)], check=False)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
