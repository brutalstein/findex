#!/usr/bin/env python3
"""Fits the order of suspect functions (crates/findex-index/src/ranker/function_weights.rs) on the `train` issues of fault_corpus.json.

    python validation/harness/fit_functions.py mine   --home DIR --out DIR --findex EXE --signals EXAMPLE [--split train]
    python validation/harness/fit_functions.py alone  --out DIR [--write]  # then rebuild and mine again: ALONE decides who gets a closer look
    python validation/harness/fit_functions.py closer --out DIR [--write]  # the final order, with cross-validation by repository

`mine` fetches a snapshot, indexes it, keeps the signals that the Rust code computes and deletes the snapshot again; no code of it is run.
ALONE is a linear model of a function's own signals. The leading functions are ordered by small trees over these and the closer look; they learn
from the functions that lead, so from the hard cases only. `dev` is only printed; holdout splits are never read here. The example is
`cargo build --release -p findex-index --example function_signals`.
"""
from __future__ import annotations

import argparse
from concurrent.futures import ProcessPoolExecutor
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

import numpy as np

import fault_corpus as corpus
from fault_corpus import key
from fault_bench import matched

RUST = Path(__file__).resolve().parents[2] / "crates" / "findex-index" / "src" / "ranker"
FOLDS = 5
L2 = 0.002
TREES = dict(objective="lambdarank", n_estimators=150, num_leaves=16, learning_rate=0.07, min_child_samples=100, subsample=0.8, subsample_freq=1,
             colsample_bytree=0.3, reg_lambda=5, max_bin=63, verbose=-1, n_jobs=4, random_state=1, deterministic=True, force_row_wise=True)
OTHERS = 150  # wrong functions of an issue that are always learned from; a tenth of the rest is drawn


def names(file: str) -> list[str]:
    text = (RUST / file).read_text(encoding="utf-8")
    return [name.lower() for name in re.findall(r"\w+", re.search(r"signals! \{ ALL:(.*?)\}", text, re.S)[1])]


OWN, CLOSER = names("functions.rs"), names("closer.rs")


def mine_one(job: tuple) -> str:
    home, split, row, findex, example, out = job
    target = out / split / (key(row["id"]) + ".npz")
    if target.exists():
        return ""
    tree, state = home / "trees" / split / key(row["id"]), home / "state" / "mine" / split / key(row["id"])
    kept = tree.exists()
    try:
        failed = corpus.fetch_one((home, split, row))
        if failed:
            return failed
        corpus.checkout(tree, row["repo"], row["commit"])
        issue = corpus.read(home, split, row["id"])
        wanted = {tuple(f[:3]) for f in issue["truth"]["functions"]}
        if not wanted:
            return ""
        state.mkdir(parents=True, exist_ok=True)
        env = {"PATH": os.environ["PATH"], "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state), "HOME": str(state)}
        subprocess.run([findex, "index"], cwd=tree, env=env, check=True, capture_output=True)
        database = next(state.glob("**/index.sqlite3"))
        done = subprocess.run([example, str(database)], input=issue["issue"].encode(), env=env, check=True, capture_output=True)
        rows = [json.loads(line) for line in done.stdout.decode().splitlines()]
        labels, seen, units = [], set(), []
        for path, first, last, name, _, _ in rows:
            unit = matched([[path, first, last, name, 0]], issue["units"])
            unit = tuple(unit[0][:3]) if unit else ("", 0, 0)
            labels.append(unit in wanted and unit not in seen)
            seen.add(unit)
            units.append(unit)
        target.parent.mkdir(parents=True, exist_ok=True)
        np.savez_compressed(target, X=np.array([r[4] for r in rows], np.float32).reshape(len(rows), len(OWN)),
                            led=np.array([i for i, r in enumerate(rows) if r[5]], int), Z=np.array([r[5] for r in rows if r[5]], np.float32).reshape(-1, len(CLOSER)), y=np.array(labels, np.int8), wanted=len(wanted),
                            repo=row["repo"].lower(), language=row["language"], path=np.array([u[0] for u in units], str), first=np.array([u[1] for u in units], int), last=np.array([u[2] for u in units], int))
        return ""
    except Exception as error:  # noqa: BLE001 - counted and printed
        return f"FAILED {row['id']}: {str(error)[:160]} {str(getattr(error, 'stderr', b'') or b'')[-200:]}"
    finally:
        shutil.rmtree(state, ignore_errors=True)
        if not kept:
            shutil.rmtree(tree, ignore_errors=True)


def signals(out: Path, split: str) -> list[dict]:
    rows = []
    for path in sorted((out / split).glob("*.npz")):
        with np.load(path) as file:
            rows.append({k: file[k] for k in ("X", "Z", "led", "y", "wanted", "repo", "language")})
    return rows


def linear(X: list, y: list) -> np.ndarray:
    """Weights that give the changed functions of an issue the largest share of the softmax over all of its functions."""
    from scipy.optimize import minimize
    sizes = [len(a) for a in y]
    x, t = np.concatenate(X).astype(np.float64), np.concatenate(y).astype(float)
    mean, spread = x.mean(0), x.std(0) + 1e-6
    x = (x - mean) / spread
    starts, group = np.cumsum([0] + sizes)[:-1], np.repeat(np.arange(len(sizes)), sizes)
    t /= np.add.reduceat(t, starts)[group]

    def loss(w: np.ndarray) -> tuple:
        s = x @ w
        e = np.exp(s - np.maximum.reduceat(s, starts)[group])
        q = e / np.add.reduceat(e, starts)[group]
        return -(t * np.log(q + 1e-12)).sum() / len(sizes) + L2 * w @ w, x.T @ (q - t) / len(sizes) + 2 * L2 * w

    # A signal that never changes in training says nothing.
    return np.where(spread > 2e-6, minimize(loss, np.zeros(x.shape[1]), jac=True, method="L-BFGS-B", options={"maxiter": 400}).x / spread, 0.0)


def trees(rows: list[dict]):
    import lightgbm
    rows = [r for r in rows if r["y"][r["led"]].any()]
    return lightgbm.LGBMRanker(**TREES).fit(np.concatenate([looked(r) for r in rows]), np.concatenate([r["y"][r["led"]] for r in rows]), group=[len(r["led"]) for r in rows])


def looked(row: dict) -> np.ndarray:
    return np.c_[row["X"][row["led"]], row["Z"]]


def ordered(row: dict, score: np.ndarray) -> np.ndarray:
    """The leading functions by `score`, the others below them in the order they had."""
    out = row["alone"] - 1e6
    out[row["led"]] = score
    return out


def learned(rows: list[dict]) -> tuple[list, list]:
    """What is learned from: the changed functions, the best of the others by words and file, and some of the rest."""
    rng, X, y = np.random.default_rng(1), [], []
    text, file = OWN.index("own_text"), OWN.index("file_score")
    for row in rows:
        x = row["X"]
        keep = rng.random(len(x)) < 0.1
        keep[np.argsort(-(x[:, text] + 0.2 * x[:, file]), kind="stable")[:OTHERS]] = True
        keep |= row["y"] > 0
        if row["y"].any():
            X.append(x[keep])
            y.append(row["y"][keep])
    return X, y


def grade(rows: list[dict], scores: list) -> dict:
    out = {f"hit@{k}": [] for k in (1, 5, 10, 20)} | {f"recall@{k}": [] for k in (5, 10, 20)} | {"mrr": []}
    for row, score in zip(rows, scores):
        hits = row["y"][np.argsort(-score, kind="stable")]
        for k in (1, 5, 10, 20):
            out[f"hit@{k}"].append(hits[:k].any())
        for k in (5, 10, 20):
            out[f"recall@{k}"].append(hits[:k].sum() / row["wanted"])
        out["mrr"].append(1 / (1 + np.flatnonzero(hits)[0]) if hits.any() else 0)
    return {k: np.array(v, float) for k, v in out.items()}


def told(tag: str, graded: dict) -> None:
    print(f"{tag:34}", " ".join(f"{k}={100 * v.mean():.1f}" for k, v in graded.items()), flush=True)


def paired(rows: list[dict], a: dict, b: dict) -> None:
    repos = np.unique([str(r["repo"]) for r in rows], return_inverse=True)[1]
    rng, count = np.random.default_rng(0), np.bincount(repos)
    for name in a:
        total = np.bincount(repos, a[name] - b[name])
        drawn = [total[i].sum() / count[i].sum() for i in (rng.integers(0, len(count), len(count)) for _ in range(2000))]
        print(f"    {name} {100 * total.sum() / count.sum():+.2f} [{100 * np.percentile(drawn, 2.5):+.2f}, {100 * np.percentile(drawn, 97.5):+.2f}]", end="")
    print(flush=True)


def flat(model) -> tuple[list, list, list]:
    """The trees as (signal, limit, next if not above, next if above); a negative next is the complement of a leaf's place."""
    roots, nodes, leaves = [], [], []

    def add(node: dict) -> int:
        if "leaf_value" in node:
            leaves.append(node["leaf_value"])
            return ~(len(leaves) - 1)
        at = len(nodes)
        nodes.append(None)
        low, high = add(node["left_child"]), add(node["right_child"])
        # The largest 32-bit number that is not above the limit decides as the 64-bit limit does.
        limit = np.float32(node["threshold"])
        if float(limit) > node["threshold"]:
            limit = np.nextafter(limit, np.float32(-np.inf))
        nodes[at] = (node["split_feature"], limit, low, high)
        return at

    for tree in model.booster_.dump_model()["tree_info"]:
        roots.append(add(tree["tree_structure"]))
    return roots, nodes, leaves


def write(alone=None, forest=None) -> None:
    path = RUST / "function_weights.rs"
    old = path.read_text(encoding="utf-8") if path.exists() else ""

    def number(value: float) -> str:
        text = np.format_float_positional(np.float32(value), unique=True, trim="0")
        return text

    def listed(values, labels) -> str:
        return "".join(f"    {number(v)}, // {n}\n" for v, n in zip(values, labels))

    parts = {"ALONE": alone is not None and f"pub(super) const ALONE: FunctionSignals = [\n{listed(alone, OWN)}];\n"}
    roots, nodes, leaves = forest or ([], [], [])
    parts["TREES"] = forest is not None and (
        f"pub(super) const ROOTS: &[u16] = &[{', '.join(map(str, roots))}];\n"
        f"pub(super) const NODES: &[(u8, f32, i16, i16)] = &[{', '.join(f'({f}, {number(t)}, {a}, {b})' for f, t, a, b in nodes)}];\n"
        f"pub(super) const LEAVES: &[f32] = &[{', '.join(number(v) for v in leaves)}];\n")
    text = ("// Written by validation/harness/fit_functions.py; do not edit by hand.\n#![allow(clippy::excessive_precision, clippy::approx_constant)]\n#![cfg_attr(rustfmt, rustfmt_skip)]\n\n"
            "use super::functions::FunctionSignals;\n\n")
    for name, part in parts.items():
        if part is False:
            part = re.search(rf"// {name}\n(.*?)// end\n", old, re.S)[1]
        text += f"// {name}\n{part}// end\n\n"
    path.write_text(text.rstrip("\n") + "\n", encoding="utf-8", newline="\n")
    print("wrote", path, path.stat().st_size, "bytes")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("mine", "alone", "closer"))
    parser.add_argument("--out", type=Path)
    parser.add_argument("--home", type=Path)
    parser.add_argument("--findex")
    parser.add_argument("--signals")
    parser.add_argument("--split", action="append")
    parser.add_argument("--workers", type=int, default=6)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    if args.command == "mine":
        home = args.home.resolve()
        for split in args.split or ["train", "dev"]:
            assert split in ("train", "dev"), "nothing is fitted on or tuned with other splits"
            jobs = [(home, split, row, str(Path(args.findex).resolve()), str(Path(args.signals).resolve()), args.out.resolve()) for row in sorted(corpus.instances(home, split), key=lambda r: corpus.rank(r["id"]))]
            with ProcessPoolExecutor(args.workers) as pool:
                for at, said in enumerate(pool.map(mine_one, jobs), 1):
                    if said or at % 200 == 0:
                        print(at, said, flush=True)
        return 0
    rows, dev = signals(args.out, "train"), signals(args.out, "dev")
    repos = sorted({str(r["repo"]) for r in rows})
    fold = np.array([repos.index(str(r["repo"])) % FOLDS for r in rows])
    print(len(rows), "issues of", len(repos), "repositories; dev", len(dev))
    if args.command == "alone":
        tried = {}
        for part in [*range(FOLDS), None]:
            weights = linear(*learned([r for r, f in zip(rows, fold) if f != part]))
            tried |= {i: r["X"] @ weights for i, r in enumerate(rows) if fold[i] == part}
        told("cv alone", grade(rows, [tried[i] for i in range(len(rows))]))
        told("dev alone", grade(dev, [r["X"] @ weights for r in dev]))
        if args.write:
            write(alone=weights)
        return 0
    text = (RUST / "function_weights.rs").read_text(encoding="utf-8")
    weights = np.array([float(v) for v in re.findall(r"^    (\S+), // ", re.search(r"// ALONE\n(.*?)// end", text, re.S)[1], re.M)])
    for r in rows + dev:
        r["alone"] = r["X"] @ weights
    out = {}
    for part in range(FOLDS):
        model = trees([r for r, f in zip(rows, fold) if f != part])
        out |= {i: ordered(r, model.predict(looked(r))) if len(r["led"]) else r["alone"] for i, r in enumerate(rows) if fold[i] == part}
    model = trees(rows)
    for tag, where, scores in (("cv", rows, [out[i] for i in range(len(rows))]), ("dev", dev, [ordered(r, model.predict(looked(r))) if len(r["led"]) else r["alone"] for r in dev])):
        first, closer = grade(where, [r["alone"] for r in where]), grade(where, scores)
        told(tag + " first order", first)
        told(tag + " after the closer look", closer)
        paired(where, closer, first)
        for language in ("python", "javascript", "typescript"):
            some = np.array([str(r["language"]) == language for r in where])
            told(f"{tag} {language}", {k: v[some] for k, v in closer.items()})
    if args.write:
        write(forest=flat(model))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
