# Function-level localization, second round

2026-12-26. Rules were fixed in [PROTOCOL.md](PROTOCOL.md) and the build was committed (`a459663`) before `holdout2` was fetched. Every system ranked it once.
A function the fix changed is not proof of a cause, and nothing here shows that an agent fixes more bugs.

## Verdicts

| Question | Verdict |
|---|---|
| Better than the first round on fresh reports? | **Yes** at hit@1, recall@10 and MRR; hit@5 and recall@20 within chance |
| Targets: hit@1 60%, hit@5 85%, recall@20 90% | **All three missed**: 50.0%, 81.9%, 79.0% |
| Better for TypeScript? | MRR yes, 57.1 to 61.3 (+4.2 [0.6, 8.3]); hit@1 40.5% to 45.6% (+5.1 [−1.3, 12.5]) is within chance on 79 reports, hit@5 is the same. It is still the weakest language |
| Does the call graph help the order? | No. It is out of the order and stays as evidence next to the listed functions |
| Do embeddings help? | Too little to ship: hit@5 +0.8 points in cross-validation, hit@1 and MRR unchanged |
| Lines lost to the list of functions | Recovered at every budget |
| Time and memory | Slow answers and memory down by a third to a half; the median answer is no faster |
| Against SweRankEmbed-Small | **Ahead** on all 232 fresh reports, in small and in larger projects, on every primary measure |

## Fresh reports

232 reports of 93 repositories that no earlier run had seen, percent (`holdout2-all.txt`):

| | hit@1 | hit@5 | hit@10 | hit@20 | recall@10 | recall@20 | all@10 | MRR |
|---|---|---|---|---|---|---|---|---|
| **Improved** | 50.0 | 81.9 | 90.9 | 94.8 | 70.0 | 79.0 | 54.7 | 63.5 |
| First round | 45.3 | 80.2 | 87.1 | 93.5 | 66.7 | 77.3 | 52.2 | 60.1 |
| difference | **+4.7 [1.2, 8.6]** | +1.7 [−1.8, 5.5] | | | **+3.3 [0.8, 5.9]** | +1.7 [−0.5, 3.9] | +2.6 [0.0, 5.3] | **+3.4 [1.2, 5.7]** |
| Improved, first order only | 45.7 | 77.2 | 88.8 | 93.5 | 67.3 | 76.7 | 51.7 | 59.8 |
| BM25 over functions | 20.7 | 53.9 | 65.5 | 76.7 | 49.6 | 61.0 | 38.8 | 36.0 |

| hit@1 / hit@5 / recall@20 | Improved | First round |
|---|---|---|
| JavaScript (86) | 51.2 / 84.9 / 83.8 | 45.3 / 81.4 / 83.0 |
| Python (67) | 53.7 / 79.1 / 77.2 | 50.7 / 77.6 / 73.1 |
| TypeScript (79) | 45.6 / 81.0 / 75.4 | 40.5 / 81.0 / 74.7 |

This set is easier than the first one: the unchanged first-round build scores 80.2% at hit@5 here and 73.2% there. Only the paired differences say what this round changed;
"81.9% against 73.2%" would not.

Without a changed function in the first five: 42 reports, 46 before. In 23 the right file is among those five and the function is not (29 before), in 18 the file is too low (16), in one
nothing changed is listed. At the first place, 46 reports have the right file and the wrong function (49), 70 the wrong file (78).

### Against SweRankEmbed-Small

On the 194 reports whose snapshot has at most 1,500 functions, as registered (`holdout2-with-swerank.txt`):

| | hit@1 | hit@5 | recall@10 | recall@20 | all@10 | MRR |
|---|---|---|---|---|---|---|
| Improved | 51.0 | 83.0 | 72.7 | 81.6 | 58.2 | 64.6 |
| First round | 46.4 | 81.4 | 69.8 | 80.3 | 55.7 | 61.4 |
| SweRankEmbed-Small | 35.1 | 70.1 | 62.1 | 72.7 | 49.5 | 51.0 |
| improved − SweRankEmbed-Small | +16.0 [7.6, 24.3] | +12.9 [5.6, 20.0] | +10.6 [4.8, 16.3] | +8.9 [4.3, 14.0] | +8.8 [2.0, 15.4] | +13.7 [7.6, 19.8] |
| SpIDER with a perfect judge | 35.1 | 79.9 | 72.3 | 82.9 | 57.7 | 54.2 |

The other 38, up to 23,728 functions, all fitted into the 60 minutes, so every report was run. On those: hit@1 44.7 to 23.7 (+21.1 [5.3, 35.1]), hit@5 76.3 to 47.4
(+28.9 [7.9, 48.6]), recall@20 65.6 to 40.5 (+25.1 [11.3, 39.1]). Both lose accuracy in larger projects, the retriever more. On all 232 together: hit@1 +16.8 [9.5, 24.3],
hit@5 +15.5 [9.1, 22.3], recall@20 +11.6 [7.0, 16.7], MRR +14.9 [9.4, 20.6].

SweRankEmbed-Large and the SweRankLLM rerankers were not run (no GPU); their published numbers are ahead of Findex on SWE-bench Lite, as are those of SweRankEmbed-Small.

## What changed

1. **A closer look.** A linear order of all functions by their own 48 signals picks 100. Their files are read once more for 23 signals: the words of the title, the snippets, the
   names and the story, each met with the function's name, its code without comments and strings, its file and its folders; and what kind of code it is (throws, branches, returns, calls,
   async, exported, constructor). 150 trees of 16 leaves order these 100. They learn only from functions that got that far, so from hard negatives.
2. **No relations in the order.** Only the uses inside the listed functions are resolved, to print them. The same relations are shown as before on 40 development reports.
3. **A list that ends where the functions fall behind**, at most 15% of the budget, a path in full once, a shorter header, and fewer files that are only named.

## Cross-validation

3,893 reports of 923 repositories, five folds by repository (`cv.txt`):

| | hit@1 | hit@5 | recall@20 | MRR | TypeScript hit@1 / hit@5 |
|---|---|---|---|---|---|
| First round | 47.9 | 74.2 | 72.5 | 59.8 | 42.2 / 71.5 |
| Shipped now | 49.2 | 75.5 | 73.1 | 60.8 | 44.5 / 72.9 |
| without the closer look's text and shape signals, same trees | 47.8 | 74.5 | 72.4 | 59.7 | 42.8 / 70.8 |
| without what kind of code it is | 48.2 | 75.0 | 72.7 | 60.1 | 43.4 / 71.8 |

On the 299 `dev` reports the new order is within chance of the old one: hit@1 47.8 to 49.8, hit@5 70.6 to 70.6. The choice rests on cross-validation, which is thirteen times larger.

### Why TypeScript is behind

In 39% of its reports the first function is in the wrong file (JavaScript 33%, Python 29%); inside the right file the first choice is as good as in the other languages (74%, 76%, 73%).
So its weakness is finding the file, in larger projects with more files of similar names, often from reports that name a symptom and no code. The words of
folders and files help some; 27 of 79 fresh reports still start in the wrong file.

### Tried and rejected

| Tried | Result in cross-validation |
|---|---|
| Relations in the order, given the new signals | hit@1 49.0 without, 49.4 with, not clear of zero |
| Relations only where the first two functions are close (four thresholds) | no gain |
| Local embeddings (blink-code-16M: title, story, first sentence and name against function text; also word by word) | hit@5 +0.8 [0.2, 1.4], recall@20 +0.4, hit@1 0.0, MRR +0.4 [−0.1, 0.8]. It needs a second set of weights and a 17 MB model, so it is left out |
| Reranking by the old signals alone, compared inside the file and the list | hit@1 +0.1, hit@5 +0.4 |
| Words learned to go together, from reports to names and code | no gain |
| Mean of seven models | no gain |
| Trees of 4 or 8 leaves, other losses, 250 trees | equal or worse |
| Expected behaviour, comments, strings, signature line, coverage, functions inside and around as signals | dropped without loss |
| A closer look at 60 functions | hit@20 −0.5 [−0.9, −0.1] |

## Did earlier work suffer?

**Lines of an answer to a report** (167 development reports, `regions.json.gz`), line recall / a needed file shown, without the local model:

| Budget | Before the list existed | First round | Now | Now against before the list |
|---|---|---|---|---|
| 500 | 0.024 / 0.370 | 0.018 / 0.343 | 0.038 / 0.411 | +0.015 [0.009, 0.022] |
| 1,000 | 0.089 / 0.455 | 0.077 / 0.454 | 0.096 / 0.462 | +0.008 [0.004, 0.013] |
| 2,000 | 0.171 / 0.606 | 0.152 / 0.601 | 0.169 / 0.607 | −0.003 [−0.009, 0.003] |
| 4,000 | 0.296 / 0.622 | 0.283 / 0.621 | 0.294 / 0.623 | −0.002 [−0.006, 0.000] |

Precision is unchanged (0.50 to 0.54). Part of the gain at small budgets is the shorter header, not better choices.
The price is a shorter list at large budgets. On 90 development reports it holds 2.2, 4.0, 6.0 and 6.0 functions (1.3, 3.1, 6.8, 9.0 before), a changed one among them in
52%, 58%, 63% and 63% (51%, 60%, 67%, 70%). `findex locate` lists as many as asked for.

**Relationships** (Phase 2) on the development repositories: call sites 99.8 / 98.8 precision and recall, call edges 99.7 / 98.1, identical to before.

**Time and memory**, Linux, idle machine, 53 development reports, median / 95th / 99th percentile (`perf.json`):

| | First round | Now |
|---|---|---|
| Answer to a report, server running | 21.5 / 144 / 280 ms | 26.8 / 124 / 174 ms |
| Answer to a report, new process | 70 / 296 / 653 ms | 60 / 208 / 212 ms |
| Peak memory, new process | 21 / 45 / 84 MiB | 20 / 37 / 40 MiB |

The median with a running server did not improve; the same first-round build measured 24.9 ms the day before, so the difference is near the noise. What remains is
mostly parsing the files the listed functions use, for the printed relations.

## Leakage and limits

- `holdout2` was frozen with the corpus on 2026-12-24 and shares no repository with `train`, `dev` or `holdout`, nor with the benchmarks the corpus excludes. Nothing was changed after it was scored. It is now used up.
- The design was chosen on the same cross-validation that is reported above; those numbers are slightly flattering. The fresh ones are not affected.
- The public benchmarks were not run again. Their numbers in the first round belong to the older build.
- Accuracy and speed were measured on Linux. Windows CI builds the program and runs the tests.
- The order was fitted on Python, JavaScript and TypeScript. Other languages were not measured.

## Files

`holdout2-all.txt`, `holdout2-with-swerank.txt`; `scores.json.gz` every score per report; `predictions.json.gz` the first 20 functions per report and system; `cv.txt`; `perf.json`; `regions.json.gz`.

    python validation/harness/fault_corpus.py  fetch --home DIR --split holdout2
    python validation/harness/fault_bench.py   run --home DIR --split holdout2 --system improved=PATH --system phase3=PATH --system bm25
    python validation/harness/fault_rivals.py  --home DIR --model DIR --split holdout2 --most 1500
    python validation/harness/fit_functions.py closer --out DIR

Data: SWE-rebench-V2 (Nebius, CC-BY-4.0), revision d7608f017a. SweRankEmbed-Small 745d2a06 (CC-BY-NC-4.0, run only, neither shipped nor trained on).
