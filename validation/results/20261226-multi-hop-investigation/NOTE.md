# Multi-hop investigation: results

2026-12-26. Rules, fixed before the held-out questions were drawn: [PROTOCOL.md](PROTOCOL.md). Scored build: commit `0fb05bd`; afterwards only wording changed (last section).
Intervals are 95%, from resampling repositories. Everything ran on Linux; Windows CI runs the tests, not these measurements.

Four things are kept apart here: whether chains are right (1), whether a question in words brings the evidence (2, 3), whether an agent answers better (not measured), and
whether repairs succeed (not measured).

## 1. How does A lead to B? 840 compiler-made questions, 39 fresh repositories

Right means: the destination is reached and every step is one the compiler has, or no path is given where there is none.

| Right, % | all | 2 calls | 3 | 4 | 5 | may dispatch | handed over | base classes | no way | unresolved |
|---|---|---|---|---|---|---|---|---|---|---|
| questions | 840 | 102 | 89 | 80 | 79 | 87 | 100 | 67 | 153 | 83 |
| **`findex_investigate`** | **92.7** | 94.1 | 94.4 | 91.2 | 96.2 | 79.3 | 87.0 | 94.0 | 100 | 94.0 |
| `findex_trace path` (Findex before) | 69.6 | 89.2 | 83.1 | 80.0 | 88.6 | 67.8 | 0 | 9.0 | 96.1 | 89.2 |
| Codegraph's graph | 63.6 | 71.6 | 76.4 | 67.5 | 69.6 | 2.3 | 1.0 | 83.6 | 99.3 | 88.0 |
| Repowise's graph | 62.9 | 66.7 | 69.7 | 65.0 | 70.9 | 0 | 3.0 | 82.1 | 100 | 95.2 |
| Codebase Memory's graph | 56.3 | 49.0 | 56.2 | 60.0 | 50.6 | 2.3 | 0 | 79.1 | 100 | 92.8 |

| `findex_investigate` minus | all questions |
|---|---|
| Findex before | +23.1 [+19.1, +27.5] |
| Codegraph | +29.2 [+24.9, +33.6] |
| Repowise | +29.9 [+24.9, +35.1] |
| Codebase Memory | +36.4 [+31.7, +41.0] |
| LocAgent's graph, Python only | +33.3 [+29.9, +36.5] (91.7 against 58.3) |

- **Targets**: step precision 99.7% (98 wanted); 2–3 calls 94.2% (90); 4–5 calls 93.7% (80); all 604 questions with a way 90.7% (85). All met.
- Much of the lead over the other graphs comes from hand-overs and dispatch, relations they do not record. On plain calls alone the lead is 18 to 27 points over Codegraph.
  Pure base-class chains are close: +10.4 [+0.0, +23.6].
- Findex before gave up to 400 unrelated callers as "the path" when its search hit a limit (step precision 9%). That was a bug; it is fixed in `findex_trace` too.
- By language: Python 91.7, TypeScript 94.9, JavaScript 90.0 (60 questions of few repositories, wide intervals).
- No system failed on a question. Codebase Memory's index failed on 9 repositories when several ran at once and was built again one at a time.

**Where it is wrong.** 56 of 604 questions with a way: 21 of 350 on calls, 18 of 87 on dispatch, 13 of 100 on hand-overs, 4 of 67 on base classes. In most no way is given; four are a wrong one.
The misses were read, not traced to a
cause one by one; many run through values whose type Findex does not work out and through constants declared in `.d.ts` files. **Eight of 1,745 steps are called bound and the compiler disagrees.**

**No way found is not proof.** Of the 52 real chains it did not find, it called 31 fully followed. Only the other 21 were marked incomplete. The answer and the tool's
description now say that a missing path is not proof.

## 2. Questions in plain words, 117 of 35 of these repositories

Written by a language model from the chain alone; three of 120 were refused by the script (`macOS`, `CockroachDB` look like names) and dropped. Share of the chain that the answer shows:

| Tokens | functions shown, % | whole chain | lines of the steps | `findex_context`: functions / chain | LocAgent's tools, Python: functions / chain |
|---|---|---|---|---|---|
| 500 | 44.2 | 12.0 | 32.0 | 6.4 / 0 | 12.7 / 0 |
| 1,000 | 56.7 | 19.7 | 41.7 | 7.0 / 0 | 17.9 / 0 |
| 2,000 | **68.3** | **32.5** | 48.0 | 9.7 / 0 | 30.6 / 7.5 |
| 4,000 | 80.8 | 54.7 | 54.6 | 18.2 / 0.9 | 37.3 / 9.0 |

At 2,000 tokens: against `findex_context` functions +58.6 [+51.0, +65.8], chain +32.5 [+22.5, +43.6]; against LocAgent's tools on the 67 Python questions +37.2 [+25.3, +48.5]
and +20.9 [+7.4, +36.2].

- **Two of three questions still lack part of the chain at 2,000 tokens.** The start and end are guessed from words; both are shown in 40%.
- **Most of the gain is not the graph.** Without paths the same tool shows as many functions (68.8% at 2,000, 77.4% at 4,000). It ranks functions, not files, and spends two lines on each.
  What the paths add is how they are connected: the calling line of 48% of the steps against 2%, and at 4,000 tokens the whole chain in 54.7% against 47.0%.
- Reading each half of the question by itself adds little: whole chain 32.5% both ways at 2,000, 54.7% against 44.4% at 4,000; step lines 48.0% against 41.4%.
- The measure rewards showing many functions briefly. It says nothing about whether two lines of each are enough for a reader.
- LocAgent is an agent; here nobody chooses its search words. The table compares its search and graph output, not LocAgent.

## 3. SWE-QA, oracle chunks shown (270 questions, nine known projects)

| Tokens | `findex_investigate` | `findex_context` | difference |
|---|---|---|---|
| 1,000 | 36.4 | 44.6 | −8.2 [−15.4, −2.5] |
| 2,000 | 38.2 | 48.9 | −10.7 [−19.3, −3.8] |
| 4,000 | 39.4 | 55.6 | −16.2 [−25.7, −8.6] |

**The new tool loses to the existing one here.** These questions name one or two definitions, and the oracle chunks are where the names occur, also in tests; that is a text
search. The tool's description sends such questions to `findex_context`. LocAgent's tools show 9.9% at 2,000, *not comparable*: the rebuilt files are partly damaged for its
parser and it leaves out tests by design. None of this is the published task, in which a model picks an answer.

## 4. Choices made on development data

[dev-search.txt](dev-search.txt): 609 questions, right in %: forward breadth first 94.9, always widening the cheaper side 95.1, taking turns 94.6, backward 92.9, forward with every
kind of step at once 94.7. All but backward are within chance of each other, so the simplest stayed: forward, surest kinds of step first. On development questions 200 definitions
and a quarter of the work gave the same answers as 400. There is no beam, no learned weight and no kept graph.

## 5. Time and memory ([performance.json](performance.json), 4 cores)

| | typeorm, 3,829 files | pygments, 3,349 | xstate, 2,992 | click, 179 |
|---|---|---|---|---|
| first question of a session, p50 / p95 ms | 339 / 1,240 | 177 / 598 | 217 / 1,265 | 62 / 98 |
| known ends, warm, p50 / p95 / p99 ms | 3 / 412 / 471 | 2 / 54 / 73 | 3 / 125 / 180 | 2 / 24 / 28 |
| in words, warm, p50 / p95 ms | 1,774 / 1,828 | 798 / 961 | 361 / 669 | 164 / 249 |
| after an edit, p50 / p95 ms | 127 / 149 | 35 / 118 | 78 / 435 | 64 / 84 |
| four sessions at once, p95 ms | 569 | 333 | 367 | 67 |
| peak memory, and after 400 more questions, MB | 188 / 188 | 97 / 97 | 158 / 162 | 39 / 39 |

Median over the held-out questions with known ends 4 ms, p95 123 ms. Questions in words cost up to two seconds in a large project; `findex_context` takes about 20 ms.
The index did not change: no new table, no new file.

## 6. Nothing else moved

`findex_context`, `findex_search`, `findex_rank` and `findex locate` gave the same bytes as the release before on 832 answers. Relations of the development repositories:
call edges 99.8 / 99.0, as before. A Python field declared as a base class is now read by its declaration; that changed no figure for the worse.

## Not done

- LocAgent, SWE-QA and SWE-QA-Bench with a language model: that needs a paid API or a GPU. No claim is made about answers of agents.
- SWE-QA-Bench and DeepRepoQA: not run. Their references are written answers that a model has to judge.
- Accuracy and speed on Windows.

## Verdicts

| Against | Known ends | Words | Overall |
|---|---|---|---|
| Findex before | won | won on chains, **lost on SWE-QA chunks** | won for connections; `findex_context` stays the tool for finding code |
| Codegraph, Repowise, Codebase Memory | won | not run | won on static chains only |
| LocAgent's graph and tools, Python | won | won | won as tools; its agent: not comparable |
| SWE-QA, SWE-QA-Bench, DeepRepoQA (published) | – | – | not comparable |

## Files

`questions.jsonl.gz` (ends and routes), `answers.json.gz` (each system's paths), `known-ends.txt`, `words.jsonl.gz`, `words-scores.json.gz` (ablations too), `words.txt`, `sweqa-scores.json.gz`
(numbers of questions only), `sweqa.txt`. Harness: `validation/harness/hops_bench.py`, `hops_words.py`, `hops_perf.py`, `sweqa_bench.py`, `locagent_tools.py`.

**After scoring** two sentences of the answer, one of the tool's description and a comment changed (a missing path is not proof), and the plugin check learnt the new tool's name.
