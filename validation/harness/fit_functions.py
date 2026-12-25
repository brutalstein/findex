#!/usr/bin/env python3
"""Fits the order of suspect functions (crates/findex-index/src/ranker/function_weights.rs) on the `train` issues of fault_corpus.json.

    python validation/harness/fit_functions.py mine  --home DIR --out DIR --findex EXE --signals EXAMPLE [--split train]
    python validation/harness/fit_functions.py alone --out DIR [--write]     # then rebuild and mine again: ALONE decides which files are resolved
    python validation/harness/fit_functions.py together --out DIR            # the final order, with cross-validation by repository
    python validation/harness/fit_functions.py write --out DIR [--name full] # writes what `together` fitted, or a control for the benchmark

`mine` fetches a snapshot, indexes it, keeps the signals that the Rust code computes and deletes the snapshot again; no code of it is run.
ALONE is a linear model of a function's own signals. TOGETHER adds what its callers, callees and file say, as a linear model plus small
trees. `dev` is only printed; holdout splits are never read here. The example is `cargo build --release -p findex-index --example function_signals`.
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
TREES = dict(objective="lambdarank", n_estimators=250, num_leaves=8, learning_rate=0.05, min_child_samples=100, subsample=0.8, subsample_freq=1,
             colsample_bytree=0.3, reg_lambda=5, max_bin=63, verbose=-1, n_jobs=4, random_state=1, deterministic=True, force_row_wise=True)
OTHERS = 150  # wrong functions of an issue that are always learned from; a tenth of the rest is drawn


def names(file: str) -> list[str]:
    text = (RUST / file).read_text(encoding="utf-8")
    return [name.lower() for name in re.findall(r"\w+", re.search(r"signals! \{ ALL:(.*?)\}", text, re.S)[1])]


OWN, NEAR = names("functions.rs"), names("links.rs")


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
        done = subprocess.run([example, str(tree), str(database)], input=issue["issue"].encode(), env=env, check=True, capture_output=True)
        rows = [json.loads(line) for line in done.stdout.decode().splitlines()]
        labels, seen, units = [], set(), []
        for path, first, last, name, _, _ in rows:
            unit = matched([[path, first, last, name, 0]], issue["units"])
            unit = tuple(unit[0][:3]) if unit else ("", 0, 0)
            labels.append(unit in wanted and unit not in seen)
            seen.add(unit)
            units.append(unit)
        target.parent.mkdir(parents=True, exist_ok=True)
        np.savez_compressed(target, X=np.array([r[5] for r in rows], np.float32).reshape(len(rows), len(OWN) + len(NEAR)), y=np.array(labels, np.int8), wanted=len(wanted),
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
            rows.append({k: file[k] for k in ("X", "y", "wanted", "repo", "language")})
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


def trees(X: list, y: list):
    import lightgbm
    return lightgbm.LGBMRanker(**TREES).fit(np.concatenate(X), np.concatenate(y), group=[len(a) for a in y])


def learned(rows: list[dict], columns: int) -> tuple[list, list]:
    """What is learned from: the changed functions, the best of the others by words and file, and some of the rest."""
    rng, X, y = np.random.default_rng(1), [], []
    text, file = OWN.index("own_text"), OWN.index("file_score")
    for row in rows:
        x = row["X"]
        keep = rng.random(len(x)) < 0.1
        keep[np.argsort(-(x[:, text] + 0.2 * x[:, file]), kind="stable")[:OTHERS]] = True
        keep |= row["y"] > 0
        if row["y"].any():
            X.append(x[keep][:, :columns])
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


def write(alone=None, together=None, forest=None) -> None:
    path = RUST / "function_weights.rs"
    old = path.read_text(encoding="utf-8") if path.exists() else ""

    def number(value: float) -> str:
        text = np.format_float_positional(np.float32(value), unique=True, trim="0")
        return text

    def listed(values, labels) -> str:
        return "".join(f"    {number(v)}, // {n}\n" for v, n in zip(values, labels))

    parts = {
        "ALONE": alone is not None and f"pub(super) const ALONE: FunctionSignals = [\n{listed(alone, OWN)}];\n",
        "TOGETHER": together is not None and "pub(super) const TOGETHER: (FunctionSignals, LinkSignals) = (\n[\n" + listed(together[:len(OWN)], OWN) + "],\n[\n" + listed(together[len(OWN):], NEAR) + "],\n);\n",
    }
    roots, nodes, leaves = forest or ([], [], [])
    parts["TREES"] = forest is not None and (
        f"pub(super) const ROOTS: &[u16] = &[{', '.join(map(str, roots))}];\n"
        f"pub(super) const NODES: &[(u8, f32, i16, i16)] = &[{', '.join(f'({f}, {number(t)}, {a}, {b})' for f, t, a, b in nodes)}];\n"
        f"pub(super) const LEAVES: &[f32] = &[{', '.join(number(v) for v in leaves)}];\n")
    text = ("// Written by validation/harness/fit_functions.py; do not edit by hand.\n#![allow(clippy::excessive_precision, clippy::approx_constant)]\n#![cfg_attr(rustfmt, rustfmt_skip)]\n\n"
            "use super::functions::FunctionSignals;\nuse super::links::LinkSignals;\n\n")
    for name, part in parts.items():
        if part is False:
            found = re.search(rf"// {name}\n(.*?)// end\n", old, re.S)
            part = found[1]
        text += f"// {name}\n{part}// end\n\n"
    path.write_text(text.rstrip("\n") + "\n", encoding="utf-8", newline="\n")
    print("wrote", path, path.stat().st_size, "bytes")


def control(out: Path, name: str) -> None:
    """`full` is what ships; `linear` is without trees; `unrelated` learned without callers, callees and file. `plain`: words and file rank
    with weights set by hand, no training; `graph`: that and one step along calls from and to the best (weight chosen on `dev`)."""
    if name not in ("plain", "graph"):
        weights, (roots, nodes, leaves) = json.loads((out / "fits.json").read_text())[name]
        write(together=np.array(weights), forest=(roots, [(f, np.float32(l), a, b) for f, l, a, b in nodes], leaves))
        return
    alone = np.zeros(len(OWN))
    for signal, weight in {"own_text": 4, "file_share": 2, "name_written": 1, "role_sample": -2, "role_built": -2, "role_declared": -2}.items():
        alone[OWN.index(signal)] = weight
    near = np.zeros(len(NEAR))
    for signal in ("callee_of_best", "caller_of_best"):
        near[NEAR.index(signal)] = float(os.environ.get("USES", 0.3)) if name == "graph" else 0.0
    write(alone=alone, together=np.r_[alone, near], forest=([], [], []))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("mine", "alone", "together", "write"))
    parser.add_argument("--out", type=Path)
    parser.add_argument("--name", choices=("full", "linear", "unrelated", "plain", "graph"), default="full")
    parser.add_argument("--home", type=Path)
    parser.add_argument("--findex")
    parser.add_argument("--signals")
    parser.add_argument("--split", action="append")
    parser.add_argument("--workers", type=int, default=6)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    if args.command == "write":
        control(args.out, args.name)
        return 0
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
    alone, own = args.command == "alone", len(OWN)
    out: dict = {}
    for part in [*range(FOLDS), None]:
        X, y = learned([r for r, f in zip(rows, fold) if f != part], own if alone else own + len(NEAR))
        fitted = {"own signals": linear([x[:, :own] for x in X], y)}
        if not alone:
            fitted |= {"own + links": linear(X, y), "own, trees": trees([x[:, :own] for x in X], y), "all, trees": trees(X, y)}
        asked = {i: r for i, r in enumerate(rows) if fold[i] == part} if part is not None else dict(enumerate(dev))
        for name, model in fitted.items():
            for i, r in asked.items():
                x = r["X"][:, :own] if name.startswith("own") and name != "own + links" else r["X"]
                out.setdefault((name, part is None), {})[i] = (x @ model if isinstance(model, np.ndarray) else model.predict(x)) if len(x) else np.zeros(0)
    for last, where, tag in ((False, rows, "cv"), (True, dev, "dev")):
        scores = {n: [v[i] for i in range(len(where))] for (n, d), v in out.items() if d == last}
        if not alone:
            scores["own signals, both models"] = [a + b for a, b in zip(scores["own signals"], scores["own, trees"])]
            scores["all, both models"] = [a + b for a, b in zip(scores["own + links"], scores["all, trees"])]
        graded = {n: grade(where, s) for n, s in scores.items()}
        for name, g in graded.items():
            told(f"{tag} {name}", g)
        if not alone:
            print("  links add"), paired(where, graded["all, both models"], graded["own signals, both models"])
            print("  over ALONE"), paired(where, graded["all, both models"], graded["own signals"])
    if alone:
        if args.write:
            write(alone=fitted["own signals"])
        return 0
    nothing = np.zeros(len(NEAR))
    fits = {"full": (fitted["own + links"], flat(fitted["all, trees"])), "linear": (fitted["own + links"], ([], [], [])),
            "unrelated": (np.r_[fitted["own signals"], nothing], flat(fitted["own, trees"]))}
    (args.out / "fits.json").write_text(json.dumps({n: [w.tolist(), [r, [(int(f), float(l), a, b) for f, l, a, b in nodes], leaves]] for n, (w, (r, nodes, leaves)) in fits.items()}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
