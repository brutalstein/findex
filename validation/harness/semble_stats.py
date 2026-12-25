"""Paired comparison of semble_bench.py runs: is the difference larger than chance?

Repositories are resampled, not questions, because questions about one repository are not
independent. Usage: semble_stats.py RUN_A::system RUN_B::system [--out FILE]
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import random

from common import write_json

METRICS = ("ndcg@10", "hit@1", "recall@10")
ROUNDS = 10_000


def load(spec: str) -> dict:
    path, _, system = spec.rpartition("::")
    rows = json.loads((Path(path) / "semble-bench.json").read_text(encoding="utf-8"))["per_query"]
    # Position tells repeated questions apart; the benchmark keeps its order.
    return {(r["repo"], i, r["query"]): (r["category"], r[system]) for i, r in enumerate(rows)}


def compare(a: dict, b: dict, metric: str, category: str | None) -> dict:
    repos: dict[str, list[float]] = {}
    for key, (kind, row) in a.items():
        if category in (None, kind):
            repos.setdefault(key[0], []).append(row[metric] - b[key][1][metric])
    groups, rng = list(repos.values()), random.Random(20261225)
    means = []
    for _ in range(ROUNDS):
        drawn = rng.choices(groups, k=len(groups))
        means.append(sum(map(sum, drawn)) / sum(map(len, drawn)))
    means.sort()
    every = [d for g in groups for d in g]
    return {"n": len(every), "repositories": len(groups), "difference": round(sum(every) / len(every), 4),
            "ci95": [round(means[int(ROUNDS * 0.025)], 4), round(means[int(ROUNDS * 0.975)], 4)],
            "better": sum(d > 1e-9 for d in every), "worse": sum(d < -1e-9 for d in every)}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("a", help="run directory::system")
    parser.add_argument("b", help="run directory::system")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    a, b = load(args.a), load(args.b)
    if a.keys() != b.keys():
        raise SystemExit("the runs do not cover the same questions")
    result = {"a": args.a, "b": args.b, "rounds": ROUNDS, "resampled": "repositories",
              "all": {m: compare(a, b, m, None) for m in METRICS},
              "ndcg@10_by_category": {c: compare(a, b, "ndcg@10", c) for c in sorted({k for k, _ in a.values()})}}
    if args.out:
        write_json(args.out, result)
    for name, row in {**result["all"], **result["ndcg@10_by_category"]}.items():
        print(name, row)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
