# Who calls what in TypeScript, JavaScript and Python (2026-12-25)

**Linux measurements.** Windows CI ran the full test, lint, minimum-Rust and audit jobs on both frozen commits; speed was not measured on Windows.

## Result

Shipped tool (`findex_trace callers`, asked about every definition), precision / recall / F1 in percent, pooled:

| Set | | Findex | Codegraph | Repowise | Codebase Memory | Findex before |
|---|---|---|---|---|---|---|
| Held-out 1, 20 repositories | call edges | **99.7 / 98.0 / 98.9** | 94.8 / 87.2 / 90.9 | 99.9 / 81.6 / 89.8 | 83.8 / 66.6 / 74.2 | 81.5 / 7.6 / 13.9 |
| | call sites | **99.8 / 97.2 / 98.5** | 94.5 / 75.4 / 83.9 | 99.9 / 77.0 / 87.0 | 82.3 / 36.5 / 50.6 | 81.2 / 37.7 / 51.5 |
| Held-out 2, 12 repositories, as registered | call edges | **92.7 / 90.5 / 91.6** | 93.6 / 83.4 / 88.2 | 99.5 / 81.9 / 89.9 | 72.4 / 68.7 / 70.5 | 86.1 / 8.5 / 15.5 |
| | call sites | 69.4 / 86.6 / 77.1 | 92.7 / 79.9 / 85.8 | **99.0 / 79.3 / 88.0** | 70.2 / 37.0 / 48.4 | 85.3 / 48.1 / 61.5 |
| Held-out 2, untyped names unjudged (rule added later) | call edges | **99.1 / 90.5 / 94.6** | 93.6 / 83.4 / 88.2 | 99.6 / 81.9 / 89.9 | 76.9 / 68.7 / 72.6 | 88.4 / 8.5 / 15.5 |
| | call sites | **99.1 / 86.6 / 92.4** | 92.7 / 79.9 / 85.8 | 99.3 / 79.3 / 88.2 | 74.5 / 37.0 / 49.4 | 87.7 / 48.1 / 62.1 |

An edge is one caller and one callee; a site is one written call. Codebase Memory records one line per edge, so its site recall is low by design:
judge it by edges. Codegraph and Repowise are judged from their whole graph, Findex from what the tool answers.

### Two held-out sets, and a rule changed after the second was opened

1. The engine was frozen at `9abc326` and scored once on held-out set 1. Only later did the shipped tools themselves get asked for **chains**:
   `findex_trace` found 28% of the callers up to three calls away on the development set. The engine knew the links; the walk lost them at constructors and nested functions.
2. A second set was fixed (the next 12 names of a ranking made before any resolver existed) and committed **before** the repair. The repair also covers
   a package that imports itself by name, a defect seen in held-out set 1 (`sqlparse`). The engine was frozen again at `8c7ed35` and scored once on set 2.
3. Set 2 as registered makes Findex look bad on call sites: 20,192 of its 20,424 wrong links in ReactiveX/rxjs are one pattern, `({ cold }) => cold(…)`.
   The type comes from a workspace package that is not built, so TypeScript types `cold` as `any`. Findex reads the package's source and names the method.
   The benchmark already leaves a call unjudged when the compiler cannot bind it, but it had recorded this name as a plain variable. The oracle now asks for
   its type, and links from names of type `any` are unjudged for every tool. **That rule was written after seeing the result**, so both tables are given.
   Nothing in Findex was changed after set 2 was opened.

### Difference to the rivals

F1 points, 95% interval from resampling repositories, shipped Findex minus rival, both held-out sets together (32 repositories):

| | Edges, as registered | Edges, later rule | Sites, as registered | Sites, later rule | Better edge F1 on |
|---|---|---|---|---|---|
| Codegraph | **+6.1** [2.9, 10.4] | +7.4 [4.4, 11.3] | +4.5 [−11.1, 20.9] | +11.5 [4.6, 23.9] | 28 of 32 |
| Repowise | **+6.1** [3.0, 10.2] | +7.3 [3.7, 11.6] | +1.8 [−12.1, 16.2] | +8.7 [2.6, 19.2] | 31 of 32 |

Set 1 without its largest repository, by language, and every other pair: `differences.json.gz`.

## Verdict

| Rival | Verdict |
|---|---|
| **Codegraph** 0.1.2 (`0dbef57`) | **Won** on callers and call edges, also under the registered rule. Call sites: won on set 1; on set 2 lost as registered (77.1 against 85.8), won under the later rule. **Lost** on speed and answer length. Better call-site F1 on `sqlparse` (set 1, before the repair) and `node-lru-cache`, and as registered on `rxjs` |
| **Repowise** 0.65.0 (`31072c8`) | **Won** on recall and F1 of call edges in both sets. **Tied or slightly behind on precision** (99.9 against 99.7 in set 1). Set 2 call sites: lost as registered, won under the later rule |
| **Codebase Memory** 0.13.0 | **Won** on call edges in both sets. Its published survey is a graded questionnaire, **not comparable** |
| Findex before | **Won** everywhere but index size (unchanged) |
| Impact of a file | **Not decided.** `findex_impact` answers directly; the rivals' figures are their graphs walked by our code. See below |

This covers TypeScript, JavaScript and Python on 32 open-source repositories. It says nothing about other languages.

## Against the targets

Engine, all links with positions; site figures on set 2 use the later rule, the registered value is in brackets.

| | Target | Development | Held-out 1 | Held-out 2 |
|---|---|---|---|---|
| Call precision | ≥ 98 | 99.8 | 99.6 | 90.6 [64.7] ✗ |
| Call recall | ≥ 95 | 99.0 | 97.6 | 89.0 ✗ |
| Call F1 | ≥ 96 | 99.4 | 98.6 | 89.8 [74.9] ✗ |
| Reference precision | ≥ 99 | 99.8 | 99.5 | 89.5 [70.1] ✗ |
| Reference recall | ≥ 98 | 99.0 | 97.8 ✗ | 86.5 ✗ |

**The targets are met on set 1 except reference recall, and missed on set 2.** Python alone meets the call targets on both sets (F1 99.6 and 98.9). TypeScript on
set 2 does not: `rxjs` (recall 69.9) and `execa` (precision 66.6: 4,081 links go to the JavaScript function instead of the `.d.ts` constant that declares it).

Other relationships (engine, precision / recall): base classes 99.5 / 100 and 99.9 / 97.4; imports 98.6 / 99.8 and 86.4 / 88.7;
overridden methods found 99.2 and 91.0 — set 1, then set 2.

## Chains and impact

Asked of the shipped tools. "Before" is `9abc326`, on the development set.

| | Before the repair | Development | Held-out 1 (seen) | **Held-out 2 (unseen)** |
|---|---|---|---|---|
| Callers up to 3 calls away: precision / recall | 95.9 / 27.7 | 98.4 / 98.0 | 98.8 / 96.8 | **98.1 / 92.1** |
| Path between two functions found | 41.6 | 98.1 | 94.9 | **89.1** |
| `findex_impact`, two steps: precision / recall | 88.9 / 54.0 | 88.3 / 98.1 | 93.1 / 98.2 | **88.5 / 62.0** |

The before column was graded without leaving unbound steps unjudged, which can lower its precision but not its recall.
The rivals' graphs walked by the same code on set 2 find 83.9% (Codegraph), 81.8% (Repowise) and 59.1% (Codebase Memory) of the callers at 93.0%, 88.7% and 89.8% precision.
Impact on set 2 is no better than Codegraph's graph (84.7 / 63.1). `findex_impact` lists at most 32 files; recall counts the 95% of its answers that were not cut.

An earlier version of `relations_chains.py` melted a class with a call in its body into one node, for every tool. The figures above are after that was fixed.

## What was wrong before

Development set, share of calls found, by the kind of name (`relations_kinds.py`):

| | Calls | Before | Codegraph | Repowise | Findex |
|---|---|---|---|---|---|
| Method, several definitions share the name | 51,502 | 1.8% | 47.0% | 66.0% | 98.1% |
| Imported from another file | 36,846 | 50.5% | 92.4% | 97.5% | 99.8% |
| Same file | 28,551 | 61.2% | 99.2% | 82.7% | 99.5% |
| Method, name defined once | 25,368 | 52.2% | 86.2% | 95.8% | 99.5% |
| Method of `this` or `self` | 7,354 | 47.7% | 96.9% | 96.5% | 99.1% |
| Called by another name (alias) | 760 | 0.0% | 26.1% | 30.5% | 94.2% |

| Wrong links, number | Before | Codegraph | Repowise | Findex |
|---|---|---|---|---|
| Name from outside the project, linked to a local namesake | 5,641 | 1,117 | 14 | 12 |
| Another definition of the same name | 1,129 | 3,360 | 328 | 83 |
| A local variable or parameter | 2,065 | 858 | 84 | 160 |
| Another override of the method | 33 | 206 | 3 | 30 |

Wrong links are plain numbers: a tool that links fewer calls has fewer chances to be wrong.

## What each part contributes

Call-site F1 of the engine with a part left out:

| | Development | Held-out 1 | Held-out 2, as registered |
|---|---|---|---|
| Everything | 99.4 | 98.6 | 74.9 |
| Without narrowing (`if (x instanceof A)`) | 99.4 | 98.5 | 74.9 |
| Without descriptions of the standard library | 98.9 | 98.3 | 74.5 |
| Without types: scopes and imports only | 78.2 | 75.2 | 79.1 |
| Link a name if it is defined once | 58.6 | 68.2 | 69.2 |
| Link every definition of the name | 32.4 | 27.7 | 40.5 |

Types carry the result. **Narrowing adds next to nothing and is a candidate for removal.** Library descriptions add 0.3 to 0.5 points.
Leaving types out scores higher on set 2 as registered only because of the `cold` pattern; under the later rule it is 89.8 against 79.1.

## With compiler evidence

Python only, ty 1.5.0 as the imported index and Pyright as the truth, `compiled` asked for: call sites 99.7 / 99.9 / 99.8 on set 1 and 99.8 / 99.7 / 99.7 on set 2 (5 of 6:
`invoke` failed, see limits). The shipped tool alone reaches F1 99.6 and, on the same five, 99.1. For TypeScript there is no second compiler to check the first, so it was not measured.

## Rivals' own benchmarks

- **Codegraph:** reproduced on the four public TypeScript/Python repositories of its corpus with its own scripts; the figures match those it publishes
  (`codegraph-original.json.gz`). Six repositories of its corpus are private. Its method (graph against compiler) is close to ours.
- **Repowise:** the answer keys of its graph-accuracy benchmark are not public, so it **could not be reproduced**. The program itself was run on our sets.
- **Codebase Memory:** its benchmark grades answers to 12 questions per language; not a relationship score.

## Speed and size

Linux, 4 cores, ranges over click, mobx, pytest, zod and xstate; Repowise on click and mobx only. Questions are callers of one definition over MCP.

| | Findex | Codegraph | Repowise | Codebase Memory | Findex before |
|---|---|---|---|---|---|
| Cold index | 0.3–3.1 s | 0.2–1.9 s | 23–45 s | 2.4–7.6 s | 0.4–2.8 s |
| Peak memory while indexing | 20–45 MB | 124–253 MB | 416–485 MB | 162–346 MB | 20–46 MB |
| One changed file | 0.05–0.11 s | 0.09–0.45 s | 3.2–3.4 s | 1.5–4.5 s | 0.05–0.11 s |
| Index size | 3.7–27 MB | 2.4–16 MB | 23–45 MB | 22–110 MB | same |
| New question, median | 1.4–3.5 ms | **0.2 ms** | 49–51 ms | 12 ms | 2.3–105 ms |
| p95 | 21–127 ms | **0.4–0.7 ms** | 70–74 ms | 12–13 ms | 18–141 ms |
| p99 | 104–1,096 ms | **0.5–2.8 ms** | 124–149 ms | 13–14 ms | 46–196 ms |
| Repeated question, median / p95 | 1.1–2.7 / 4–24 ms | 0.2 / 0.3–0.5 ms | 46–47 / 62–74 ms | 12 / 12–14 ms | 2.4–105 / 18–144 ms |
| First question of a session | 57–564 ms | 5–17 ms | 138–165 ms | 14–25 ms | 23–241 ms |
| Memory of the server | 32–135 MB | 22–27 MB | 219–230 MB | 33–40 MB | 14–35 MB |
| Answer, mean tokens (bytes / 4) | 222–284 | **99–158** | 480–601 | 105–130 | 507–857 |
| Calling files the answer names | 96–99% | 82–97% | 96–99% | 65–79% | 73–99% |

Codegraph stores its edges, so it answers faster and more shortly. Findex works them out when asked: the slowest one in a hundred new questions took up to **1.1 s** (xstate),
and its server now uses up to four times the memory it did.

## Changes to a project, and what was there before

- **Staleness.** Nothing derived is stored, so there is no edge to go stale. Tests compare the answer after edits, renames, deletions, changed imports, a branch
  switched and switched back, a cut-off index and random edits with that of a new index, and check under concurrent edits that no line is cited that was never there
  (`crates/findex-relations/tests/trace.rs`; run on Windows in CI). These are tests on small projects, not a measured rate.
- **Regions under a token budget.** On its two development benchmarks (167 issues, and Semble's questions) `8c7ed35` and the last build before this work differ by
  at most 0.002 in any score at any budget, with and without the model.
- **Rust.** Of 1,806 Rust questions 1,803 return the same evidence as before; measured on a build before `9abc326`.

## Rejected

Reasons are in [ADR-0008](../../../docs/adr/0008-demand-driven-static-binding.md). Measured: asking an exhausted question again and nesting limits of 320 or 640 changed nothing;
evaluating its parts first raised recall on `xstate` from 95.3 to 97.8; linking the project map through the engine could gain at most the 3.8% (development) or 1.3% (set 1) of its files
that the compiler does not confirm.

## Limits

- Values from installed or generated packages, untyped parameters and pytest fixtures stay unresolved.
- One defect class left open: a JavaScript function whose `.d.ts` declares it as a constant (`execa`).
- `import` of a whole SCIP index is refused when one of its files is excluded by Findex (`.github`, names that look sensitive).
- Files over 512 KiB, ignored folders and build output are not indexed. Variables cannot be asked for with `findex_trace`.
- When the step budget runs out, whether a name resolves can depend on what was asked before.
- Compiler answers are the truth here. Where the compiler does not know, nobody is judged. Run-time dispatch is reported as `possible` and not scored as a call.
- 32 held-out repositories, chosen by hash from a list of 104 well-known ones.

## Reproduce

Split and commits: `validation/golden/relations_corpus.json`. Truth: TypeScript 5.9 and Pyright 1.1.414 through `relations_oracle.mjs` and `.py`.

```text
python validation/harness/relations_corpus.py fetch --split holdout2 --home DIR
python validation/harness/relations_bench.py run    --home DIR --split holdout2 --tool product=findex --tool codegraph=codegraph --tool repowise=PYTHON --tool cbm=codebase-memory-mcp
python validation/harness/relations_bench.py score  --home DIR --split holdout2 --tool product --tool codegraph --against product
python validation/harness/relations_chains.py       --home DIR --split holdout2 --tool codegraph --shipped findex
python validation/harness/relations_perf.py         --home DIR --repo pallets/click --tool findex=findex --out perf.json
```

`*.txt` are the pooled tables, `*.json.gz` every repository. `holdout2-scores` is as registered, `holdout2-any-*` uses the later rule.
Set 1's engine rows are from `9abc326`; set 2's and all chains asked of the shipped tools are from `8c7ed35`; Codebase Memory's Linux binary has SHA-256 `1d5faa15…c7681`.
