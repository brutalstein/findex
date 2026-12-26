"""Means with 95 % intervals and paired differences, by bootstrap over projects.

    arch_report.py groups SCORES.json [BASE]          scores of arch_group.py; BASE is compared with every other system
    arch_report.py answers ANSWERS.jsonl... [--base N] answers of arch_answers.py; the first file is compared with the rest
    arch_report.py edges NAME=ROWS.json...             rows {project: {right, wrong, missed, ...}}"""
import collections, json, pathlib, sys

import numpy as np

DRAWS = 10_000


def draws(count):
    return np.random.default_rng(1).integers(0, count, (DRAWS, count))


def interval(values, weights=None):
    """Mean over projects, or the ratio of sums when `weights` are given."""
    values = np.asarray(values, float)
    weights = np.ones(len(values)) if weights is None else np.asarray(weights, float)
    pick = draws(len(values))
    many = values[pick].sum(1) / np.maximum(weights[pick].sum(1), 1e-9)
    low, high = np.percentile(many, [2.5, 97.5])
    return values.sum() / max(weights.sum(), 1e-9), low, high


def show(three, sign=False):
    a, low, high = (100 * x for x in three)
    plus = "+" if sign else ""
    return f"{a:{plus}.1f} [{low:{plus}.1f}, {high:{plus}.1f}]"


def groups(path, base="findex"):
    rows = json.load(open(path))
    systems = list(dict.fromkeys(s for r in rows.values() for s in r))
    keys = ("f1", "ari", "mojofm", "a2a", "c2c", "precision", "recall", "assigned")
    print("| System | n | " + " | ".join(keys) + " | groups |")
    print("|---|---:|" + "---:|" * (len(keys) + 1))
    for s in systems:
        mine = [r[s] for r in rows.values() if s in r]
        print(f"| {s} | {len(mine)} | " + " | ".join(show(interval([m[k] for m in mine])) if k in keys[:3] else f"{100 * np.mean([m[k] for m in mine]):.1f}" for k in keys) + f" | {np.mean([m['groups'] for m in mine]):.0f} |")
    print(f"\n{base} minus")
    for s in systems:
        both = [(r[base], r[s]) for r in rows.values() if s in r and base in r]
        if s != base and both:
            print(f"- {s} (n={len(both)}): " + ", ".join(f"{k} {show(interval([a[k] - b[k] for a, b in both]), True)}" for k in keys[:5]))


def answers(paths):
    tables = {}
    for path in paths:
        rows = [json.loads(line) for line in open(path)]
        tables[pathlib.Path(path).stem] = {(r["id"], r["budget"]): r for r in rows}
    first = next(iter(tables))
    budgets = sorted({b for _, b in tables[first]})
    kinds = ["all", *dict.fromkeys(r["kind"] for r in tables[first].values())]

    def per_project(chosen, value):
        table = collections.defaultdict(list)
        for r in chosen:
            table[r["id"].split("#")[0]].append(value(r))
        return table

    facts = lambda r: r["covered"] / r["facts"]
    for name, table in tables.items():
        print(f"\n{name}: failed {sum('failed' in r for r in table.values())}")
        for kind in kinds:
            line = []
            for b in budgets:
                rows = [r for (i, budget), r in table.items() if budget == b and kind in ("all", r["kind"])]
                if rows:
                    t = per_project(rows, facts)
                    line.append(f"{b}: " + show(interval([sum(v) for v in t.values()], [len(v) for v in t.values()])))
            print(f"  {kind:9}", "; ".join(line))
        proof = [f"{b}: {100 * np.mean([r['proved'] / r['provable'] for (i, x), r in table.items() if x == b and r.get('provable')]):.1f}" for b in budgets]
        print("  shown with a file that has the dependency:", "; ".join(proof))
        for k in (1, 5):
            print(f"  label/document, a right place among the first {k} named:", "; ".join(f"{b}: {100 * np.mean([(r['first'] or 99) <= k for (i, x), r in table.items() if x == b and r['kind'] in ('label', 'document')]):.1f}" for b in budgets))
        print("  tokens", "; ".join(f"{b}: {np.mean([r['tokens'] for (i, x), r in table.items() if x == b]):.0f}" for b in budgets), "| ms median", np.median([r["ms"] for r in table.values()]))
    for name, table in list(tables.items())[1:]:
        for kind in kinds:
            line = []
            for b in budgets:
                keys = [k for k in tables[first] if k[1] == b and k in table and kind in ("all", tables[first][k]["kind"])]
                t = collections.defaultdict(list)
                for k in keys:
                    t[k[0].split("#")[0]].append(facts(tables[first][k]) - facts(table[k]))
                if t:
                    line.append(f"{b}: " + show(interval([sum(v) for v in t.values()], [len(v) for v in t.values()]), True))
            print(f"{first} minus {name}, {kind}:", "; ".join(line))


def edges(pairs):
    for pair in pairs:
        name, path = pair.split("=")
        rows = [r for r in json.load(open(path)).values() if r["right"] + r["missed"] + r["wrong"]]
        for label, right, wrong, missed in (("files", "right", "wrong", "missed"), ("components", "parts_right", "parts_wrong", "parts_missed")):
            if right not in rows[0]:
                continue
            at = lambda k: np.array([r.get(k, 0) for r in rows], float)
            found = at("found") if label == "files" and "found" in rows[0] else at(right)
            print(f"{name} {label}: n={len(rows)} precision {show(interval(at(right), at(right) + at(wrong)))} of {int((at(right) + at(wrong)).sum())}; recall {show(interval(found, found + at(missed)))} of {int((found + at(missed)).sum())}; reversed {int(at('parts_reversed').sum())}; not judged {int((at('unjudged') + at('unknown')).sum())}")


if __name__ == "__main__":
    {"groups": lambda a: groups(*a), "answers": answers, "edges": edges}[sys.argv[1]](sys.argv[2:])
