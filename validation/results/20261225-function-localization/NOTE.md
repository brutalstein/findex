# Function-level localization: which functions does a bug report want changed?

**Draft:** two measurements are still running; the marked parts and some of the listed files are missing.

2026-12-25. Rules, systems and targets were fixed in [PROTOCOL.md](PROTOCOL.md) before the held-out reports were scored. They were scored once.
A function the fix changed is not proof of a cause, and nothing here shows that an agent fixes more bugs.

## Verdicts

| Against | Verdict | Basis |
|---|---|---|
| (being measured) | <!--VERDICTS--> | |

## Held-out reports

Being measured. <!--HELD-->

## Public benchmarks

Run once each with their own labels. Findex numbers are ours; the others are **published, not rerun**.

Being measured. <!--PUBLIC-->

## Does the call graph help?

Not the order, on held-out reports. The same model without callers, callees and neighbours (`unrelated`) is ahead of the shipped one at hit@1 by 2.3 points
[0.0, 4.8] and level elsewhere; on the 213 smaller snapshots also at MRR (+1.6 [0.2, 3.0]) and behind at recall@20 (−2.1 [−4.1, −0.3]). In cross-validation over 923
repositories the relations had added 0.8 points of recall@10 [0.3, 1.2]. A step along calls with weights set by hand added nothing either.
What brings the accuracy is letting functions compete by the report's words, names, traces and file places; weights set by hand already give most of it.
Learned weights add 4.5 points of recall@20 [2.0, 7.3] and 4.0 of MRR [0.7, 7.3]; their 4.2 at hit@1 are within chance [−0.4, 8.9]. The relations stay because the answer prints them as evidence and because removing them after seeing this set would need a new one.
The trees over the linear order are not proven on held-out reports either.

## Where it fails

Of 261 held-out reports, 191 have a changed function in the first five. In 46 the right file is among the first five and the function is not; in 19 the file
is too low; in 5 nothing changed is among the 500 listed. So most of what is missing is choosing inside the right file, not finding candidates.
On SWE-bench Lite: 174 of 274, then 52, 19 and 29.

Not counted as misses, because no list of existing functions can hold them: 20 further reports whose fix changes no existing function, new files (37 of 281 reports),
lines outside functions (164) and other files (86). Projects whose ignore rules exclude their own sources get no suspects.

## Cost

Linux, idle machine, 53 development reports; before is `main` without this work. Medians, then 95th and 99th percentile.

| | Before | Now |
|---|---|---|
| Index | 158 / 1,543 / 2,120 ms | 160 / 1,561 / 2,179 ms |
| Answer to a report, server running | 9 / 32 / 40 ms | 25 / 157 / 276 ms |
| Answer to a report, new process | 25 / 57 / 78 ms | 82 / 307 / 654 ms |
| Peak memory | 13 / 24 / 27 MiB | 22 / 45 / 85 MiB |
| Tokens of a 2,000-token answer | 1,830 / 1,918 / 1,999 | 1,864 / 1,927 / 1,999 |

Resolving stops after 300,000 steps; the slowest development report took 1.5 s with four running at once. On SWE-bench Lite, four at once, the median was 1.3 s and
the slowest 4.1 s. No language model is called, so an answer costs nothing beyond the machine.
Published costs of the others: SWERank's reranker about 78,000 prompt tokens and 12.5 s on an A100, SpIDER 8,000 to 110,000 tokens and 5 to 10 s, LocAgent
234,000 tokens and 85 s.

## Did earlier work suffer?

- **Lines of an answer to a report** (167 development reports, 21 repositories): the list of functions takes room from the excerpts. First built with a quarter of the budget it
  cost too much, so it takes at most 15%, and a file named there is not named again. Without the local model:

  | Budget | Line precision, before → now | Line recall | A needed file shown |
  |---|---|---|---|
  | 500 | 0.487 → 0.491 | 0.024 → 0.018 | 0.370 → 0.343 |
  | 1,000 | 0.526 → 0.533 | 0.089 → 0.077 | 0.455 → 0.454 |
  | 2,000 | 0.505 → 0.506 | 0.171 → 0.152 | 0.606 → 0.601 |
  | 4,000 | 0.501 → 0.508 | 0.296 → 0.283 | 0.622 → 0.621 |

  So up to a quarter fewer needed lines at 500 tokens and 4% fewer at 4,000, in exchange for the list. File order is unchanged. Other questions do not run this code.
- **Relationships** on the development repositories: call sites 99.8 / 98.8 precision and recall, call edges 99.7 / 98.1, both as before.
- With 500, 1,000, 2,000 and 4,000 tokens the answer lists 1.4, 3.4, 7.5 and 9.9 functions on average (92 development reports), and one of them is a changed one in
  53%, 65%, 73% and 75%.

## Leakage

- The corpus excludes every repository that an earlier Findex benchmark or one of the public localization benchmarks uses. Fitting, development and held-out
  repositories are disjoint. `holdout2` was not opened.
- **SWE-bench Lite is not clean for Findex.** The older *file* ranking, whose score is one of the signals, was fitted on django, pytest, requests and
  pylint, which hold 130 of its 274 reports; the rest of its repositories were scored in earlier work. In Loc-Bench 36 of 558 reports come from fitted repositories, in
  SWE-PolyBench 14 (three.js).
- SweRankEmbed was trained on PyPI projects; its overlap with the held-out Python repositories was not checked. That could only help it.

## Changes after scoring

The ranking was not changed. Two fixes followed: the 15% share above, and a sum that ran in hash order and moved scores in the third decimal.
The shipped build gives the same first 20 functions as the scored one for all 261 reports, and the same list each time.

## Limits

- Accuracy and speed were measured on Linux. Windows CI builds the program and runs the tests; it does not measure.
- Reports are GitHub issues in which the fix changed code. Vague reports in other words than the code's remain hard: Findex matches words, SWERank meaning.
- The order was fitted on Python, JavaScript and TypeScript. Other languages were not measured.
- The protocol says SWERank ran in float32; it ran in bfloat16, as its published setup does.
- Labels count any changed line inside a function, comments included.

## Files

`holdout-all.txt` all reports; `holdout-with-swerank.txt` the comparison with SWERank; `scores.json.gz` every score per report; `predictions.json.gz` the first 20
functions per report and system; `public.txt`, `public.json.gz` the public benchmarks; `perf.json` cost; `regions.txt` excerpts.

    python validation/harness/fault_corpus.py --help
    python validation/harness/fault_bench.py  score --home DIR --split holdout --system findex=PATH --system bm25
    python validation/harness/fault_rivals.py --home DIR --model DIR --split holdout
    python validation/harness/fault_public.py run --home DIR --split lite --system findex=PATH

Data: SWE-rebench-V2 (Nebius, CC-BY-4.0), revision d7608f017a; SWE-bench Lite 97f9af8814; Loc-Bench V1 c44cf3b74e; SWE-PolyBench d56445f994; SpIDER-Bench 2c309b6a74.
Rivals: SweRankEmbed-Small 745d2a06 (CC-BY-NC-4.0, run only, neither shipped nor trained on), SweRank 36e3ae90, SpIDER 6c85679f, LocAgent 4935b557.
Published numbers: arXiv 2505.07849 (tables 1, 2, 8) and 2512.16956 (tables 3, 22).
