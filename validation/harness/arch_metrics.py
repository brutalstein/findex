"""How alike two groupings of the same files are. `made` and `truth` map a file to the name of its group."""
import collections

import numpy as np
from scipy.optimize import linear_sum_assignment


def table(made, truth):
    files = sorted(set(made) & set(truth))
    a = {name: i for i, name in enumerate(sorted({made[f] for f in files}))}
    b = {name: i for i, name in enumerate(sorted({truth[f] for f in files}))}
    out = np.zeros((len(a), len(b)), dtype=np.int64)
    for f in files:
        out[a[made[f]], b[truth[f]]] += 1
    return out


def mojofm(t):
    """Wen and Tzerpos 2004: moves and joins from `made` to `truth`, against the worst case."""
    n, best = int(t.sum()), t.max(axis=1)
    # Groups of `made` that can each keep a different group of `truth` as their own need no join.
    link = {}

    def place(i, seen):
        for j in np.flatnonzero(t[i] == best[i]):
            if j not in seen:
                seen.add(j)
                if j not in link or place(link[j], seen):
                    link[j] = i
                    return True
        return False

    own = sum(place(i, set()) for i in range(len(t)))
    steps = n - int(best.sum()) + len(t) - own
    worst, g = n, 0
    for size in sorted(t.sum(axis=0)):
        g += g < size
    worst -= g
    return 1.0 if not worst else max(0.0, 1 - steps / worst)


def pairs(t):
    two = lambda x: float((x * (x - 1) / 2).sum())
    both, made, truth, every = two(t), two(t.sum(axis=1)), two(t.sum(axis=0)), two(t.sum(keepdims=True))
    p, r = both / made if made else 0.0, both / truth if truth else 0.0
    expected = made * truth / every if every else 0
    ari = (both - expected) / ((made + truth) / 2 - expected) if (made + truth) / 2 != expected else 1.0
    return p, r, 2 * p * r / (p + r) if p + r else 0.0, ari


def a2a(t):
    """Le et al. 2015, for the same files on both sides."""
    n, (k, m) = int(t.sum()), t.shape
    row, col = linear_sum_assignment(-t)
    steps = abs(k - m) + n - int(t[row, col].sum())
    return 1 - steps / (k + m + 4 * n)


def covered(t, least=0.5):
    """Share of true groups that some made group resembles: common files over the larger of the two."""
    size = np.maximum(t.sum(axis=1)[:, None], t.sum(axis=0)[None, :])
    return float(((t / size).max(axis=0) >= least).mean())


def score(made, truth):
    """Files that `made` leaves out count as groups of their own; `assigned` is the share it placed."""
    whole = {f: made.get(f, f"\0{f}") for f in truth}
    t = table(whole, truth)
    p, r, f1, ari = pairs(t)
    return {"mojofm": mojofm(t), "ari": ari, "a2a": a2a(t), "c2c": covered(t), "precision": p, "recall": r, "f1": f1,
            "assigned": sum(f in made for f in truth) / len(truth), "groups": len({made[f] for f in truth if f in made}), "true_groups": t.shape[1]}


def mean(rows):
    out = collections.defaultdict(float)
    for row in rows:
        for key, value in row.items():
            out[key] += value / len(rows)
    return dict(out)
