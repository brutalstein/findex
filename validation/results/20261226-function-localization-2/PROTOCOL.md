# Function-level localization, second round: rules, written before `holdout2` was fetched

Written 2026-12-26. The commit that adds this file holds the build that is scored. The first round, its data, units and labels are in
[`../20261225-function-localization`](../20261225-function-localization/PROTOCOL.md); they are unchanged.

**What was used to build it.** `train` (3,893 reports of 923 repositories) in five folds grouped by repository, and `dev` (299 reports). The opened `holdout`
was read as a published result only: nothing was fitted to it, chosen on it or scored on it in this round.

**Data that decides.** `holdout2` of `validation/golden/fault_corpus.json`: repositories frozen on 2026-12-24, never fetched before this commit, none of them in `train`, `dev` or `holdout`.
It is ranked once by each system.

| Name | What it is |
|---|---|
| `improved` | `findex locate`, the build of this commit |
| `phase3` | the build of the first round (main at `b79788e`) |
| `first-order` | `improved` without the closer look: the linear order alone, in a build made for this measurement |
| `bm25` | BM25 over functions |
| `swerank` | SweRankEmbed-Small as in the first round |

**Primary comparison:** `improved` against `phase3` on every scored report: hit@1, hit@5, recall@20 and MRR, difference with a 95% interval from resampling
repositories. Better or worse needs an interval that excludes zero; otherwise tied. TypeScript is shown apart; it was a goal of this round.

**Against SweRankEmbed-Small.** At about 86 ms a function it cannot encode every snapshot here. It runs on all reports whose snapshot has at most 1,500 functions, then on the
larger ones, smallest hash of the report's name first, until 60 minutes are spent on those. The two groups are reported apart.

**Targets,** unchanged, reported whether met or not: hit@1 60%, hit@5 85%, recall@20 90%.

**Regressions,** on development data: region recall of `findex context` (Phase 1), call sites and edges (Phase 2), time and memory.
