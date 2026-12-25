"""Fit the ranking weights of crates/findex-index/src/ranker.rs on the dev repositories.

Reads the signals the Rust code computes (examples/rank_signals.rs), so training and serving
cannot drift apart. Loss: listwise softmax over each task's candidates, L2-regularized, separate
weights for one-word names and phrases. Reported scores are cross-validated over repositories: a
repository is never scored by weights that saw it. The test repositories are never opened.
Usage: fit_ranker.py [--write]   (needs torch; build with `cargo build --release --examples`)
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import shutil
import subprocess

import numpy as np
import torch

from common import REPO, WORK, isolated_env
from semble_bench import MODELS, SOURCE, SPLIT, matches, ndcg, tree_for

OUT = REPO / "crates" / "findex-index" / "src" / "ranker_weights.rs"
BUILD = REPO / "target" / "release"
L2 = 3e-3


def collect(with_model: bool) -> tuple[list[dict], list[str]]:
    """One row per dev task: signal matrix, relevant flags and the number of targets."""
    home = WORK / "semble" / "fit" / ("model" if with_model else "lexical")
    shutil.rmtree(home, ignore_errors=True)
    home.mkdir(parents=True)
    for source in (BUILD / "findex.exe", BUILD / "examples" / "rank_signals.exe"):
        shutil.copy2(source, home / source.name)
    if with_model:
        shutil.copytree(MODELS / "blink-code-16M-int8", home / "findex-model")
    dev = json.loads(SPLIT.read_text(encoding="utf-8"))["dev"]
    specs = [s for s in json.loads((SOURCE / "repos.json").read_text(encoding="utf-8")) if s["name"] in dev]

    def signals(name: str, tree: Path, queries: list[str]) -> list[str]:
        state = home / "state" / name
        subprocess.run([str(home / "findex.exe"), "index"], cwd=tree, env=isolated_env(state), check=True,
                       capture_output=True)
        return subprocess.run([str(home / "rank_signals.exe"), str(next(state.rglob("index.sqlite3")))], check=True,
                              capture_output=True, input="\n".join(queries), text=True,
                              encoding="utf-8").stdout.splitlines()

    def one(spec: dict) -> list[dict]:
        tasks = json.loads((SOURCE / "annotations" / f"{spec['name']}.json").read_text(encoding="utf-8"))
        out = signals(spec["name"], tree_for(spec), [t["query"] for t in tasks])
        root = f"{spec['benchmark_root']}/" if spec.get("benchmark_root") else ""
        rows = []
        for task, line in zip(tasks, out, strict=True):
            targets = [t if isinstance(t, str) else t["path"] for t in task["relevant"] + task.get("secondary", [])]
            files = json.loads(line)
            relevant = [any(matches(root + path, t) for t in targets) for path, _ in files]
            rows.append({"repo": spec["name"], "category": task["category"], "targets": len(targets),
                         "word": " " not in task["query"].strip(), "relevant": np.array(relevant, bool),
                         "signals": np.array([s for _, s in files], np.float32).reshape(len(files), -1)})
        return rows

    with ThreadPoolExecutor(8) as pool:
        return [row for part in pool.map(one, specs) for row in part], dev


def tensors(rows: list[dict]) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor]:
    width = next(r["signals"].shape[1] for r in rows if len(r["signals"]))
    longest = max(len(r["signals"]) for r in rows)
    x = torch.zeros(len(rows), longest, 2 * width)
    y, mask = torch.zeros(len(rows), longest), torch.zeros(len(rows), longest, dtype=torch.bool)
    for i, row in enumerate(rows):
        n = len(row["signals"])
        if n:
            half = slice(width, None) if row["word"] else slice(0, width)
            x[i, :n, half] = torch.from_numpy(row["signals"])
        y[i, :n], mask[i, :n] = torch.from_numpy(row["relevant"]).float(), True
    return x, y, mask


def fit(x, y, mask, steps: int = 300) -> torch.Tensor:
    used = y.sum(1) > 0
    x, y, mask = x[used], y[used], mask[used]
    weights = torch.zeros(x.shape[2], requires_grad=True)
    optimizer = torch.optim.Adam([weights], lr=0.05)
    for _ in range(steps):
        logits = torch.log_softmax((x @ weights).masked_fill(~mask, -1e9), 1).masked_fill(~mask, 0)
        loss = -((logits * y).sum(1) / y.sum(1)).mean() + L2 * (weights**2).sum()
        optimizer.zero_grad()
        loss.backward()
        optimizer.step()
    return weights.detach()


def evaluate(rows, x, weights, picked) -> dict[int, float]:
    scores = {}
    for i in picked:
        n = len(rows[i]["relevant"])
        order = np.argsort(-(x[i, :n] @ weights).numpy(), kind="stable")
        ranks = [r + 1 for r, j in enumerate(order[:10]) if rows[i]["relevant"][j]]
        scores[i] = ndcg(ranks, rows[i]["targets"])
    return scores


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help=f"write {OUT.name}")
    parser.add_argument("--folds", type=int, default=7)
    args = parser.parse_args()
    tables = {}
    for name, with_model in (("LEXICAL", False), ("WITH_MODEL", True)):
        rows, dev = collect(with_model)
        x, y, mask = tensors(rows)
        scores: dict[int, float] = {}
        for fold in range(args.folds):
            held = set(dev[fold :: args.folds])
            test = [i for i, r in enumerate(rows) if r["repo"] in held]
            train = [i for i, r in enumerate(rows) if r["repo"] not in held]
            scores |= evaluate(rows, x, fit(x[train], y[train], mask[train]), test)
        weights = fit(x, y, mask)
        fitted = evaluate(rows, x, weights, range(len(rows)))
        by = {c: round(float(np.mean([scores[i] for i, r in enumerate(rows) if r["category"] == c])), 3)
              for c in sorted({r["category"] for r in rows})}
        print(f"{name}: cross-validated NDCG@10 {np.mean(list(scores.values())):.4f} {by}; "
              f"on its own training data {np.mean(list(fitted.values())):.4f}; "
              f"no relevant candidate {sum(not r['relevant'].any() for r in rows)} of {len(rows)}", flush=True)
        tables[name] = weights.reshape(2, -1).tolist()
    text = "// Written by validation/harness/fit_ranker.py; do not edit by hand.\n"
    for name, (phrase, word) in tables.items():
        lists = [", ".join(f"{w:.3f}" for w in part) for part in (phrase, word)]
        text += f"const {name}: Weights = Weights {{\n    phrase: [{lists[0]}],\n    word: [{lists[1]}],\n}};\n"
    if args.write:
        OUT.write_text(text, encoding="utf-8", newline="\n")
        subprocess.run(["rustfmt", str(OUT)], check=False)
    else:
        print(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
