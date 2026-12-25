#!/usr/bin/env python3
"""Sorts the calls a tool missed and the links it got wrong by the kind of name they are about.

    python validation/harness/relations_kinds.py --home DIR --split dev --tool before --tool findex
"""
import argparse
import re
from collections import Counter, defaultdict
from multiprocessing import Pool
from pathlib import Path

import relations_bench as b

WRONG = ("outside the project, linked to a local namesake", "another definition of the name", "a local variable or parameter", "another override of the method")


def one(job):
    home, split, lang, repo, tools = job
    truth=b.Truth(home/"truth"/(b.key(repo)+".json")); tree=home/"repos"/b.key(repo)
    texts={f:(tree/f).read_bytes().split(b"\n") for f in truth.files}; b.named_targets(truth,texts)
    site={}; defs=defaultdict(set)
    for f,a in truth.files.items():
        for s in a["sites"]:
            for t in s["targets"]:
                if t[3] in b.CALLABLE: defs[t[4]].add((t[0],t[1]))
            if s["kind"]!="reference": site[f,s["line"],s["col"]]=s
    def kind(s):
        t=next(t for t in (s.get("callable") or s["targets"]) if t[3] in b.CALLABLE)
        line=texts[s["file"]][s["line"]-1][:s["col"]].rstrip()
        if line.endswith(b"."):
            recv=re.search(rb"([\w$]+)\??\.$",line); r=recv and recv[1]
            if r in(b"this",b"self",b"super",b"cls"): return "method of this/self"
            return "method, one of several with the name" if len(defs[t[4]])>1 else "method, name defined once"
        if t[4] and t[4]!=s["name"]: return "called by another name (alias)"
        if t[0]!=s["file"]: return "imported from another file"
        return "same file"
    total=Counter(kind(s) for s in site.values() if (s["callable"] if "callable" in s else [t for t in s["targets"] if t[3] in b.CALLABLE]))
    out={}
    for tool in tools:
        g=b.grade((home,lang,repo,tool,split)); m=Counter(kind(site[x[0],x[1],x[2]]) for x in g["misses"]); w=Counter()
        for x in g["wrong"]:
            if x[0]=="nosite": continue
            if x[0]=="dispatch": w["another override of the method"]+=1; continue
            right=x[6][0] if x[6] else None
            if right=="external" or right==[] : w["outside the project, linked to a local namesake"]+=1
            elif not [t for t in right if t[3] in b.CALLABLE]: w["a local variable or parameter"]+=1
            else: w["another definition of the name"]+=1
        out[tool]=(m,w)
    return total,out


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--split", default="dev")
    parser.add_argument("--tool", action="append", required=True)
    parser.add_argument("--workers", type=int, default=4)
    args = parser.parse_args()
    split = b.json.loads((Path(__file__).parents[1] / "golden/relations_corpus.json").read_text(encoding="utf-8"))[args.split]
    jobs = [(args.home.resolve(), args.split, language, repo, args.tool) for language, repos in split.items() for repo in repos]
    total, missed, wrong = Counter(), {t: Counter() for t in args.tool}, {t: Counter() for t in args.tool}
    with Pool(args.workers) as pool:
        for count, out in pool.imap_unordered(one, jobs):
            total += count
            for tool, (m, w) in out.items():
                missed[tool].update(m)
                wrong[tool].update(w)
    print(f"{'Calls found, percent':50}{'calls':>8}", *[f"{t:>10}" for t in args.tool])
    for name, n in total.most_common():
        print(f"{name:50}{n:8}", *[f"{100 - 100 * missed[t][name] / n:10.1f}" for t in args.tool])
    print("Wrong links, number")
    for name in WRONG:
        print(f"{name:58}", *[f"{wrong[t][name]:10}" for t in args.tool])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
