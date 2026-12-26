# Multi-hop investigation: rules, written before the held-out questions were drawn

Written 2026-12-26. The commit that adds this file holds the build that is scored. The 39 repositories of `holdout3` (`validation/golden/relations_corpus.json`:
20 TypeScript/JavaScript, 19 Python, none used by an earlier Findex benchmark) were frozen in an earlier commit. Their source was fetched and the compilers' answers were
extracted since; no question was drawn from them and no tool was run on them.

**What was used to build it.** `dev`, the 24 repositories of the relations benchmark: 609 questions with known ends, 80 in plain words, and 120 of SWE-QA (flask, requests,
seaborn). The search order, its bounds and the weights of `findex investigate` were chosen on these.

## 1. Known ends (compiler-made)

`hops_bench.py tasks --split holdout3` draws the questions: every kind, language and depth it can fill, from the TypeScript checker and Pyright, not from Findex.
An answer is right when the destination is reached **and** every step is a relation the compiler has, or, for `none` and `unresolved`, when no path is given.
A right destination by a wrong step counts as wrong.

| Name | What it is |
|---|---|
| `investigate` | the MCP tool `findex_investigate` of this commit |
| `trace` | `findex_trace path` of the last release build (main at `fa5f55d`): the existing Findex |
| `codegraph`, `repowise`, `cbm` | their own graphs, walked breadth first from A until B |
| `locagent` | LocAgent's own graph (commit `4935b55`), walked the same way. It reads Python only and is compared on Python only |

Every question counts for every system. A failure or time-out is a wrong answer and is listed. **Primary comparison:** share of right answers, `investigate` against each
of the others, difference with a 95% interval from resampling repositories. Better or worse needs an interval that excludes zero; otherwise tied.

**Targets**, reported whether met or not: precision of steps ≥ 98%; right at 2–3 hops ≥ 90%, at 4–5 hops ≥ 80%; right over all positive questions ≥ 85%; no step
called certain that the compiler contradicts in the fixtures of `crates/findex-relations/tests/investigate.rs`.

## 2. Plain words (written by a language model from the chains, checked by a script)

120 chains of the same repositories, at most one round each, test code left out. A model that sees only the functions of a chain and never a tool's answer writes one question;
`hops_words.py check` refuses those that give a name away, and a refused question is dropped, not rewritten. Only `kind` of `call`, `dispatch` and `pass` occur, so every
question has a chain as its answer: these questions say nothing about abstaining. Budgets 500, 1,000, 2,000 and 4,000 tokens (4 characters each).

Measured: share of the chain's functions shown (`nodes`), whether all are (`chain`), whether both ends are (`ends`), and share of steps whose call line is shown (`steps`).
Systems: `investigate`; `context`, the existing `findex_context`; `locagent`, its search and graph tools without its agent (Python only); and `investigate` without paths and
without the halves of the question, as ablations. **Primary:** `nodes` and `chain` at 2,000 tokens, against `context`.

## 3. SWE-QA oracle chunks (public, historical)

30 questions of each of the nine other projects of SWE-QA. Whether the oracle chunks are shown, not whether a question is answered: no comparison with published accuracies.
All twelve projects occur in earlier Findex data, and the files are rebuilt from the data set's chunks, about one in six of them not quite whole, which hurts LocAgent's
parser most. Numbers for LocAgent there are printed and called not comparable.

## 4. Regressions

Relations of `dev` (Phase 2), function localization of `dev` (Phase 3.1) and region recall of `findex context` (Phase 1) must not get worse. Time, memory and index size are
measured on this machine.
