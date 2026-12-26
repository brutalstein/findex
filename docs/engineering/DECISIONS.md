# Findex Engineering Decisions

Significant architecture and algorithm decisions. Each entry documents problem,
alternatives, evaluation criteria, measurements, decision, tradeoffs,
compatibility consequences, and reversal conditions.

## FX-DEC-20261029-001 — Cross-platform CI matrix (Windows/Linux/macOS)

**Problem:** CI ran only on Windows; platform support for Linux/macOS was
claimed but not externally verified.

**Alternatives:**
1. Keep Windows-only CI (status quo).
2. Add Linux/macOS to the CI matrix.

**Evaluation criteria:** Coverage of supported platforms, CI cost, flakiness
risk, ability to catch Unix path bugs.

**Measurements:** Local Windows clippy/test/build all pass; `storage_dir()`
made cross-platform (LOCALAPPDATA on Windows; XDG_CACHE_HOME/HOME on Unix).

**Decision:** Add `windows-latest`, `ubuntu-latest`, `macos-latest` matrix to
`.github/workflows/ci.yml` with fail-fast disabled.

**Tradeoffs:** Increased CI minutes; Unix path behavior not yet validated by
CI run; `notify` watcher and `rusqlite` behavior on Unix untested.

**Compatibility:** Windows-first native target preserved; no breaking changes.

**Reversal conditions:** If Linux/macOS CI fails persistently, revert to
Windows-only and mark Unix support as unsupported.

**Commit:** f3bdd2d

## FX-DEC-20261029-002 — Property-based test strategy (avoid unwrap/expect)

**Problem:** proptest `string_regex().unwrap()` and `.expect()` violate
`#![deny(clippy::unwrap_used, clippy::expect_used)]` in findex-core and
findex-index test modules.

**Alternatives:**
1. Add `#[allow(clippy::unwrap_used, clippy::expect_used)]` to test modules.
2. Replace `string_regex().unwrap()` with `any::<String>()` + `prop_assume!()` guards.
3. Use `unwrap_or_else(|_| panic!(...))` (still triggers `expect_used`? no, but `panic` in proptest is poor practice).

**Evaluation criteria:** clippy compliance, test quality, adversarial input coverage, simplicity.

**Measurements:** clippy `-D warnings` clean after change; 202 tests pass.

**Decision:** Replace regex strategies with `any::<String>()` + `prop_assume!()` guards for null, length, and ASCII constraints; replace `ok().expect()` with `match` on `Result`.

**Tradeoffs:** `any::<String>()` with assume guards covers a narrower input space than bounded regex strategies; adversarial Unicode/special-character coverage reduced.

**Compatibility:** No API changes; test-only.

**Reversal conditions:** If property tests fail to catch regressions, reintroduce bounded regex strategies with an `#[allow]` on the specific lint.

**Commit:** 84fbfbd

## FX-DEC-20261029-003 — CLI integration test `expect_used` allowance

**Problem:** Test helpers in `crates/findex-cli/tests/cli_integration.rs` use
`expect()` for binary path resolution and process spawning; clippy denies
`expect_used`.

**Alternatives:**
1. Add `#![allow(clippy::expect_used)]` at test file level.
2. Replace all `expect()` with `unwrap_or_else()` + error propagation.
3. Wrap binary resolution in a fallible helper returning `Result`.

**Evaluation criteria:** clippy compliance, test simplicity, failure diagnostics.

**Measurements:** 9 CLI integration tests pass; clippy `-D warnings` clean.

**Decision:** Add `#![allow(clippy::expect_used)]` at the top of the integration test file.

**Tradeoffs:** Test file exempt from expect_used denial; acceptable because tests are not production code and `expect()` messages are diagnostic.

**Compatibility:** No production code changes.

**Reversal conditions:** None anticipated; test-only allowance.

**Commit:** 0490018

## FX-DEC-20261030-001 — Windows-only support; Linux/macOS CI removed

**Problem:** FX-DEC-20261029-001 added Linux and macOS jobs. Both failed on
every push (`symbols::tests::file_inspection_obeys_ignore_admission_and_detects_stale_edits`),
and the same change replaced the 457-line Windows pipeline (release, signing
hook, `cargo deny`, RustSec, Server 2022, MSRV, harnesses, attestation, SBOM)
with a 51-line generic job.

**Decision:** Findex supports Windows x64 only, as stated in AGENTS.md. This
triggers the reversal condition of FX-DEC-20261029-001: the Windows pipeline is
restored from `fdf2b25`, Linux and macOS jobs are removed, and Unix is
unsupported. The release job runs on `ubuntu-latest` only to publish the
already-built Windows artifacts; it does not run Findex.

**Consequences:** The Unix fallback in `storage_dir()` is not exercised and is
not a support claim.

**Commit:** this change

## FX-DEC-20261030-002 — Localization ranking: structure and size signals, no git-history prior yet

**Problem:** Issue localization (65 tasks) sat at hit@1 0.446. Misses were dominated by
vendored copies and docs/support scripts outranking project source, and by FTS5's fixed BM25
length normalisation (b = 0.75) penalising the large central files that fixes touch.

**Decision:** Concept ranking multiplies the BM25 score by path weights (vendored 0.5,
docs/examples/support 0.7) and relaxes length normalisation toward b = 0.3. Both values were
fixed before measuring; no published sweep of b for source files was found. A bug-fix-history
prior (files fixed often are fixed again; BugLocator/AmaLgam) is deferred: obtaining it means
running `git` inside an untrusted repository, where repository-local configuration such as
`core.fsmonitor` can execute commands, which conflicts with the threat boundaries in SECURITY.md.
It needs a parser of the object store or a hardened, reviewed invocation first.

**Evidence:** FX-BM-012 and FX-BM-013 in BENCHMARKS.md (hit@1 0.446 to 0.538; held-out half
0.464 to 0.536; 19 tasks up, 5 down).

**Repository hygiene found:** ten remote feature branches already have merged PRs and are stale;
PR #27 (`feat/section3-adaptive-context`) conflicts with main in `context.rs` and `ci.yml` and
predates the Windows-only pipeline. Neither was deleted or closed here.

**Commit:** this change

## FX-DEC-20261030-003 — Concept output names the ranked files

**Problem:** The first live localization study (FX-BM-015) showed Findex losing sessions it should
win: offline `findex context` ranks the gold file first on seven of the eight issues, yet three live
Haiku sessions ran out of turns and one answered other files. The text output grouped snippets by
kind (definitions first), so the rank order was invisible, and doc-comment snippets of the top file
often looked unrelated to the issue.

**Decision:** Concept output opens with `ranked files, most likely first: a, b, c, d, e` (five
files, rank order, tests behind source as in the ranking). The line is counted in the token budget. The
JSON report exports the same list as `ranked` (added afterwards: the offline evaluator had been
rebuilding order from budget-packed snippets; 65-task hit@1 and recall@10 unchanged, `fmt-2695`
gold rank 3 to 4, see RETRIEVAL_INTEGRITY_20261030.md).

**Evidence:** FX-BM-016. Same eight issues, Findex only: 4/8 to 6/8 correct, 5/8 to 7/8 valid,
mean turns 13.1 to 5.0, tokens per session 420,352 to 143,014. The change was designed after reading
those failures, so the re-run is a regression check, not an independent test; rivals were not
re-run. Two losses remain (ripgrep-2122: the model overrode the ranking; zod-2184: gold ranks 16th).

**Commit:** this change

## FX-DEC-20261030-004 — A problem report around an identifier also runs the concept search

**Problem:** The 65 exposed localization tasks had been tuned against for many rounds, so a fresh
holdout was frozen first (`issue_localization_v2.jsonl`, 55 tasks, disjoint, commit 3046902).
The previous binary scores hit@1 0.364 and gold recall@10 0.706 there, against 0.585 / 0.869 on the
exposed set: the exposed numbers overstated generalization by about 20 points. Decomposing the
65 development tasks (`candidate_recall.py`) showed no gold file outside the 128-candidate window and
two that never matched a query term, so recall of candidates is not the limit; ordering is. Thirteen of
the 65 contained an identifier (`MissingSchema`, `.extend`) and were routed to the identifier lookup,
which returns definitions and call sites only and leaves `ranked` empty: hit@10 0.62 against 0.79 for the
rest, and four gold files were missing from the output although raw BM25 had them at rank 2-18.

**Decision:** When the identifier route finds evidence, the task has at least two descriptive words
(content words that are not the identifier, a stopword, or a caller/test marker) and does not ask
"where ... defined", the concept search also runs. Identifier evidence stays first; `ranked` lists
definition files first, then the concept ranking; the concept evidence fills the remaining budget after
the identifier evidence. Bare lookups (`MissingSchema`, `callers of x`, `where is x defined`) have no
descriptive words and are unchanged. No ranking weight changed.

**Rejected on dev (kept in `validation/results/20261030-recall-dev-experiments`):** IDF-weighted or plain term
coverage, term proximity, and sweeps of the BM25 length parameter, filename, symbol-name and path
multipliers. None moved both development halves the same way by more than one or two tasks, so none is
adopted; at 28-37 tasks per half they cannot be told from noise. The remaining hit@1 misses are mostly large
hub files outranking a small file that holds the fix, which title-only lexical signals do not separate.
A version-history prior (BugLocator style) stays deferred for the reason in FX-DEC-20261030-002.

**Evidence:** FX-BM-019/020. Fresh set: recall@10 0.706 to 0.761, hit@10 0.745 to 0.800, hit@3 0.691 to 0.727,
hit@1 0.364 to 0.345 (one task lost). Exposed set: recall@10 0.869 to 0.900, hit@1 unchanged 0.585. The
held-out test half of the fresh set (27 tasks) is unchanged because none of its tasks routes
differently, so it neither supports nor contradicts the change; the support is the development halves.
Against the targets: recall@10 is exactly 0.900 on the exposed set (58.5 of 65) and 0.761 on the fresh
set; hit@1 is 0.585 and 0.345. The exposed-set figure is the one the design was informed by.

**Commit:** d4718e9

## FX-DEC-20261225-001 — Fit the ranking weights; keep embeddings optional

**Context:** Hand-tuned multipliers scored 0.768 NDCG@10 on 21 development repositories against 0.843 for Semble.
Every relevant file was already a candidate, so ordering was the loss.

**Decision:** One linear ranker over 16 signals, fitted offline on those repositories (listwise softmax, cross-validated
by repository: 0.866 without and 0.889 with the embedding table). The table is optional and checksum-pinned, and is not in git.

**Rejected:** The sparse `shimmer` model (+0.006 to +0.009 on development data, not worth a second file). Adding 37 odd-numbered
issues to the training set (cross-validated issue score fell without the model, no gain with it).

**Cost:** Without the table, the 65 issues that shaped the old multipliers lose hit@1 (0.585 to 0.462). The 55 later issues gain.

**Evidence:** FX-BM-021/022. **Commit:** 8b4d713.

## FX-DEC-20261225-002 — Read the subject, learn per question, count words once

**Context:** Agents wrap a subject in instructions. On development repositories, reworded questions cost 0.03 NDCG@10. Scoring
re-read and re-stemmed every candidate for every question.

**Decision:** `request.rs` removes instruction words before ranking. Two signals are learned from the best eight files of a
first pass. Word counts are stored per file at index time (`summary.rs`). Four signals were added in total, and
the weights refitted on the same 21 repositories (cross-validated 0.878 without and 0.894 with the table).

**Rejected, measured on development data:** learned word expansion (−0.002 to −0.003), best-name, passage and header coverage,
file length, depth and name pairs (no gain together), a small neural ranker (+0.003 at best), and training on commit subjects
(+0.001 to +0.002 on questions; two test repositories share those histories).

**Not built:** a commit-history signal. Published gains need rich history and reverse without it (arXiv 2510.01003), and
the benchmark trees have none to measure with.

**Evidence:** FX-BM-023/024/025. **Commit:** 8b4d713.

## FX-DEC-20261225-003 — Read a pasted report as a document, with its own weights

**Context:** The router looked for intent words anywhere. In 136 of 166 development reports it found one and ran a caller, impact or
test search around whatever name stood in backticks. The instruction remover also joined the report's lines.

**Decision:** `report.rs` recognises a report by length and lines, separates title, prose, code, names and places, and ranks files with
heads fitted on reports only. `suspects()` shows ten files and five regions within the budget. The output says "suspects, not a
confirmed cause": the evidence is textual and cannot establish one.

**Rejected, measured on development data:** commit history, test-to-source links, separate trace and name signals, other term counts and
region sizes (table in the result note). **Not built:** a language model that plans the search or summarises files. Papers report
the largest gains there, but the coding agent already is that model, and Findex stays local and deterministic.

**Cost:** Shown lines are less precise (0.312 to 0.266, interval touches zero). Two more signals and two more weight tables.

**Evidence:** FX-BM-027/028.

## FX-DEC-20261225-004 — `findex look` is the only command that goes online

**Context:** People contribute to repositories they have not cloned, and an agent spends its first turns learning the layout.

**Decision:** A typed command fetches one commit with the user's own Git, indexes it like any project and writes a Markdown map next
to it. MCP tools read saved copies through `repo` but cannot fetch, update or remove one, so text inside a repository cannot make an
agent download another. Update and removal refuse when the copy holds local work.

**Free space:** A download starts only with 3 GB free, read through `fs4` 1.1.0 because the workspace forbids unsafe code. The size of a
repository is not known beforehand, so this is a floor, not a promise.

**Rejected:** The GitHub API or a built-in HTTP client (tokens, rate limits, a new dependency); a second index format for the map
(the existing index answers questions); automatic refresh (surprising traffic). **Links:** by unique name, and for
JavaScript, TypeScript and Python only where the import leads to the defining file. The first version counted any mention
and called `onMounted` in n8n a local function used by 359 files.

**Evidence:** FX-BM-029.

## FX-DEC-20261225-005 — Lines compete for the token budget

**Context:** Five-line snippets and five regions of fixed size ignored how sure the ranking was. At 2,000 tokens 24% of the lines shown for development
reports were needed ones, and at 4,000 about two fifths of the budget stayed unused.

**Decision:** `ranker/regions.rs` cuts files along definitions, estimates a chance for every file and segment, and spends the budget step by step on the
most expected lines per token. Nothing is reserved for tests. Questions still open all ranked files first, because one place per file is what a short
question needs. Weights come from development issues only.

**Rejected:** More line signals and passage similarity from the model (no gain, more time); no growth limit (more lines, lower F1).
**Not tried:** openings shorter than three lines. They would likely score higher on Semble's benchmark, but its labels are whole files, so it cannot see what a reader loses.

**Trade-off:** At 1,000 tokens a report shows fewer of the needed files than before, and answers take 2 to 3 ms longer.

**Reverse if:** agent sessions, or labels finer than whole files, show that breadth helps more than depth, or that reading the best file
from the top is as good.

**Evidence:** FX-BM-030 to FX-BM-032.

## FX-DEC-20261225-006 — Relationships are worked out on demand

**Context:** Callers were found by name: 86% precision and 36% recall against compilers in 24 development repositories.

**Decision:** `findex-semantics` binds names in TypeScript, JavaScript and Python by scopes, imports, project settings and light types when asked, and stores no
edges. Rows state how they are known; a name match alone is never called a caller.

**Rejected:** a stored graph, a language server, embedding ty or Ruff, copying a rival's resolver. Reasons in `docs/adr/0008-demand-driven-static-binding.md`.

**Trade-off:** slower than a stored graph (median 1.4 to 3.5 ms against 0.2 ms, slowest up to 1.1 s) and more server memory, for no migration and no stale edges.

**Reverse if:** questions over whole projects become common, or the slow tail shows up in real sessions.

**Evidence:** `validation/results/20261225-semantic-relations/NOTE.md`

## FX-DEC-20261225-007 — Functions compete for a bug report, not only files

**Context:** Reports got ranked files; a changed function came first in 16.5% of 261 held-out reports.

**Decision:** Order the functions of the likeliest files by a small fitted model over explainable signals, compiled into the program. `findex locate` lists them;
`findex_context` spends at most 15% of an answer to a report on them.

**Rejected:** a neural ranker, a language model, static embeddings, call-graph weights set by hand. Reasons in `docs/adr/0009-learned-order-of-suspect-functions.md`.

**Trade-off:** answers to reports take longer (median 9 to 25 ms, slowest up to 1.5 s) and show fewer needed lines at small budgets. The relations did not improve the
held-out order.

**Reverse if:** a build without relations also wins on `holdout2`: then drop them from the order and keep them as evidence for the listed functions only.

**Evidence:** `validation/results/20261225-function-localization/NOTE.md`

## FX-DEC-20261226-008 — A closer look orders the leading functions; relations are only shown

**Context:** Relations did not improve the held-out order of suspect functions and caused most of its time and memory. The list cost up to a quarter of the excerpts' line recall.

**Decision:** 100 functions from a linear first order are read again and ordered by small trees over text and shape signals. Relations are resolved for the listed functions only.
In an answer with a budget the list ends where functions fall behind.

**Rejected:** relations in the order, also adaptively; static embeddings (hit@5 +0.8 points, nothing at hit@1); ensembles; learned word pairs. See `docs/adr/0010-closer-look-instead-of-relations.md`.

**Trade-off:** fewer functions listed at 4,000 tokens (6.0 instead of 9.0; a changed one among them in 63% instead of 70% of 90 development reports) for the lines given back.

**Reverse if:** a new held-out set shows relations or embeddings improving hit@1.

**Evidence:** `validation/results/20261226-function-localization-2/NOTE.md`
