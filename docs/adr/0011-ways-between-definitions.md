# ADR-0011: Ways between definitions are searched forward, on demand, surest steps first

**Status:** Accepted (2026-12-26).

## Problem

`findex_trace path` follows calls only. It cannot say that A reaches B through a method that replaces another, a function handed over as a value, or a base class, and it needs both names.
A question such as "how does a request end up in the store?" got files, not the chain. When its search hit a limit it printed unrelated callers as the path.

## Decision

1. `findex-semantics/src/walk.rs` searches breadth first from the start. Nodes are functions, methods and classes with their constructor. A step is a call, a base class, a possible
   dispatch or a hand-over. Less sure kinds are allowed only where the surer ones do not lead there.
2. Steps are resolved when they are needed and cached for the question. At most 400 definitions and 1,000,000 steps of inference; then the answer says it is incomplete.
3. If nothing is found, the target's users are looked at once, and calls by its name that could not be bound are listed. A missing path is never called proof.
4. For a question in words, the functions that `findex locate` ranks for the whole question and for each half of it are the possible ends, together with definitions the question names.
   Up to 30 short ways between them are shown, then the rest as candidates. Such an answer is never called complete.
5. `findex-relations/src/investigate.rs` checks the hash of every cited file again, drops what stands on changed files, and cuts the answer to its budget from the end. A path is shown with its
   source or not at all.
6. It is a tool of its own, `findex_investigate`. `findex_trace` answers one relationship of one symbol, `findex_context` finds code.

## Rejected

Searching from both ends, or widening the cheaper end: within chance, more code. Backward only: slower and worse. All kinds at once: no gain, less sure paths. Beams, learned weights, a stored
graph: nothing measured asked for them. Words that join clauses ("ends up", "leads to") as the place to cut a question: no better than the middle.

## Consequences

- On 840 fresh questions 92.7% right, 69.6% before; steps 99.7% precise. [Report](../../validation/results/20261226-multi-hop-investigation/NOTE.md).
- The graph shows how functions are connected; it does not find more of them. That comes from the ranking of ADR-0010.
- `findex_context` stays better for questions that name what they are about.
- Questions in words take up to two seconds in a project of 3,800 files.
- Paths are relationships in the source. They do not say that a value flows, an exception propagates or that the code ran.
