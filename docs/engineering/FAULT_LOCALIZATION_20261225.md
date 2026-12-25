# From a bug report to the right lines: where Findex stands and what comes next

Written 2026-12-25 after the report work (FX-DEC-20261225-003). Results are in
[the note](../../validation/results/20261225-issue-reports/NOTE.md). This page covers what other people found, what it means for Findex and what is
worth building, in order.

## Where a localization fails

| Step | Now (119 development reports, cross-validated) | Before |
|---|---:|---:|
| The report is taken for another kind of question | 10 of 237 (held-out), all very short | 136 of 166 |
| No changed file among the candidates | 4.2% (0.8% with the model) | not separated |
| A candidate, but not in the first ten | about 5% | |
| In the first ten, but not first | about 37% | |
| First | 53.8% (58.8%) | 37.0% (40.3%) |

Finding candidates is nearly solved. **Ordering the first ten is what is left**, and that takes understanding the report rather
than matching its words.

## What the research says

| Finding | Source | What it means here |
|---|---|---|
| Planning plus one step along imports and calls beats deep graph walks, with 90% fewer tokens (function hit@1 59.3 against 53.8 for LocAgent) | CuraLoc, arXiv 2610.31809 | One hop is enough. Findex already learns from what the best files use |
| Summaries that state a file's role help most; summaries of the bug report hurt | arXiv 2607.11046 | Pass reports whole. The tool description now asks agents to |
| Commit memory adds 4.9 points to hit@5 with rich history and costs 13.1 with little | RepoMem, arXiv 2510.01003 | Our own test agrees that it is unreliable: no consistent gain at a median of 5,150 commits |
| General search methods reach 8 to 14% of the files agents need, agents 54 to 68% | SWE-Explore, arXiv 2606.07297 | Different sample, so not comparable to our 52%. The gap to agents is reading code, not searching |
| A knowledge graph answers with ten times fewer tokens, at 83% quality against 92% | Codebase-Memory paper | A graph saves tokens but loses answers. Keep text search underneath |

## What to build next

| | Improvement | Expected gain | Confidence | Work | Cost at run time |
|---|---|---|---|---|---|
| 1 | Measure agents, not lists: the same issues solved with and without Findex | Tells whether any of this matters | High | Medium | Paid sessions; needs the owner's approval |
| 2 | Let the agent answer back: "not these, and here is what I learned" as a second call that reorders | Part of the 37% that is in the first ten but not first | Medium: the agentic papers gain from iteration | Medium | One more call |
| 3 | Resolve imports in the index for JavaScript, TypeScript and Python, as the map already does, and use them for callers | Fewer false callers; better one-hop signal | Medium to high for callers, low for reports | Medium | Small, at index time |
| 4 | File roles written by the user's own agent and stored with the file's hash | The largest gain in the literature | Medium: not from our data, and text written by a model can be wrong | High | Model tokens once per file |
| 5 | A small reranker for the first ten | A few points | Low: a small network gave +0.003 on questions | High | A second model file, more time |

Not worth it now: deeper graph walks, commit history, spectrum-based localization (needs failing tests to run, and Findex runs nothing).

**Trade-offs.** 2 and 4 use the agent's own model and keep Findex local and repeatable. 5 would add an inference engine for a gain our
measurements do not support. 3 improves answers people already use, whatever happens to reports.

**How they fit.** 2 is an optional argument of `findex_context` that lists rejected files. 3 moves `leads_to` from `map.rs` into indexing.
4 is one table keyed by file hash like `summaries`, shown as untrusted text, never as evidence.

**How to check them.** Tune on the 32 development repositories. The 32 test repositories have been scored once; a second use has to be
reported as such, or a new split taken from issues younger than this page. Report intervals resampled by repository, and the cases that got
worse. For 1: same model, same issues, at least three repetitions, solved issues first and tokens second.
