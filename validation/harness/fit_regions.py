"""Weights that decide which files and lines an answer shows (crates/findex-index/src/ranker/region_weights.rs).

Two logistic models, both on the development half of explore_split.json: the chance that a contending file is a core
file, and the chance that a line of a core file is a core line. Signals come from the Rust code
(`cargo build --release --example region_signals -p findex-index`). Trees and indexes are those that
`region_bench.py score --split dev` keeps. Every file counts once, whatever its length. With and without the
embedding model the same weights are used, so both rankings are fitted together. Test and fresh issues are never read.
Usage: python fit_regions.py --example PATH --model DIR [--write]
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import shutil
import subprocess

import blake3
import numpy as np
from sklearn.linear_model import LogisticRegression
from sklearn.metrics import log_loss
from sklearn.model_selection import GroupKFold

from common import REPO, WORK
import explore_bench as explore
from region_bench import chosen

OUT = REPO / "crates" / "findex-index" / "src" / "ranker" / "region_weights.rs"
KEPT = explore.HOME / "kept"
L2 = 1.0


def collect(example: Path, model: Path) -> list[dict]:
    issues, truth = explore.load()
    homes = {mode: WORK / "region-signals" / mode for mode in ("lexical", "model")}
    for mode, home in homes.items():
        home.mkdir(parents=True, exist_ok=True)
        shutil.copy2(example, home / "region_signals")
        if mode == "model":
            shutil.copytree(model, home / "findex-model", dirs_exist_ok=True)

    def one(job: tuple[str, str]) -> list[dict]:
        repo, name = job
        tree = KEPT / explore.digest(name)[:12] / "t"
        database = KEPT / "state" / "Findex" / "indexes" / blake3.blake3(str(tree).encode()).hexdigest() / "index.sqlite3"
        core = explore.lines_of(truth[name]["read_core_regions"], tree)
        rows = []
        for home in homes.values():
            done = subprocess.run([str(home / "region_signals"), str(database)], check=True, capture_output=True, text=True,
                                  input=json.dumps(explore.task_text(issues[name])) + "\n")
            for path, signals, segments in json.loads(done.stdout):
                rows.append({"repo": repo, "core": path in truth[name]["read_core_files"], "signals": signals, "segments": [
                    (last + 1 - first, sum((path, n) in core for n in range(first, last + 1)), s) for first, last, s in segments]})
        return rows

    with ThreadPoolExecutor(4) as pool:
        return [row for rows in pool.map(one, [(r, i) for r, ids in chosen("dev").items() for i in ids]) for row in rows]


def fit(x: np.ndarray, y: np.ndarray, w: np.ndarray) -> tuple[np.ndarray, float]:
    """Logistic regression on fractional labels: every row is both a hit and a miss, in proportion."""
    scale = x.std(0) + 1e-9
    model = LogisticRegression(C=1 / L2, max_iter=1000)
    model.fit(np.r_[x, x] / scale, np.r_[np.ones(len(y)), np.zeros(len(y))], np.r_[w * y, w * (1 - y)] + 1e-12)
    return model.coef_[0] / scale, float(model.intercept_[0])


def check(name: str, x: np.ndarray, y: np.ndarray, w: np.ndarray, repos: np.ndarray) -> None:
    """Loss on repositories left out, against always saying the average."""
    known, plain = np.zeros(len(y)), np.zeros(len(y))
    for train, held in GroupKFold(8).split(x, y, repos):
        weights, bias = fit(x[train], y[train], w[train])
        known[held] = 1 / (1 + np.exp(-x[held] @ weights - bias))
        plain[held] = np.average(y[train], weights=w[train])
    both = np.r_[np.ones(len(y)), np.zeros(len(y))]
    share = np.r_[w * y, w * (1 - y)]
    print(name, len(y), "rows; cross-validated log loss", round(log_loss(both, np.r_[known, known], sample_weight=share), 4),
          "against", round(log_loss(both, np.r_[plain, plain], sample_weight=share), 4))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--example", type=Path, required=True)
    parser.add_argument("--model", type=Path, required=True)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    rows = collect(args.example, args.model)
    files = (np.array([r["signals"] for r in rows]), np.array([float(r["core"]) for r in rows]), np.ones(len(rows)))
    lines = [(s, hit / n, n / sum(k for k, _, _ in r["segments"]), r["repo"]) for r in rows if r["core"] for n, hit, s in r["segments"]]
    regions = (np.array([v[0] for v in lines]), np.array([v[1] for v in lines]), np.array([v[2] for v in lines]))
    check("files", *files, np.array([r["repo"] for r in rows]))
    check("regions", *regions, np.array([v[3] for v in lines]))
    text = "// Written by validation/harness/fit_regions.py; do not edit by hand.\n"
    for name, kind, data in (("REGION", "RegionSignals", regions), ("FILE", "FileSignals", files)):
        weights, bias = fit(*data)
        text += f"const {name}_WEIGHTS: {kind} = [{', '.join(f'{v:.3f}' for v in weights)}];\nconst {name}_BIAS: f32 = {bias:.3f};\n"
    print(text)
    if args.write:
        OUT.write_text(text, encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
