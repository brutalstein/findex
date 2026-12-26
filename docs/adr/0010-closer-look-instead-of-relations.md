# ADR-0010: The likeliest functions get a closer look; relations are evidence, not order

**Status:** Accepted (2026-12-26). Replaces steps 2 to 4 of ADR-0009.

## Problem

On 261 held-out reports the relations did not improve the order of suspect functions, yet every answer paid for them: files of 80 functions were resolved, up to 24 files and
300,000 steps. Of the misses at five, two in three had the right file and the wrong function. The list also took lines away from the excerpts.

## Decision

1. All functions of the likeliest files get a linear order from 48 signals of their own, as before.
2. The first 100 are read once more (`ranker/closer.rs`): title, snippets, names and story of the report, each against the function's name, code, file and folders, and what kind
   of code it is. 150 trees of 16 leaves (`function_weights.rs`) order these 100; the others stay below in their order.
3. Relations are resolved only for what stands inside the functions that are listed, at most 60,000 steps (`ranker/links.rs`), and are printed next to them.
4. In an answer with a budget the list takes at most 15% and ends where functions fall 2.5 below the first (`locate.rs`). Paths appear in full once.

## Rejected

Relations in the order, also only for close calls; embeddings of the optional local model (hit@5 +0.8 points in cross-validation, hit@1 and MRR unchanged); a mean of several models;
learned word pairs. Numbers in the [report](../../validation/results/20261226-function-localization-2/NOTE.md).

## Consequences

- On 232 fresh reports hit@1 rose from 45.3% to 50.0% and MRR from 60.1 to 63.5; hit@5 and recall@20 are within chance. The targets of 60%, 85% and 90% are still missed.
- Region recall of `findex_context` is back at the level before the list existed. At 4,000 tokens the list is shorter than it was.
- The order no longer needs the static analysis, so other languages lose nothing by not having it. The weights still saw only Python, JavaScript and TypeScript.
- A changed signal needs new signals from the snapshots (`fit_functions.py mine`, about 20 minutes) and a refit.
