# Findex Engineering Benchmarks

Reproducible measurements. Every benchmark entry records: ID, source commit,
binary identity, dataset, environment, hardware, configuration, command,
repetition count, baseline result, new result, absolute/relative difference,
accuracy impact, resource impact, validity, promotion decision, and evidence
location.

Historical results are never replaced; both baseline and later measurements are
preserved.

## Benchmark conventions

- All timestamps UTC.
- `NOT MEASURED` means no data; never an estimated value.
- Benchmarks are valid only when hardware and dataset match between baseline
  and new result.
- Raw structured evidence lives under `validation/results/<run-id>/`.

## Benchmark index

| ID | Source commit | Dataset | Platform | Status | Baseline | Current | Change | Evidence |
|---|---|---|---|---|---|---|---|---|
| FX-BM-001 | 501bbae | 65 historical issues | Windows x64 | Historical | hit@1 40.0% | hit@1 ~44.6% | +4.6pp | validation/results/* |
| FX-BM-002 | 501bbae | 65 historical issues | Windows x64 | Historical | recall@10 79.2% | recall@10 ~80.8% | +1.6pp | validation/results/* |
| FX-BM-003 | 501bbae | 115 navigation queries | Windows x64 | Historical | hit@1 0.982 (Findex compact) | same | 0 | validation/results/20261027-performance-comparison/ |
| FX-BM-004 | 501bbae | 115 navigation queries | Windows x64 | Historical | tokens 222 (Findex compact) | same | 0 | validation/results/20261027-performance-comparison/ |
| FX-BM-005 | 0490018 | — | Windows x64 | NOT MEASURED | — | — | — | None |
| FX-BM-008 | 91d7ab2 (code = main f0501da) | 65 historical issue titles, frozen | Windows x64 | Measured 2026-10-30 | hit@1 0.446, MRR 0.581, hit@10 0.831, gold recall@10 0.808 (`findex context`) | git grep words: 0.062 / 0.253 / 0.646 / 0.626; `findex search` (frozen main caf33fa): 0.154 / 0.297 / 0.692 / 0.667 | vs FX-BM-001/002 +0.0pp: confirms 44.6% / 80.8% on HEAD | validation/results/20261030-localization-head/ |
| FX-BM-009 | HEAD + BM25 score rounding | 115 frozen definition queries (55 held-out), three native MCP servers | Windows x64 | Measured 2026-10-30 | 2026-10-27 run (`20261027-final-comparison`): Findex compact 222 (55) / 263.8 (115) mean raw tokens, hit@1 0.982 / 0.974; codebase tree 240.3 / 266.4; Graphify 2,663 / 2,275 | Findex compact 206 (55) / 243.0 (115) tokens, hit@1 0.982 / 0.974, p50 2.5 ms; competitors unchanged | -7.2% / -7.9% Findex tokens, accuracy and hit lists unchanged; codebase-memory still lower on `requests` (207.4 vs 209.4) | validation/results/20261030-payload-head/ (aborted first attempt kept in `-aborted`) |
| FX-BM-010 | HEAD, repaired live harness | 4 single-definition tasks (fmt x2, requests, ripgrep), Claude Haiku via subscription, 1 repetition | Windows x64 | Measured 2026-10-30 (R4, R5) | R4: Findex 4/4, 78,951 tokens/session; Graphify 4/4, 80,991; codebase-memory 3/4, 96,272 | R5 (Findex hint names the upfront `findex_context`): Findex 4/4, 54,853; Graphify 4/4, 74,736; codebase-memory 3/4, 89,419 | R5: Findex -26.6% vs Graphify, -38.7% vs codebase-memory; unchanged arms moved about 7% between rounds; four tasks, one repetition | validation/results/20261030-claude-live-r4/, validation/results/20261030-claude-live-r5/ |
| FX-BM-011 | HEAD (no Findex change since R5), four fresh tasks | 4 new single-definition tasks (ripgrep, fmt, requests x2), Claude Haiku via subscription, 1 repetition | Windows x64 | Measured 2026-10-30 (R6) | R5 tasks: Findex 4/4, 54,853 tokens/session | R6: Findex 4/4, 54,400; Graphify 3/4, 103,064; codebase-memory 2/4, 109,448 (invalid sessions counted as failures) | Pooled R5+R6 (8 tasks): Findex 8/8, Graphify 7/8, codebase-memory 5/8; advantage is mainly the upfront tool, not retrieval quality | validation/results/20261030-claude-live-r6/ |
| FX-BM-012 | HEAD + vendored/docs path weights in concept ranking | 65 frozen issue-localization tasks (37 dev / 28 test), no model calls | Windows x64 | Measured 2026-10-30 (R7) | R3: hit@1 0.446, hit@10 0.831, MRR 0.581, recall@10 0.808 | hit@1 0.462, hit@10 0.846, MRR 0.593, recall@10 0.823 | Five tasks up (requests-711 rank 12 to 3, requests-971 9 to 7, requests-575 2 to 1, fmt-3631 12 to 11, fmt-2642 6 to 5), none down; weights 0.5 / 0.7 fixed a priori, not fitted; targets 0.60 / 0.90 unmet; rivals not measurable on this dataset | validation/results/20261030-localization-weights/ |
| FX-BM-013 | HEAD + BM25 length-normalisation relaxed (b 0.75 to 0.3) in concept ranking | 65 frozen issue-localization tasks (37 dev / 28 test), no model calls | Windows x64 | Measured 2026-10-30 (R8) | R7: hit@1 0.462, hit@10 0.846, MRR 0.593, recall@10 0.823 (dev 0.459 / test 0.464 hit@1) | hit@1 0.538, hit@10 0.892, MRR 0.670, recall@10 0.869 (dev 0.541 / test 0.536 hit@1) | 19 tasks up, 5 down: ripgrep-2524 1 to 3, ripgrep-2574 1 to 2, ripgrep-2645 4 to 6, ripgrep-2658 11 to 13, fmt-4053 11 to 12; b = 0.3 is a round value picked before measuring (no literature value found for source files), no second value tried; targets 0.60 / 0.90 still unmet | validation/results/20261030-localization-length/ |
| FX-BM-014 | HEAD + symbol-name field in concept ranking; rivals measured offline | 65 frozen issue-localization tasks (37 dev / 28 test), Findex vs Graphify (`extract --code-only`, `query --budget 8000`) vs codebase-memory (`index_repository`, `search_graph`), no model calls | Windows x64 | Measured 2026-10-30 (R9) | R8 Findex: hit@1 0.538, MRR 0.670, recall@10 0.869; rivals not measured | Findex hit@1 0.585 (dev 0.568 / test 0.607), hit@10 0.892, MRR 0.697, recall@10 0.869; codebase-memory 0.246 / 0.723 / 0.400 / 0.705; Graphify 0.123 / 0.785 / 0.322 / 0.723; git grep 0.062 / 0.646 / 0.253 / 0.626 | 11 tasks up, 2 down vs R8 (ripgrep-1757 1 to 2, fmt-1747 5 to 6); symbol-name weight 1 chosen on dev from five configs (proximity feature tried and dropped), then confirmed once on test; rivals use their documented query surfaces with the raw issue title and were not tuned for natural-language input; Findex returns more bytes per query (13.0 KB mean) than codebase-memory (4.8 KB); recall@10 target 0.90 still unmet | validation/results/20261030-localization-symbols/ (`localization.json`, `localization-rivals.json`) |
| FX-BM-015 | HEAD (symbol-name field build), live harness `localization_live.py` | 8 held-out test-split issues (fmt, requests, ripgrep, zod; 2 each), Claude Haiku via subscription, 20-turn cap, 1 repetition, 32 sessions | Windows x64 | Measured 2026-10-30 (R10) | No earlier live localization measurement | Correct first file: Findex 4/8, codebase-memory 4/8, Graphify 3/8, no tool 3/8; valid sessions 5/6/4/4 of 8; tokens per session 420,352 / 716,021 / 657,830 / 631,956 | Findex ties codebase-memory on accuracy at 33-41% fewer tokens; eight issues, one repetition, differences within noise; three Findex turn-cap failures despite offline gold rank 1 on seven of eight issues; aborted 10-turn attempt kept separately (37 sessions used in total) | validation/results/20261030-localization-live/ (`NOTE.md`) |
| FX-BM-016 | HEAD + `ranked files` line in concept output | Same 8 issues, Findex arm only, 8 sessions | Windows x64 | Measured 2026-10-30 (R11) | R10 Findex: 4/8 correct, 5/8 valid, 13.1 turns, 420,352 tokens per session | 6/8 correct, 7/8 valid, 5.0 turns, 143,014 tokens per session | 2 issues up (requests-3844, zod-1046), none down; -66% tokens per session; designed after reading the R10 failures on these issues, so not independent; rivals not re-run; remaining losses ripgrep-2122 (model overrode the ranking) and zod-2184 (gold ranks 16th) | validation/results/20261030-localization-live-ranked/ (`NOTE.md`) |
| FX-BM-017 | HEAD (ranked-files build), Codex live harness `tool_comparison_live.py --client codex` | 4 fresh single-definition tasks (ripgrep x2, fmt, requests), `gpt-5.6-luna` at low effort via ChatGPT subscription, 1 repetition, 12 sessions | Windows x64 | Measured 2026-10-30 (R12) | R0 Codex navigation (2 tasks): Findex 1.00 at 74,764 tokens per session, Graphify 1.00 at 108,640 | Findex 4/4 correct, 4/4 valid, 62,825 tokens per session; Graphify 3/4, 4/4, 165,062; codebase-memory 3/4, 3/4, 181,407 | Findex -62% total tokens vs Graphify, -65% vs codebase-memory; on uncached input -10% and -23%; four tasks, one repetition, different task sets per round | validation/results/20261030-codex-live-r12/ (`NOTE.md`) |
| FX-BM-021 | working tree on 5a074e6 (exe sha256 4aaff904) | Semble benchmark, 42 held-out repositories, 832 questions | Windows x64 | Measured 2026-12-25, run once | Semble 0.9.2: NDCG@10 0.865, hit@1 0.757, recall@10 0.975 | with model 0.895 / 0.820 / 0.971; without 0.873 / 0.778 / 0.966 | +0.030 [+0.009, +0.052]; +0.008 [−0.012, +0.031] | validation/results/20261225-semble-heldout/ |
| FX-BM-022 | same | 120 frozen issue titles (65 + 55) | Windows x64 | Measured 2026-12-25 | Semble: hit@1 0.483, hit@10 0.900, MRR 0.626 | with model 0.525 / 0.942 / 0.667; without 0.442 / 0.950 / 0.610 | hit@1 +0.042 [−0.033, +0.117] with model | validation/results/20261225-semble-issues/, 20261225-issue-regression/ |
| FX-BM-023 | working tree on 5a074e6 (exe sha256 8c8b59bb) | Semble benchmark, 42 held-out repositories, 832 questions, original and agent-phrased | Windows x64 | Measured 2026-12-25, second use of the split | Semble 0.9.2: NDCG@10 0.865 original, 0.814 agent-phrased | with model 0.897 / 0.887; without 0.878 / 0.868 | original +0.032 [+0.012, +0.054], +0.013 [−0.009, +0.036]; agent-phrased +0.073 [+0.049, +0.098], +0.054 [+0.028, +0.082] | validation/results/20261225-round2/ |
| FX-BM-024 | same | 120 issue titles; 109 commit subjects (zod, ripgrep) | Windows x64 | Measured 2026-12-25 | Semble hit@1 / hit@10: 0.483 / 0.900; 0.385 / 0.954 | with model 0.517 / 0.925; 0.440 / 1.000. Without 0.458 / 0.942; 0.459 / 0.963 | hit@1 with model +0.033 [−0.042, +0.108]; +0.055 [−0.018, +0.128] | validation/results/20261225-round2/issues/, validation/results/20261225-round2/commits/ |
| FX-BM-025 | same | 419 development questions, one worker | Windows x64 | Measured 2026-12-25 | 17.9 ms median before; Semble 2.2 ms | 6.1 ms median, 54.3 ms p95 | about 2.9 times faster than before | validation/results/20261225-round2/dev-speed-one-worker/ |
| FX-BM-026 | SQLite 3.54.1 upgrade (RUSTSEC-2026-0459) | same 419 development questions, one worker, no model, two runs each | Windows x64 | Measured 2026-12-25 | 5.8 and 5.7 ms median before | 6.3 and 6.2 ms median | about 0.5 ms slower; ranking scores identical | validation/results/20261225-sqlite-354 |
| FX-BM-027 | feat/issue-reports (exe sha256 83184e8d) | SWE-Explore, 32 held-out repositories, 237 whole issue reports | Windows x64 | Measured 2026-12-25, run once | Before: hit@1 0.443, hit@5 0.662; Semble 0.384 / 0.637 | 0.536 / 0.835; with model 0.544 / 0.852 | hit@1 against Semble +0.152 [+0.083, +0.224]; against before +0.093 [+0.031, +0.162]; precision 0.312 to 0.266 | validation/results/20261225-issue-reports/ |
| FX-BM-028 | same branch (exe sha256 7b63c666) | Semble benchmark, all 1,251 questions, three configurations | Windows x64 | Measured 2026-12-25 | exe sha256 6a8f89c7 | the same ten files in the same order for all 3,753 answers | none | validation/results/20261225-issue-reports/NOTE.md |
| FX-BM-029 | `findex look` | sharkdp/hexyl and n8n-io/n8n, real GitHub | Windows x64 | Measured 2026-12-25 | new command | 28 of 28 checks (19 of 19 in the run that also timed n8n); n8n (39,614 files) 163 s the first time including the download, 0.1 s to show the map again, 3.3 s per question from the command line, 619 MB of index | not compared with another tool | validation/results/20261225-look/ |
| FX-BM-030 | 9c48d04 (exe sha256 9456891c) | Semble's recall at 500 / 1,000 / 2,000 / 4,000 tokens, 42 held-out repositories, 832 questions | Linux x64 | Measured 2026-12-25, third use of the split | before 0.886 / 0.958 / 0.975 / 0.976; Semble 0.834 / 0.910 / 0.958 / 0.982 | with model 0.931 / 0.971 / 0.983 / 0.983; without 0.927 / 0.969 / 0.983 / 0.984 | against Semble +0.097 [+0.056, +0.144], +0.061, +0.025 [+0.001, +0.054], +0.001 [−0.012, +0.015]; Semble cut to 3 lines beats both | validation/results/20261225-region-budget/ |
| FX-BM-031 | same | SWE-Explore lines, 140 fresh issues (once) and 237 test issues (second use), 2,000 tokens, with model | Linux x64 | Measured 2026-12-25 | F1 before 0.059 and 0.071; Semble 0.051 and 0.047 | 0.198 and 0.190 | against before +0.139 [+0.111, +0.166], +0.119 [+0.096, +0.145]; reading the best file from the top scores 0.302 and 0.259 | validation/results/20261225-region-budget/ |
| FX-BM-032 | same | cost of an answer, 1,251 questions, one worker, 2,000 tokens, no model | Linux x64 | Measured 2026-12-25 | 8.6 ms median, 30.4 ms p95, 14.0 MiB median peak | 11.3 ms, 39.5 ms, 15.7 MiB | same ranked files for every question; index unchanged | validation/results/20261225-region-budget/ |
| FX-BM-033 | relations_bench, held-out 1 | caller-to-callee pairs, 20 repositories, pooled P / R / F1 | Linux x64 | Measured 2026-12-25 | 0.815 / 0.076 / 0.139 | 0.997 / 0.980 / 0.989 | Codegraph 0.909, Repowise 0.898 F1 | validation/results/20261225-semantic-relations/ |
| FX-BM-034 | relations_bench, held-out 2 | the same, 12 repositories, as registered | Linux x64 | Measured 2026-12-25 | 0.861 / 0.085 / 0.155 | 0.927 / 0.905 / 0.916 | Codegraph 0.882, Repowise 0.899 F1; call sites 0.771 against 0.858 and 0.880 | validation/results/20261225-semantic-relations/ |
| FX-BM-035 | relations_chains, held-out 2 | callers up to three calls away, shipped tool, P / R | Linux x64 | Measured 2026-12-25 | — | 0.981 / 0.921 | recall on development 0.277 before the walk was repaired | validation/results/20261225-semantic-relations/ |
| FX-BM-036 | relations_perf | callers of one definition over MCP, new question, median; slowest p99 | Linux x64 | Measured 2026-12-25 | 2.3–105 ms; 196 ms | 1.4–3.5 ms; 1,096 ms | Codegraph 0.2 ms; 2.8 ms | validation/results/20261225-semantic-relations/ |
| FX-BM-037 | fault_bench, 52cf7b9 | changed functions, 261 held-out reports, 94 repositories, hit@1 / hit@5 / recall@20 | Linux x64 | Measured 2026-12-25, run once | 0.165 / 0.425 / 0.502 | 0.479 / 0.732 / 0.733 | on 213 reports 0.474 / 0.732 / 0.742, SweRankEmbed-Small 0.286 / 0.577 / 0.615; targets 0.60 / 0.85 / 0.90 missed | validation/results/20261225-function-localization/ |
| FX-BM-038 | fault_public, 52cf7b9 | SWE-bench Lite and Loc-Bench, all functions in the first ten | Linux x64 | Measured 2026-12-25 | new | 0.661 and 0.597 | SweRankEmbed-Small as published 0.745 and 0.586 | validation/results/20261225-function-localization/ |
| FX-BM-039 | fault_public, 52cf7b9 | SWE-PolyBench recall@20, Python / JavaScript / TypeScript | Linux x64 | Measured 2026-12-25 | new | 0.55 / 0.64 / 0.50 | published, other label rules: SweRankEmbed-Small 0.42 / 0.52 / 0.29; SpIDER up to 0.60 / 0.66 / 0.48 | validation/results/20261225-function-localization/ |
| FX-BM-040 | fault_perf | answer to a report over MCP, 53 reports, p50 / p95 / p99 | Linux x64 | Measured 2026-12-25 | 9 / 32 / 40 ms | 25 / 157 / 276 ms | peak memory p99 27 to 85 MiB | validation/results/20261225-function-localization/ |
| FX-BM-041 | fault_bench, `holdout2` | hit@1 / hit@5 / recall@20 of changed functions, 232 fresh reports | Linux x64 | Measured 2026-12-26 | 45.3 / 80.2 / 77.3 | 50.0 / 81.9 / 79.0 | hit@1 +4.7 [1.2, 8.6], others within chance | validation/results/20261226-function-localization-2/ |
| FX-BM-042 | fault_perf | answer to a report over MCP, 53 reports, p50 / p95 / p99 | Linux x64 | Measured 2026-12-26 | 21.5 / 144 / 280 ms | 26.8 / 124 / 174 ms | peak memory p99 84 to 40 MiB | validation/results/20261226-function-localization-2/ |
| FX-BM-043 | region_bench dev | line recall at 500 / 1,000 / 2,000 / 4,000 tokens, 167 reports | Linux x64 | Measured 2026-12-26 | 0.018 / 0.077 / 0.152 / 0.283 | 0.038 / 0.096 / 0.169 / 0.294 | before the list 0.024 / 0.089 / 0.171 / 0.296 | validation/results/20261226-function-localization-2/ |

## Notes

- **FX-BM-018, 2026-10-30 retrieval-integrity continuation (base 28842c5,
  branch fix/retrieval-integrity):** paired 65-task localization at 1,200 tokens retains
  58.46% hit@1 / 86.92% gold recall@10. Explicit JSON rank propagation moves
  fmt-2695 gold rank 3 to 4 (MRR 0.696150 to 0.694868); no ranking weights
  changed. 115 native MCP navigation hit lists remain identical. Real
  rust-analyzer SCIP: 6/6 CLI/MCP cases. Native stale-prefix semantic oracle:
  frozen binary fails, candidate passes. Windows source gates: 249 Rust / 63
  Python tests, fmt, Clippy and release pass. Baseline is the session-start
  executable, not an independently rebuilt source baseline. See
  [binary identities, measurements and limits](RETRIEVAL_INTEGRITY_20261030.md)
  and [raw evidence](../../validation/results/20261030-retrieval-integrity).

- **FX-BM-019, 2026-10-30 fresh localization holdout (frozen at 3046902, previous
  binary `6528a1423f14`):** 55 real closed issues (requests 19, ripgrep 25, fmt 11; zod
  exhausted), disjoint from the 65 exposed tasks, 8,000-token budget. `findex context`: hit@1
  0.364, hit@3 0.691, hit@10 0.745, gold recall@10 0.706, MRR 0.529; dev half 0.250 / test
  half 0.481 hit@1 (n=28/27, standard error about 6 points at n=55). The same binary scores
  0.585 / 0.869 on the exposed 65. Targets (60% / 90%) unmet. Raw evidence and protocol:
  [v2 baseline](../../validation/results/20261030-localization-v2-baseline).
- **FX-BM-020, 2026-10-30 report-routing change (commit d4718e9, binary `b767d40c2b`):**
  paired against `6528a1423f14` on the same tasks. Fresh 55: recall@10 0.706 to 0.761, hit@10
  0.745 to 0.800, hit@3 0.691 to 0.727, hit@1 0.364 to 0.345, MRR 0.529 to 0.538; the held-out
  test half is unchanged (no test task routes differently). Exposed 65: recall@10 0.869 to
  0.900, hit@10 0.892 to 0.923, hit@1 0.585 unchanged. Candidate decomposition on the 65 dev
  tasks: 0 gold files outside the 128-candidate window, 2 never matched, 14 deeper than rank
  10. Term coverage, term proximity and weight sweeps were rejected. See
  [fresh](../../validation/results/20261030-localization-v2-hybrid),
  [exposed](../../validation/results/20261030-localization-v1-hybrid) and
  [dev experiments](../../validation/results/20261030-recall-dev-experiments).

- **FX-BM-021, 2026-10-30 rivals on the fresh holdout (offline, no model calls):** same 55 frozen issue
  titles, file-ranking proxy. hit@1 / gold recall@10: Findex 0.345 / 0.761, git grep words 0.164 / 0.606,
  codebase-memory 0.127 / 0.461, Graphify 0.036 / 0.461. Findex leads on every metric of this proxy; it is
  not a verdict on graph questions the rivals target. See
  [rivals](../../validation/results/20261030-localization-v2-rivals).

- FX-BM-001/002 are historical reported measurements from commit 501bbae; they
  have not been re-verified on HEAD (0490018). See ISSUE FX-20261029-001.
- FX-BM-005/006/007 are placeholders for HEAD benchmarks; no profiling or
  timing data has been collected on the current commit.

## Planned benchmarks

- Cold indexing time (small/medium/large/very large repos)
- Incremental indexing time after single-file and bulk edits
- Query p50/p95/p99 latency
- Memory peak during indexing and query
- Candidate recall@k independent of final ranking
- FTS5 BM25 score ordering correctness (fixture-based)

- FX-BM-008 (2026-10-30): the historical hit@1 44.6% and recall@10 80.8% are re-verified on HEAD with `validation/harness/localization.py` (no model calls). `findex context` returns a mean of 12,950 bytes per query; the 60% / 90% targets are still unmet. The run used `FINDEX_VALIDATION_HOME` outside `%LOCALAPPDATA%` because the Claude desktop app virtualizes writes below it.
