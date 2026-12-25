# Whole issue reports (2026-12-25)

Question: given a pasted bug or feature report, does the first file named belong to the fix?

Data: SWE-Explore (arXiv 2606.07297), which pairs SWE-bench-style reports with the files the accepted fix changed and
the lines solving agents read. `validation/golden/explore_split.json` splits its repositories by hash: 32 for development (167
issues), 32 for testing (237 issues), no repository in both. The dataset is CC BY-NC-ND, so only issue ids and
our scores are stored here. Every system gets the same tree at the commit before the fix and the same text, cut at 8,000 bytes.

The code and weights were frozen before the test repositories were scored. **They were scored once.**

| 237 held-out reports | hit@1 | hit@5 | hit@10 | MRR | core files shown | precision | context efficiency |
|---|---:|---:|---:|---:|---:|---:|---:|
| Findex, with model | 0.544 | 0.852 | 0.882 | 0.670 | 0.522 | 0.269 | 0.434 |
| Findex, no model | 0.536 | 0.835 | 0.869 | 0.659 | 0.516 | 0.266 | 0.426 |
| Findex before this change, with model | 0.456 | 0.717 | 0.793 | 0.568 | 0.313 | 0.325 | 0.449 |
| Findex before this change, no model | 0.443 | 0.662 | 0.760 | 0.551 | 0.300 | 0.312 | 0.429 |
| Semble 0.9.2 | 0.384 | 0.637 | 0.730 | 0.505 | 0.324 | 0.144 | 0.252 |

hit@k and MRR look for a file the fix changed. The last three columns are the benchmark's own, on the first five regions:
the share of core files shown, and the share of shown lines that are core, or core or optional.

Differences in hit@1, 5,000 resamples of repositories: against Semble +0.152 [+0.083, +0.224] without the model and +0.160
[+0.078, +0.246] with it; against the previous Findex +0.093 [+0.031, +0.162] and +0.089 [+0.015, +0.157]. The model itself adds
+0.008 [−0.022, +0.039], which is nothing we can claim.

What did not improve: precision fell from 0.312 to 0.266 ([−0.107, +0.012]) because five regions are always shown. In
31 of 237 reports (28 with the model) no changed file is in the first ten. Semble misses 64 this way.

Median time per report with eight issues running at once: 38 ms, 111 ms before, Semble 78 ms (in process). That is a
loaded machine, so read it as a comparison, not as the time you will see.

`held-out.json` has every score by issue id. `development-before.json` is the starting point on the development issues.

## How it was built

On development issues the old router sent 136 of 166 reports to the wrong kind of search, because a report nearly
always contains a word such as "calls", "test" or "change". Reports now have their own reader (`report.rs`) and their own weights,
fitted on at most five issues from each development repository (119). Cross-validated by repository: hit@1 0.538 without the
model and 0.588 with it (0.370 and 0.403 before; Semble 0.303). At the default budget of 2,000 tokens, core files shown on the same issues:
0.537. That last number uses weights fitted on those issues.

Tried on development issues and dropped:

| Idea | Result |
|---|---|
| Commit history: how often, how recently and with which words a file was changed (96 issues, median 5,150 commits) | no consistent gain; between −0.02 and +0.02 hit@1 |
| Following test files to the source they name or use | +0.007 MRR, within noise |
| Separate signals for stack frames and quoted names | weights near zero; only about five reports have a trace |
| More or fewer report words, other text lengths for the model | no gain |
| Region sizes from 10 to 1,000 lines, limits from 30 to 120 | little difference |

Without the signal for places named in the report MRR falls from 0.674 to 0.663; without the title signal to 0.652.

## Limits

- Finding the file is not explaining the bug. Findex calls these files suspects and does not name a cause.
- No agent session was run, so nothing here shows that an agent fixes more bugs or spends less.
- "Core" lines are what successful agents read, not a human judgement.
- The reports are mostly from well-known open source projects. A one-line complaint is a question, not a report, and is ranked as before.

## Short questions

`semble_bench.py --split all` on all 1,251 published questions, before and after: the same ten files in the same order for
every question with the model, without it, and in the agent wording (3,753 answers).

## Repeat it

```powershell
python validation/harness/explore_bench.py fetch --split test
python validation/harness/explore_bench.py score --split test --systems findex,semble --exe <findex.exe> --out <new folder>
python validation/harness/report_signals.py --ablate   # development issues only
```
