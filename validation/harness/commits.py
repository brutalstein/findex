"""Build the frozen commit-localization dataset from local git history, without any download.

The query is the subject line of a commit; the gold answer is the set of existing non-test source
files it changed. The search runs on a source tree that is already on disk for localization.py (the
state before an issue fix), and the commit is one of the next ones in history order. The tree may
be a few commits older than the commit's own parent. Selection is mechanical and was fixed, with the
split, before any system was scored. Usage: commits.py
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

from common import VALIDATION
from issues import HISTORY, SOURCE, TESTS

GOLDEN = VALIDATION / "golden"
OUT = GOLDEN / "commit_localization.jsonl"
PER_TREE, LOOK_AHEAD, MAX_FILES = 6, 80, 3
CHORE = re.compile(r"(?i)\b(bump|release|version|changelog|typos?|spelling|lint|clippy|rustfmt|format(ting)?|prettier|"
                   r"readme|docs?|documentation|tests?|ci|deps?|dependenc\w+|merge|revert|warnings?|copyright|license|"
                   r"sponsors?|cleanup|clean up|upgrade|updated?|build|cmake|generated?)\b")


def git(corpus: str, *args: str) -> str:
    # A missing blob must fail here, not be fetched.
    env = dict(os.environ, GIT_NO_LAZY_FETCH="1")
    return subprocess.run(["git", "-C", str(HISTORY / corpus), *args], capture_output=True, text=True, env=env,
                          encoding="utf-8", errors="replace", check=True).stdout


def main() -> int:
    issues = [json.loads(line) for name in ("issue_localization.jsonl", "issue_localization_v2.jsonl")
              for line in (GOLDEN / name).read_text(encoding="utf-8").splitlines()]
    corpora = sorted({t["corpus"] for t in issues},
                     key=lambda name: hashlib.sha256(f"findex-commit-split-1:{name}".encode()).hexdigest())
    dev = set(corpora[: len(corpora) // 2])
    used, rows = {t["fix_commit"] for t in issues}, []
    history = {}
    for corpus in corpora:
        # Ancestors come first, so nothing after a commit is already part of its tree.
        log = git(corpus, "log", "--reverse", "--topo-order", "--no-merges", "--no-renames", "--name-only",
                  "--format=%x00%H%x00%s%x00", "HEAD").split("\0")[1:]
        history[corpus] = [(log[i], log[i + 1].strip(), log[i + 2].split()) for i in range(0, len(log), 3)]
    for task in issues:
        corpus, base = task["corpus"], task["base_commit"]
        present = set(git(corpus, "ls-tree", "-r", "--name-only", base).splitlines())
        commits = history[corpus]
        at = next((i for i, c in enumerate(commits) if c[0] == base), None)
        if at is None:  # a merge commit: start after its last listed ancestor
            parents = set(git(corpus, "rev-list", "--max-count=50", base).split())
            at = max((i for i, c in enumerate(commits) if c[0] in parents), default=None)
        if at is None:
            continue
        taken = 0
        for commit, subject, changed in commits[at + 1 : at + 1 + LOOK_AHEAD]:
            if taken == PER_TREE or commit in used:
                continue
            query = re.sub(r"\s*\(?#\d+\)?", "", subject).strip()
            gold = [f for f in changed if SOURCE.search(f) and not TESTS.search(f)]
            if (len(query.split()) < 4 or CHORE.search(query) or not 1 <= len(gold) <= MAX_FILES
                    or any(f not in present for f in gold)):
                continue
            used.add(commit)
            taken += 1
            rows.append({"id": f"{corpus}-{commit[:10]}", "corpus": corpus, "split": "dev" if corpus in dev else "test",
                         "tree": task["id"], "query": query, "commit": commit, "gold_files": gold})
    OUT.write_text("".join(json.dumps(r, ensure_ascii=False) + "\n" for r in rows), encoding="utf-8", newline="\n")
    for corpus in corpora:
        print(corpus, "dev" if corpus in dev else "test", sum(r["corpus"] == corpus for r in rows))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
