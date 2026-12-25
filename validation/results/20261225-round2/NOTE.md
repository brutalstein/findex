# Agent-phrased questions, learned project signals and stored summaries (2026-12-25)

Same benchmark, split and Semble version as `../20261225-semble-heldout/`. Executable sha256 8c8b59bb. The code and
weights were frozen before these runs, and each configuration ran once. **This is the second time the 42 test
repositories were scored.** Nothing was chosen from the first run's per-question results, but the split is no longer
untouched, so read the small gains on original questions with that in mind.

| 42 repositories, 832 questions | NDCG@10 | hit@1 | recall@10 |
|---|---:|---:|---:|
| **Original questions** | | | |
| Findex, with model | 0.897 | 0.821 | 0.971 |
| Findex, no model | 0.878 | 0.784 | 0.969 |
| Semble 0.9.2 (first run) | 0.865 | 0.757 | 0.975 |
| **The same questions, phrased as an agent's request** | | | |
| Findex, with model | 0.887 | 0.802 | 0.970 |
| Findex, no model | 0.868 | 0.767 | 0.966 |
| Semble 0.9.2 | 0.814 | 0.674 | 0.952 |

NDCG@10 against Semble, 10,000 resamples of repositories: original +0.032 [+0.012, +0.054] with the model and +0.013
[-0.009, +0.036] without; agent phrasing +0.073 [+0.049, +0.098] and +0.054 [+0.028, +0.082].

Outside the benchmark, by file, hit@1 / hit@10:

| | Findex, model | Findex, no model | Semble |
|---|---:|---:|---:|
| 120 issue titles (`issues/`) | 0.517 / 0.925 | 0.458 / 0.942 | 0.483 / 0.900 |
| 109 commit subjects, zod and ripgrep (`commits/`) | 0.440 / 1.000 | 0.459 / 0.963 | 0.385 / 0.954 |

Against Semble these are level: most intervals include zero, and on commits Semble is ahead at hit@3 and hit@5.
Compared with the first ranker, issues moved within chance (with model 0.525 / 0.942, without 0.442 / 0.950).

Speed, one worker, 21 development repositories (`dev-speed-one-worker/`): median 6.1 ms per question through MCP with the
freshness check (17.9 ms before), 95th percentile 54 ms; Semble in process 2.2 ms and 8.1 ms. Indexing: 11.2 s and 16.5 s.

Limits:
- The phrasings are six templates in `validation/harness/phrasing.py`, not recorded agent requests. The held-out six were
  written before scoring and kept out of tuning, but the same author wrote them and the word lists in `request.rs`.
  Semble has no such step, and it was given the wrapped text as it stands.
- Two of the twelve templates wrap an English question in Turkish. A question whose subject itself is Turkish still
  does not match English code.
- Commit subjects are short and often name no location; `commits.py` says how they were filtered.
- No agent session was run, so nothing here shows that an agent finishes more tasks.
- File-level scores only.
