"""Checks the "used by" files of the project map against the compiler's answers.

Usage: python relations_map.py --home DIR --split dev|holdout --findex EXE --map examples/map
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from relations_bench import Truth, clean_tree, key, named_targets, repositories  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", choices=("dev", "holdout", "holdout2"), default="dev")
    parser.add_argument("--findex", type=Path, required=True)
    parser.add_argument("--map", type=Path, required=True)
    args = parser.parse_args()
    home, total = args.home.resolve(), [0, 0]
    env = {**os.environ, "XDG_CACHE_HOME": str(home / "state" / "map"), "LOCALAPPDATA": str(home / "state" / "map")}
    for _, name in repositories(args.split):
        truth, repo = Truth(home / "truth" / (key(name) + ".json")), home / "repos" / key(name)
        named_targets(truth, {f: (repo / f).read_bytes().split(b"\n") for f in truth.files})
        uses: dict = {}
        for file, answers in truth.files.items():
            for one in (*answers["sites"], *answers["imports"]):
                for target in one.get("targets", ()):
                    uses.setdefault((target[0], target[4]), set()).add(file)
        tree = clean_tree(home, name)
        subprocess.run([str(args.findex.absolute()), "index"], cwd=tree, env=env, check=True, capture_output=True)
        text = subprocess.run([str(args.map.absolute()), str(tree)], env=env, check=True, capture_output=True, text=True, encoding="utf-8").stdout
        good = bad = 0
        for defined, path, users in re.findall(r"^- `([^`]+)` in `([^`:]+):?\d*`: used by (.*)$", text, re.M):
            for user in re.findall(r"`([^`]+)`", users):
                if user in truth.files and path in truth.files:
                    right = user in uses.get((path, defined), ())
                    good, bad = good + right, bad + (not right)
        print(f"{name}: {good} right, {bad} not known to the compiler")
        total = [total[0] + good, total[1] + bad]
    print(f"{total[0] / sum(total):.4f} of {sum(total)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
