# Findex and Semble on 42 held-out repositories (2026-12-25)

Benchmark: MinishLab/semble at b470e832, 63 pinned repositories. `validation/golden/semble_split.json` was
frozen before any score: 21 repositories for development, 42 for this test. Test questions were not
read while developing. The code was frozen first and each configuration ran once.

| 832 questions | NDCG@10 | hit@1 | recall@10 | architecture | semantic | symbol |
|---|---:|---:|---:|---:|---:|---:|
| Findex, with model (`with-model/`) | 0.895 | 0.820 | 0.971 | 0.862 | 0.898 | 0.942 |
| Findex, no model (`lexical/`) | 0.873 | 0.778 | 0.966 | 0.830 | 0.875 | 0.943 |
| Semble 0.9.2 (`with-model/`) | 0.865 | 0.757 | 0.975 | 0.823 | 0.858 | 0.965 |

Difference from Semble in NDCG@10, 10,000 resamples of repositories: +0.030 [+0.009, +0.052] with the model,
+0.008 [-0.012, +0.031] without. See `model-vs-semble.json` and `lexical-vs-semble.json`.

Limits:
- Scored by file. Semble scores chunks; by its own rule it gets 0.8655 here, the same.
- The benchmark is Semble's. Findex was fitted on other repositories of the same benchmark, which helps it with
  that style of question. The 120 issues in `../20261225-semble-issues/` are the check outside it: Findex with the
  model is ahead there, but within chance.
- Findex used an 8,000-token budget, and its ranking is the `ranked` list followed by the evidence order.
- Both systems use the same embedding table, blink-code-16M-int8. Semble also uses `shimmer`; Findex does not.
- Other rivals were not rerun. Semble publishes, for all 63 repositories: CodeRankEmbed 0.839, ColGREP 0.693,
  codebase-memory 0.630, grepai 0.561, ripgrep 0.126. Those numbers are not from this split.
- Speed, one worker, development repositories (`dev-speed-one-worker/`): median 17.9 ms per question for Findex
  through MCP including its freshness check, 2.1 ms for Semble in process. Indexing 21 repositories: 8.0 s and 14.9 s.

Reproduce: `semble_bench.py --split test [--no-model]`, then `semble_stats.py`.
