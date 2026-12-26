# Architecture of a project: results

2026-12-26. Rules, fixed before the held-out projects were opened: [PROTOCOL.md](PROTOCOL.md). Scored build: commit `ff344c6`; the code that answers these questions has not changed since.
Intervals are 95%, from resampling projects. Everything ran on Linux; Windows CI runs the tests, not these measurements. All tables: [tables.md](tables.md), [answers.txt](answers.txt).

Four things are kept apart: whether parts match what people call a component (1), whether dependencies are true (2), whether an answer names the key facts (3), whether an agent
works better with it (not measured).

| Target | Result | |
|---|---|---|
| dependencies ≥ 98% precise | 99.5% (TypeScript, Python), 98.3% (Rust) | met |
| dependencies ≥ 90% found | 99.2%, 92.9% | met |
| pair F1 ≥ 85% | 75.9% on fresh projects, 64.6% on academic systems | **missed** |
| key facts ≥ 80% at 4,000 tokens | 90.5% | met |
| better than Graphify beyond chance | yes, in all three | met |
| no generative model | none | met |

## 1. Do the parts match what maintainers call a component?

47 fresh projects, labels from the maintainers' own `labeler.yml`:

| | pair F1 | ARI | MoJoFM | c2c | groups |
|---|---|---|---|---|---|
| **Findex** | **75.9** [69.3, 82.0] | 67.3 | 84.5 | 72.6 | 17 |
| folders, second level | 70.7 [63.9, 77.5] | 57.8 | 76.6 | 64.8 | 12 |
| declared packages | 65.7 [58.7, 72.9] | 47.3 | 69.5 | 50.3 | 13 |
| Leiden on Findex's graph | 52.6 [47.7, 57.3] | 42.4 | 70.7 | 47.6 | 12 |
| Graphify's clustering on Findex's graph | 40.0 [35.4, 44.5] | 31.1 | 72.7 | 43.5 | 56 |
| Graphify as it ships | 10.9 [9.2, 12.8] | 8.0 | 51.4 | 12.6 | 202 |

Findex minus: second-level folders +5.2 [+0.0, +10.3]; packages +10.1 [+4.9, +16.1]; Leiden +23.3 [+17.5, +28.7]; Graphify's clustering on the same graph +35.8 [+29.6, +42.1]; Graphify
+64.9 [+58.3, +71.1].

Nine academic systems (Java, C, C++) with expert groupings and published dependencies:

| | pair F1 | ARI | MoJoFM | c2c |
|---|---|---|---|---|
| **Findex's cut** | **64.6** [48.1, 79.2] | 57.5 | 70.2 | 42.3 |
| folders, second level | 59.9 [43.3, 75.4] | 52.8 | 70.0 | 43.7 |
| Leiden | 42.1 [32.1, 51.2] | 33.7 | 58.5 | 19.9 |
| Graphify's clustering | 34.4 [23.2, 45.5] | 27.5 | 59.3 | 17.1 |

On the seven systems SARIF published, on the files it placed: F1 66.7 against 47.5, +19.2 [+4.3, +36.4]; MoJoFM, the measure SARIF reports, 68.4 against 63.0, **+5.4 [-7.5, +18.0], within chance**.

- **The simplest rival is close.** Second-level folders are 5 points behind on fresh projects, at the edge of chance, level on MoJoFM and c2c for academic systems, and were level in
  development. Labels of this kind follow folders; whoever knows the right depth needs no graph. Findex finds the depth by itself, project by project.
- Graphify's communities are groups of symbols, about 200 to a project, made for browsing, not components. Its low recall says that they are a different thing, not that they are useless. The
  row with its clustering on the same graph is the fairer one.
- Graphify covered 99.9% of files, Findex 98.8% (the rest are in languages it does not index).
- pandas was planned as a tenth system. No dependencies of it were published, so no system could be run on it. SARIF's output for Chromium holds 6,243 of 18,343 files.

**Where it is wrong.** hermit-os/kernel (19), openfoodfacts/robotoff (22) and home-assistant/frontend (31): splitting the main folder did not pay by its measure, so it
stays one large part, while maintainers name its subfolders. oodt (25) and hdf (31) among the academic systems are cut too coarsely as well. ton-blockchain/acton (53) goes the other way: 57 parts, because every declared package stays its own.
libxml, in development, keeps all files in one folder and comes out as one part.

## 2. Are the dependencies true?

| | precision | found |
|---|---|---|
| **Findex**, files, TypeScript and Python, 42 projects, 175,525 compiler-made edges | **99.5** [98.9, 99.7] | **99.2** [98.3, 99.6] |
| Graphify, import relations | 83.4 [77.0, 90.7] | 95.9 [93.7, 97.7] |
| Graphify, all relations | 80.1 [74.4, 86.4] | 97.6 [96.1, 98.6] |
| **Findex**, between components, 907 edges | **99.8** [98.9, 100] | 97.6 [92.0, 99.8] |
| Graphify, import relations | 98.6 [96.1, 99.6] | 98.0 [94.0, 99.8] |
| **Findex**, files, Rust, 10 projects, rust-analyzer | **98.3** [96.6, 99.7] | **92.9** [87.3, 98.2] |
| Graphify, import relations | 88.1 [86.9, 89.5] | 78.5 [74.3, 83.7] |

- **Between components the two are level**; Graphify with all its relations finds slightly more (99.1%) and is less precise (93.0%). Of
  the edges between components none of Findex is reversed, and eight of Graphify with all its relations.
- Every Findex edge carries the file and line of an import statement; edges without one do not exist in it.
- Not judged: 4,484 statements the compilers could not resolve either; Rust projects without an index (loong, pgmicro, kaeso and oxc took longer than four minutes, enarx failed to load);
  Rust edges on lines rust-analyzer binds to nothing (1,755).
- Errors seen: `from package import name` where `name` is both a submodule and something `__init__.py` re-exports; `.pyi` beside `.py`; two entry files of one package (`index.ts` and
  `src/index.ts`); in giskard-oss, examples that import sibling libraries by their installed name are missed, with all ten edges between those components.

## 3. Does an answer name the key facts?

426 questions, 47 projects, all systems cut by the same token estimate. Share of key facts named, %:

| Tokens | 500 | 1,000 | 2,000 | 4,000 | 8,000 |
|---|---|---|---|---|---|
| **Findex** | 76.1 | 84.4 | 88.9 | **90.5** [86.6, 93.8] | 91.2 |
| Graphify | 45.8 | 48.8 | 53.8 | 59.8 [53.8, 65.7] | 65.1 |
| Findex before this phase | | 64.4 | | 78.7 [74.0, 83.3] | |
| Findex minus Graphify | +30.3 | +35.7 | +35.2 | **+30.6** [+25.0, +36.6] | +26.1 |

| At 4,000 tokens | where a component lives | what a document's sentence is about | uses | used by | whole project |
|---|---|---|---|---|---|
| questions | 147 | 108 | 77 | 71 | 23 |
| **Findex** | 96.0 | 79.6 | 94.3 | 90.5 | 93.1 |
| Graphify | 67.5 | 60.2 | 59.6 | 52.3 | 32.8 |
| Findex before | 84.3 | **85.2** | 59.0 | 73.4 | 94.8 |

- Findex is ahead of Graphify in every kind and at every size, always beyond chance. Dependencies shown with a file that has them: 79.6% against 40.7%.
- **Finding the place from words is still guessing.** A right place is named first in 39.2% (Graphify 13.7%), among the first five in 66.3% (53.3%).
- **Two kinds did not improve on the earlier Findex.** For a sentence about a path `findex context` does as well (-5.6 [-14.0, +2.7]). For the bare list of packages `findex overview` is better at
  1,000 tokens (93.0% against 74.4%, beyond chance) and level at 4,000.
- This is not Graphify's published answer accuracy: there a language model writes the answers. `whole` was answered by its report, which is not made to list packages.
- Findex may use up to 8,000 tokens and used 4,077 on average; Graphify filled its budget.

## 4. What each piece is worth

Pair F1 lost when a piece is removed (`arch_ablate.py`, a twin of `parts.rs` that scores the same):

| Without | fresh, held out | academic, held out |
|---|---|---|
| dependencies | -9.9 [-15.8, -4.6] | -26.4 [-40.6, -12.3] |
| folders (Louvain) | -23.4 [-28.7, -17.8] | -24.1 [-32.1, -14.7] |
| package metadata | -0.9 [-2.9, +0.3] | none declared |
| less weight for hubs | -1.4 [-3.5, +0.0] | 0 |
| the gain a split must bring | +0.1 [-4.3, +5.0] | -1.0 [-5.3, +3.0] |
| expected size at 0.8 (plain modularity) | +2.6 [-1.1, +7.0] | +3.7 [+0.0, +8.6] |

Folders and dependencies together carry the result. **The settings chosen in development did not prove themselves**: plain modularity would have scored a little higher on both held-out sets. They were not
changed, because the held-out sets would then have been used for tuning; a next round on fresh projects should start from the simpler form. Declared packages are kept apart because they are
declared, not because it scores.

Documents: the same `label` questions on copies without documents lose 1.1 points at 4,000 tokens [0.0, 3.4]. They supply the quoted purposes; that they help to find the place is not shown.
Meaning of calls (`findex-semantics` beyond imports) and centrality are not used for parts, so there is nothing to remove. The ranking of functions for a question was not removed on its own.

## 5. Speed, memory and staying current

| | arkenv | napari | immich | home-assistant frontend | mermaid |
|---|---|---|---|---|---|
| files | 1,831 | 1,245 | 3,795 | 4,976 | 17,403 |
| Findex, first answer with indexing, s | 2.1 | 2.3 | 5.5 | 7.8 | 17.8 |
| Graphify, build, s | 10.2 | 20.6 | 31.9 | 47.6 | 120.4 |
| Findex, answer after an edit, s | 0.12 | 0.17 | 0.31 | 0.48 | 1.00 |
| Graphify, update after an edit, s | 5.4 | 18.8 | 19.2 | 25.9 | 44.2 |
| Findex, answer, s | 0.11 | 0.16 | 0.26 | 0.48 | 0.98 |
| Graphify, `query`, s | 0.8 | 1.4 | 2.1 | 3.3 | 4.9 |
| Findex, peak MB while indexing | 35 | 34 | 89 | 75 | 145 |
| Graphify, peak MB while building | 174 | 294 | 469 | 745 | 988 |

One processor. Over all 47 projects (other work was running): first answer median 2.9 s, slowest 42 s; warm 0.11 s, slowest 1.3 s; peak 191 MB. Graphify, once it holds its graph in memory, answers in
67 ms at the median and is then faster than Findex. 200 calls in one MCP session: memory grew by at most 4 MB, and equal questions got equal answers.

An index that followed 14 checkouts through this repository's history, 7 of the updates killed half way, answered the same as a new one 14 times. Tests cover edits, renames, deletions, new workspaces
and answers during updates.

## 6. Verdicts

| Against | parts | dependencies | evidence in answers | speed |
|---|---|---|---|---|
| Graphify, code only | won | won between files, tied between components | won | won on building, updating and from the command line; behind once its graph is loaded |
| SARIF | won on F1, tied on MoJoFM | not comparable | not comparable | not measured |
| Leiden | won | same graph | not comparable | not measured |
| second-level folders | won on fresh projects, narrowly; tied on academic systems | none | not comparable | not measured |
| StructSAR, SemArc, GAER, ARCADE | not comparable: not run | | | |
| ArchEval, and Graphify with a language model | not comparable: not run | | | |

## 7. Other things to know

- In development, build scripts of five Rust projects (actix-web, runwasi, cot, googleworkspace/cli, radiate) ran inside the closed container, because rust-analyzer ignored the setting that turns them
  off. For the held-out projects its `cargo` could only read manifests, and no `target` folder appeared.
- The TypeScript judge overflowed its stack on markuplint. Its walk was changed from recursion to a list before any dependency was scored; on four development projects its output stayed the same.
- Held-out questions with documents were asked of copies without them, for both tools.
- Not shown: that agents work better, accuracy or speed on Windows, dependencies in other languages, run-time or network relations.
- While checking earlier phases, `findex investigate` was found to exceed its budget by a few tokens in 78 of 160 answers. Fixed; the share of the chain it shows is unchanged (31.7% at 500, 63.0% at 2,000).
