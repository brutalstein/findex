# ADR-0009: Suspect functions are ordered by small models over explainable signals

**Status:** Accepted (2026-12-25), steps 2 to 4 replaced by [ADR-0010](0010-closer-look-instead-of-relations.md) (2026-12-26). Builds on ADR-0008.

## Problem

`findex_context` reads a pasted bug report and ranks files. The fix is in a function, and the regions shown for a report held a changed function first in
only a fifth of the development reports.

## Decision

`ranker/functions.rs` lets every function of the 160 likeliest files compete, up to 12,000. When fewer files match the report, files without a matching word fill up, nearest folders first: a
changed function often shares no word with the report. Tests do not compete.

1. **Signals of the function itself** (48): the report's words in it, its name and class in the report, the stack frame, its file's place, its size and role.
2. **A first linear order** (`ALONE`) picks the files worth resolving: those of the 80 best functions, at most 24 files, 1.5 MB and 300,000 steps.
3. **Signals from other functions** (23, `ranker/links.rs`): what the likely ones call, name or override, who calls them, a short walk along these uses, and the rest of
   the file. A use shared by many counts less.
4. **The final order** is a linear model plus 250 trees of eight leaves, compiled into the program as tables (`function_weights.rs`).

`locate.rs` checks each file's hash, words the reasons and adds relations among the listed functions and what stayed open. `findex locate` prints the list, `findex_context`
spends at most 15% of its budget on it (at 25%, the excerpts of 167 development reports lost a tenth of their files at 500 tokens). The score orders; it is not a probability.

**Fitting** (`validation/harness/fit_functions.py`): 3,893 reports of 923 repositories, cross-validated by repository. Refit after changing a signal.

## Rejected, with cross-validated results

| Tried | Result |
|---|---|
| Similarity from static embeddings (the optional model, also fine-tuned) | no gain over the words |
| 10 further signals (phrases, comment above, snippet words, nesting, …) | dropped without loss |
| Steps along calls with weights set by hand | no gain at any of three weights; relations help only inside the learned order |
| A neural ranker or a language model | needs an inference engine or a paid service |
| Resolving without a common limit | same accuracy, up to nine seconds |

## Consequences

- Relations are worth little for the order: about +0.8 points of recall@10 in cross-validation. On the held-out reports they did not improve it
  (hit@1 2.3 points lower than without them). They stay because the list also shows them as evidence.
- Languages without static analysis get the order from the function's own signals; the models saw only Python, JavaScript and TypeScript.
- An answer to a report takes longer than before, because files are resolved for it.
