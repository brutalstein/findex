# Function-level localization: rules, written before the held-out reports were scored

Written 2026-12-25. The commit that adds this file holds the build that is scored; `holdout` had been fetched and labelled, not ranked or read.

**Question.** Given a report and the code before its fix, which existing functions did the fix change? A changed function is not proof of a cause.

**Data.** `validation/golden/fault_corpus.json`, frozen before tuning: SWE-rebench-V2 bug reports of repositories no earlier Findex benchmark and no public
localization benchmark uses, split by repository. `train` fitted the weights, `dev` chose the design, `holdout` (32 repositories per language) is scored once.
`holdout2` stays closed; it is for a changed build, should there be one.

**Units and labels** (`fault_corpus.py`): named functions and methods outside tests and built files. Label: a unit with a removed line in it, or a line added inside it.
Reports whose fix changes no existing function are counted and not scored. Added functions, new files and lines outside functions are counted apart.

**Systems.** All get the issue text and the snapshot, nothing else.

| Name | What it is |
|---|---|
| `findex` | `findex locate`, the build of this commit |
| `before` | main before this work: functions shown by `findex context` at 8,000 tokens, in its order |
| `files` | that build's file ranking, BM25 inside each file, the best of every file first |
| `bm25` | BM25 over functions |
| `swerank` | SweRankEmbed-Small, the published retriever, 1,024 tokens per function, float32 on a CPU |
| `spider-bound` | SpIDER's published setting over that ranking with a judge that is always right. Its real judge is a paid model, so this is its ceiling, not a run |
| `plain`, `graph` | words and file rank with weights set by hand; the same plus one step along calls from and to the best functions (weight chosen on `dev`) |
| `unrelated`, `linear` | the learned order without callers, callees and file; without trees |

**Primary comparison:** `findex` against `swerank`: hit@1, hit@5, recall@10, recall@20, all@10 and MRR; difference with a 95% interval from resampling repositories.
Won or lost needs an interval that excludes zero; otherwise tied. Dense retrieval of all 301,949 units takes too long on this machine, so it is run, and compared, on
the 231 reports whose snapshot has at most 1,500 units. The other systems are scored on all.

**Targets,** set beforehand, reported whether met or not: hit@1 60%, hit@5 85%, recall@20 90%.

**Public benchmarks** (`fault_public.py`): SWE-bench Lite, Loc-Bench and SWE-PolyBench by their own labels and rules, next to published numbers, which were not rerun.
Not run: SweRankEmbed-Large and the SweRankLLM rerankers (7B and larger, need a GPU); SpIDER with its judge and LocAgent (paid model calls).
