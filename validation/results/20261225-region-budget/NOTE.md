# Which lines to show under a token budget (2026-12-25)

Question: when the right files are found, does Findex spend a fixed number of tokens on the right lines?

**Short answer.** On both benchmarks the new line selection beats Semble 0.9.2 and the Findex before it, on repositories and
issues held out from tuning. But neither benchmark says much about *which* lines are chosen: Semble's labels are
almost all whole files, and in nine of ten SWE-Explore issues some file counts as needed from top to bottom. Two trivial
controls below beat Findex on parts of them. Read the gain as "spends the budget better", not as "finds the exact lines".

Code: `crates/findex-index/src/ranker/regions.rs`, frozen in commit 9c48d04 before any held-out data was scored.
Before = 2652b2a. Machine: Linux x64, 4 cores (not the Windows machine of earlier notes).

## Semble's recall at a token budget

Semble's own script, unmodified, at its commit b470e8324fa2, on all 1,251 questions: 0.827 / 0.910 / 0.964 / 0.985 at
500 / 1,000 / 2,000 / 4,000 tokens. Semble publishes 0.825 / 0.908 / 0.963 / 0.985. The benchmark is reproduced.

`token_budget.py` then scores both systems with functions imported from that script: same repositories at the pinned commits, same
labels, same tokenizer (cl100k_base), same rule. Findex is asked once per budget, because a budget is one of its arguments.

| 42 held-out repositories, 832 questions | 500 | 1,000 | 2,000 | 4,000 |
|---|---:|---:|---:|---:|
| **Findex, with model** | **0.931** | **0.971** | **0.983** | 0.983 |
| Findex, no model | 0.927 | 0.969 | 0.983 | 0.984 |
| Findex before, with model | 0.886 | 0.958 | 0.975 | 0.976 |
| Findex before, no model | 0.876 | 0.958 | 0.974 | 0.977 |
| Semble 0.9.2 | 0.834 | 0.910 | 0.958 | 0.982 |
| *Control: Semble, chunks cut to 10 lines* | 0.931 | 0.972 | 0.987 | 0.993 |
| *Control: Semble, chunks cut to 5 lines* | 0.966 | 0.984 | 0.989 | 0.991 |
| *Control: Semble, chunks cut to 3 lines* | 0.983 | 0.988 | 0.991 | 0.991 |

With the model against Semble (repositories resampled 10,000 times): +0.097 [+0.056, +0.144], +0.061 [+0.029, +0.103], +0.025
[+0.001, +0.054], +0.001 [−0.012, +0.015]. So it is ahead at 500, 1,000 and, narrowly, 2,000 tokens, and **level at 4,000**.
Against the Findex before: +0.045 [+0.020, +0.074], +0.013 [+0.004, +0.028], +0.008 [0.000, +0.021], +0.007 [0.000, +0.020].

**Overlap.** Four of the 42 repositories (axum, fmtlib, gin, requests) also supplied SWE-Explore development issues, on which the region weights were fitted;
other questions and labels, but not untouched repositories. Without them (38 repositories, 752 questions, `semble-heldout-strict.json`): Findex 0.932 / 0.974 / 0.984 / 0.984,
Semble 0.825 / 0.906 / 0.954 / 0.981, difference +0.108 [+0.065, +0.157], +0.068 [+0.033, +0.112], +0.030 [+0.005, +0.061], +0.003 [−0.011, +0.018].

**The control matters more than the win.** 1,462 of the 1,496 labels are whole files, so any line of the file counts and showing
less of each file raises the score. Semble with its own `max_snippet_lines` option set to 3 or 5 beats Findex here at 500 and 1,000
tokens; the 10-line cut is level with it, and ahead at 4,000. This is a property of the metric; three-line answers are not
better for a reader. On the development questions, Findex opening files at five lines instead of three scores
0.918 / 0.974 / 0.988 / 0.994 against 0.942 / 0.981 / 0.992 / 0.994, and 0.899 / 0.963 / 0.975 / 0.980 before the change: more than half of
the gain at 500 tokens is the shorter opening. Findex differs from trimmed chunks in that it uses leftover tokens to show more of
the likeliest files (17, 43, 101 and 269 lines at the four budgets).

A stricter reading, where Findex pays for every token of its rendered answer and scores zero when that exceeds the budget: 0.931 /
0.971 / 0.983 / 0.982, against 0.764 / 0.762 / 0.793 / 0.960 before. The old answers were over the budget in 453 of 3,328 cases because four characters
per token undercounts code; now 1 is.

## SWE-Explore: lines of real issues

The benchmark's own metrics on the first five regions (arXiv 2606.07297), at four budgets. `region_bench.py`. "Precision" is the share of shown lines that are
core, "context efficiency" the share that are core or optional, "needed files" the share of core files shown.

**Fresh: 140 issues of 11 repositories that no system had ever been scored on**, chosen by hash before the first
experiment (`validation/golden/explore_fresh.json`). Scored once. With the model:

| Budget | | precision | recall | F1 | context efficiency | needed files |
|---:|---|---:|---:|---:|---:|---:|
| 500 | Findex | **0.638** | 0.022 | 0.040 | **0.782** | 0.491 |
| | before | 0.491 | 0.017 | 0.029 | 0.608 | 0.389 |
| | Semble | 0.299 | 0.015 | 0.026 | 0.391 | 0.210 |
| 1,000 | Findex | **0.721** | **0.077** | **0.121** | **0.837** | 0.541 |
| | before | 0.306 | 0.025 | 0.039 | 0.469 | **0.580** |
| | Semble | 0.266 | 0.024 | 0.038 | 0.368 | 0.299 |
| 2,000 | Findex | **0.705** | **0.141** | **0.198** | **0.827** | 0.632 |
| | before | 0.294 | 0.040 | 0.059 | 0.480 | 0.631 |
| | Semble | 0.250 | 0.032 | 0.051 | 0.360 | 0.366 |
| 4,000 | Findex | **0.710** | **0.275** | **0.331** | **0.847** | 0.634 |
| | before | 0.292 | 0.059 | 0.081 | 0.470 | 0.634 |
| | Semble | 0.214 | 0.038 | 0.057 | 0.325 | 0.383 |

**Test: 237 issues of 32 repositories**, second use of this set (the ranking work scored it once). Findex / before / Semble:

| Budget | precision | recall | F1 | context efficiency | needed files |
|---:|---|---|---|---|---|
| 500 | 0.503 / 0.383 / 0.262 | 0.025 / 0.018 / 0.020 | 0.041 / 0.029 / 0.034 | 0.691 / 0.557 / 0.408 | 0.390 / 0.319 / 0.200 |
| 1,000 | 0.524 / 0.269 / 0.221 | 0.080 / 0.032 / 0.029 | 0.116 / 0.045 / 0.043 | 0.718 / 0.440 / 0.351 | 0.455 / **0.498** / 0.279 |
| 2,000 | 0.508 / 0.262 / 0.180 | 0.147 / 0.056 / 0.032 | 0.190 / 0.071 / 0.047 | 0.711 / 0.437 / 0.296 | 0.519 / 0.523 / 0.300 |
| 4,000 | 0.504 / 0.266 / 0.160 | 0.258 / 0.084 / 0.035 | 0.287 / 0.097 / 0.049 | 0.730 / 0.434 / 0.274 | 0.520 / 0.521 / 0.318 |

F1 at 2,000 tokens, against before: fresh +0.139 [+0.111, +0.166], test +0.119 [+0.096, +0.145]; against Semble +0.147 [+0.112, +0.183] and +0.143
[+0.123, +0.168]. On the test set at 500 tokens recall and F1 are not separable from Semble's. Without the model the numbers are 0.00 to 0.04 lower.
Every metric, view and interval is in the summary files.

### What a trivial rule achieves

Print the best ranked file from its first line until the budget is spent, with no choice of lines at all (`head-1`, same ranking).
This control was added after the fresh set was scored; nothing was changed because of it.

| | 1,000 tokens: precision / recall / needed files | 4,000 tokens: precision / recall / needed files |
|---|---|---|
| Fresh, Findex | 0.721 / 0.077 / **0.541** | 0.710 / 0.275 / **0.634** |
| Fresh, `head-1` | **0.773** / **0.124** / 0.307 | **0.762** / **0.344** / 0.307 |
| Test, Findex | 0.524 / 0.080 / **0.455** | 0.504 / 0.258 / **0.520** |
| Test, `head-1` | **0.558** / **0.124** / 0.239 | **0.551** / **0.282** / 0.239 |

`head-1` wins on line precision, recall and F1 and shows half as many of the needed files. The reason is in the labels: in 126 of 140 fresh issues
and 209 of 237 test issues, at least one file is core in 90% of its lines or more, because the agents behind the labels read it whole. So most of
the gain over the old Findex comes from **spending the budget on the likeliest files instead of spreading it evenly**, not from recognizing lines.

Only the other issues can tell one choice of lines from another. There are 28 in the test set and 14 fresh ones. F1 on them:

| | 500 | 1,000 | 2,000 | 4,000 |
|---|---:|---:|---:|---:|
| Test (28), Findex | 0.114 | 0.220 | 0.263 | 0.315 |
| before | 0.067 | 0.082 | 0.103 | 0.118 |
| Semble | 0.029 | 0.047 | 0.046 | 0.046 |
| `head-1` | 0.073 | 0.154 | 0.237 | 0.269 |
| Fresh (14), Findex | 0.129 | 0.232 | 0.255 | 0.279 |
| before | 0.077 | 0.087 | 0.089 | 0.110 |
| Semble | 0.053 | 0.072 | 0.098 | 0.098 |
| `head-1` | 0.107 | 0.183 | 0.288 | 0.337 |

Ahead of Semble and of the old Findex at every budget, with intervals above zero. Against `head-1` no difference is separable from zero.
**That Findex picks better lines inside a file than reading it from the top is not shown.**

## What got worse

- At 1,000 tokens an answer to a report shows fewer of the needed files than before: −0.039 [−0.091, −0.002] fresh, −0.044 [−0.066, −0.023] test. Tokens
  now go into more lines of the first files. At 500 tokens it shows more, at 2,000 and 4,000 about the same.
- F1 of single answers fell in 61 to 80 of 237 test reports, depending on the budget.
- Ten of 832 held-out questions lost recall at 500 tokens and one at 1,000 (52 and 14 gained); none at 2,000 or 4,000.
- Answers take about 2 to 3 ms longer.
- An answer now uses up to its budget where it stopped early before: a report at 4,000 costs 3,087 tokens on average, 2,410 before.

## What did not change

- **File ranking.** The same ranked files for all 1,251 Semble questions, with and without the model. For the 377 reports the same files in the same order; the
  list can be one longer because no place is reserved for a test. hit@1 0.750 fresh and 0.553 test, hit@5 0.950 and 0.852, before and after.
  In one question of 1,251 (with the model) the shown files change order, because of how definitions are fitted.
- **Source checks.** Every shown line is still read from the live file, compared with its hash and stripped of secrets. No network, no LLM, no new dependency.
- **The index.** Same format and size.

## Cost

`region_cost.py`, one worker, idle machine, 1,251 questions on 63 repositories, builds alternating:

| | median ms, 500 / 2,000 / 4,000 tokens | p95 ms, 2,000 | peak memory, median / largest | index all 63 | index size |
|---|---|---:|---|---:|---:|
| Before, no model | 8.3 / 8.6 / 8.8 | 30.4 | 14.0 / 43.6 MiB | 24.4 s | 229 MiB |
| After, no model | 10.3 / 11.3 / 11.9 | 39.5 | 15.7 / 49.0 MiB | 25.3 s | 229 MiB |
| Before, with model | 9.1 / 9.1 / 9.2 | 33.5 | 42.1 / 72.3 MiB | 29.6 s | 279 MiB |
| After, with model | 11.1 / 12.2 / 12.4 | 40.3 | 43.4 / 79.6 MiB | 29.3 s | 279 MiB |

Indexing code did not change; its differences are noise. The first version took twice the time of the old one; masking secrets and
counting tokens only for lines that compete removed most of that, with identical scores.

## How it works, and what was tried

`docs/architecture.md` describes the mechanism. Weights are fitted by `fit_regions.py` on the 167 development issues, cross-validated by repository: log loss 0.435 for files
(0.552 for a constant) and 0.693 for segments (0.695). The second number says it plainly: **inside a needed file, which segment is core
is barely predictable from these signals.** Allocation does most of the work.

| Tried on development data | Result |
|---|---|
| 13 line signals instead of 5 | no better |
| Similarity of each passage to the task, from the model | no better; removed |
| Constant value for every line | nearly as good on SWE-Explore |
| A reserved region for the likeliest test | replaced: a test competes with its own fitted chance (core in about 65% of cases when it ranks in the first 12) |
| Growth limit 0 / 0.1 / 0.2 / 0.3 at 4,000 tokens | F1 0.323 / 0.324 / 0.330 / 0.306; 0.2 kept |
| Opening files at 5 lines instead of 3 | level on line labels, lower on Semble's |

Development scores are in the `dev-*` files. They are not evidence: the weights and choices were made on them.

## Limits

- The 42 held-out Semble repositories were scored at file level twice before by the ranking work; this is their third use. No setting was chosen on them.
- The held-out runs were made on Linux. Windows CI ran the whole test suite and the release build (below), not these benchmarks.
- Labels are what solving agents read, not a human judgement. No agent session was run: nothing here shows that an agent fixes more or spends less.
- Semble returns chunks and has no budget argument; on SWE-Explore it gets the first chunks that fit, at most five. Its own defaults were used.
- 60 of the 237 test issues failed on the first run because two parallel downloads collided. They had no scores. After the download was
  repeated they were scored with the same executables (`--resume` checks the hashes) and added.
- Token counts inside Findex are an estimate. With cl100k_base, 7 of 948 test report answers were over their budget (106 before).
- Issues and scores are stored here by id only: the dataset is CC BY-NC-ND.

## False negatives

At 4,000 tokens 16 of 832 held-out questions still miss a labelled file (22 before, Semble 20). Growth stops where lines are unlikely to
be needed, so a needed line in an unlikely segment stays hidden; without that limit development recall at 4,000 is 0.318 instead of 0.312. An answer says when
something was left out, and asking with a larger budget shows more.

## Windows

This environment cannot run Windows programs. `CI / Windows Native` run 51720279258 on commit 9c48d04, which holds all of the Rust code: format, Clippy, all tests, release build and the offline
harnesses pass on `windows-latest`; tests and I/O harnesses pass on Windows Server 2022; tests pass on Rust 1.89; the dependency audit passes. **Not measured on Windows:** both
benchmarks, latency and memory. On Linux one test fails before and after this change (`file_inspection_obeys_ignore_admission_and_detects_stale_edits` expects a Windows path).

## Repeat it

`FINDEX_VALIDATION_HOME` is a work folder; Python needs `semble==0.9.2`, `tiktoken` and `psutil`. The model is read from beside the executable.

```
python validation/harness/token_budget.py --semble <semble checkout> --home <folder> --split test --exe new=<findex> --out <file>
python validation/harness/region_bench.py fetch --split fresh
python validation/harness/region_bench.py score --split fresh --semble --exe new=<findex> --out <scores>
python validation/harness/region_bench.py control --scored <scores> --exe new --out <file>
python validation/harness/region_cost.py --semble <semble checkout> --home <folder> --split all --exe old=<findex> --exe new=<findex> --out <file>
python validation/harness/fit_regions.py --help
```

Files: `*.json.gz` hold every question and issue; `*.summary.json` the means and intervals; `semble-heldout-paired.json` the paired differences quoted above;
`control-*.json` the `head` controls and the split by label; `cost-*.json` time and memory; `semble-official-reproduced.json` the output of Semble's script.
Executables (sha256): after 9456891c…, before e614889c….
