# Findex Roadmap and Acceptance Criteria

Status means *evidence*, not aspiration. No milestone is considered complete merely because source files exist.

## Context locality checkpoint (2026-10-29)

- [x] Bounded basename-word ranking and nearby query evidence; exact search and
  symbol hit lists stay unchanged on 115 reused navigation controls.
- [x] Native stable/MSRV 188 Rust tests, 49 Python tests, 29 security checks,
  six compiler fixtures and 460 rendered budgets without overruns.
- [x] Explicit optional SCIP preparation and path-free live event diagnostics,
  including concurrent calls to the same tool and native result envelopes.
- [x] Frozen 65-task comparison: hit@1 40.0% -> 44.62%, gold recall@10
  79.23% -> 80.77%; test aggregate also improves, with individual losses.
- [x] Six renewed live starts: all tools 2/2 public host regressions. Findex
  total tokens beat Graphify but lose to codebase-memory; model time loses to
  both. No timeout occurs; earlier failures remain historical evidence.
- [ ] Targets 60%/90%, general call precision/coverage, broad live superiority,
  all-language/all-size semantics and a newly validated release artifact.

[Prioritized gaps, implementation and evidence](engineering/COMPETITIVE_GAPS_20261029.md).

## Semantic position checkpoint (2026-10-28)

- [x] Nine native syntax languages; C, Go, Java and C# backfill unchanged source
  and respect stale-source/cache checks.
- [x] Imported semantic identities resolve from UTF-8 source positions through
  CLI/MCP, with explicit ambiguity, encoding, cap and stale statuses.
- [x] SCIP UTF-8/16/32 ranges, EOF positions and enclosing-module precedence;
  schema migration preserves old exact-ID access without inventing old ranges.
- [x] Native stable/MSRV 186 Rust tests, 46 Python tests, 29 security checks,
  115 unchanged navigation controls and six real rust-analyzer fixture cases.
- [x] Six primary subscription bugfix starts plus one separately approved
  diagnostic: published patches, source-only guards and native host grading.
- [ ] Live reliability/quality superiority: primary Findex 1/2 (one timeout),
  alternatives 2/2; the successful diagnostic does not replace the timeout.
- [ ] Complete runtime call graph, all-language/all-size semantics and broad
  competitor superiority remain unproven.

[Implementation, evidence and live-study scope](engineering/SEMANTIC_RESOLUTION_20261028.md).

## Quality targets checkpoint (2026-10-28)

- [x] Bounded concept retrieval and local Rust receiver-annotation evidence;
  explicit source/scope on every context report.
- [x] Native stable/MSRV: 167 Rust tests; 42 offline Python tests, 29 security
  checks, 115 unchanged navigation hit lists, 199 coverage claims and 960 budget
  checks pass.
- [ ] Real issue hit@1 >=60% and gold recall@10 >=90%: current 40.0% and 79.2%.
- [ ] General call-resolution quality >=90%: conditional macro precision exceeds
  90%, but Tokio micro precision is 88.1% and confident coverage falls sharply.
- [ ] Same-model/budget bugfix improvement: the new live campaign was blocked by
  execution permissions; no evaluable bugfix trials. The user declined new starts.
- [ ] Repackage and revalidate the new engine for a public release. Earlier
  package/cloud/SMB/scale evidence remains tied to the previous binary.

[Measured results and limitations](engineering/QUALITY_TARGETS_20261028.md).

## Release-candidate hardening (2026-10-27)

- [x] Lossless compact MCP search/symbol output; 115 roundtrips and unchanged
  source-hit lists against the previous binary, including 55 new queries.
- [x] Redaction-before-truncation regression and explicit bounded-symbol
  truncation diagnostics.
- [x] Native installed Codex plugin: eight tools, fixture source and compact
  output; six real Codex subscription sessions, all answers correct (small pilot).
- [x] Evidence guards for frozen sources/tools, interrupted live attempts,
  successful MCP calls and nDCG duplicate ranks; offline regressions in CI.
- [x] Bounded native I/O and metadata-first full-text retrieval, with unchanged
  reference results and concurrent-read-snapshot regressions on stable/MSRV.
- [x] Synthetic 200–100k-file native scaling, bounded idle resources and
  100001-file transactional rollback/recovery; arbitrary sizes remain unproven.
- [x] Codex upgrades while the previous executable is locked, repeat installation
  and corrupt-runtime refusal; verified immutable runtimes preserve active sessions.
- [ ] Universal superiority over alternatives: not demonstrated. Codebase-memory
  tree output remains smaller on three corpora and historical controls; code-edit,
  architecture and large live studies
  are outside the new pilot. See `docs/EVIDENCE.md` and the dated release report.

The initial milestone checklist below is historical planning, supplemented by
the dated evidence sections; unchecked future goals are not release promises.

## F0 — Foundation (validated Windows CI)

- [x] Four-crate Rust workspace, separate CLI/core/index/MCP responsibilities.
- [x] Source for Windows native official Claude CLI forwarding and optional plugin.
- [x] Source for local SQLite/FTS5 index with transactional updates and stale-hash filtering.
- [x] Source tests for file edit/removal, secret filename exclusions, MCP calls and project roots.
- [x] Windows build/test/package workflow checked into source tree.
- [x] Compile and unit-test on Windows CI (stable and Rust 1.85 MSRV).
- [ ] Confirm Claude Code plugin validation and actual MCP tool invocation.
- [ ] Publish first signed or explicitly unsigned preview artifact on GitHub.

## F1 — CI + Reliable Bootstrap

- [x] Include and enforce Cargo.lock in CI; vulnerability and license audit still pending.
- [x] CI `cargo fmt`, `clippy`, tests and scripted MCP smoke; real Claude launcher integration still pending.
- [ ] Launch/system tests on Windows 10/11; policy-compatible PATH and legacy shell-shim handling.
- [ ] CI branch protection, dependency updates, safe release provenance.
- [ ] End-to-end plugin integration checked against documented Claude Code versions.

## F2 — Change-Aware Index

- [x] Native Windows watcher and full-rescan recovery; branch/worktree stress testing remains pending.
- [ ] Reconciliation over 100k files without blocking interactive queries.
- [ ] Atomic generation-based index snapshots and multi-session concurrency tests.
- [ ] Path traversal, symlink/junction, OneDrive/network volume and Unicode case-fold tests.

## F3 — Structural Graph

- [x] Experimental Tree-sitter adapter and bounded definition spans for four language families; capability coverage is not complete.
- [x] Bounded captured LSP and SCIP import with source-hash verification; live LSP lifecycle is not implemented.
- [ ] Cross-language and service contract graph; captured-LSP symbol merges and source invalidation are partial building blocks.
- [ ] Real-data recall@k / line recall comparisons against lexical baseline.

## F4 — Adaptive Context and Validation

- [ ] Query planner, graph reranker and optional semantic embedding runner.
- [ ] Context-budget optimizer with citation/evidence anchors and graceful abstention.
- [ ] Verified memory lifecycle and deterministic source-impact reporting.
- [ ] Code-fix A/B outcomes measured against standard Claude Code and existing alternatives.

## F5 — Global Product Quality

- [ ] Opt-in telemetry with privacy controls, English first-party docs and full accessibility.
- [ ] Resource budgets per machine and reproducible benchmark reference suite.
- [ ] Red-team prompt-injection and secret-leak exercises; crash/recovery soak tests.
- [ ] Secure update, signed binary, SBOM, coordinated vulnerability disclosure and enterprise policy support.

## Evidence added after initial roadmap

- [x] Native Windows watcher and transactional known-file refresh; CLI cold
  searches and new paths still require reconciliation.
- [x] On-demand four-language Tree-sitter definition extraction in CLI and MCP.
- [x] Revision- and digest-keyed SQLite persistent symbol definitions (first
  slice, exact-name lookup, parser cache; complete after new CI verification).
- [ ] Native watcher-backed persistent symbol lookups without full project walk.
- [ ] Multi-session consistency, branch awareness, cross-language semantic
  reference graphs, benchmarks and signed production release.

- [x] Native watcher-backed exact-symbol MCP retrieval with a warm-query
  no-full-scan CI assertion, plus indexed-only AST access controls.

## Semantic evidence graph milestone (2026-10-11)

- [x] SCIP protobuf and normalized captured LSP reference adapters, with file
  admission, source hash, budget and transactional safety controls.
- [x] Reverse file-impact BFS on exact semantic symbol IDs with bounded depth,
  stale invalidation, cycle handling, source/line provenance and MCP/CLI tools.
- [ ] Live language server orchestration and document version synchronization (captured LSP UTF-16 position bounds are now checked).
- [ ] SCIP streaming import for very large generated indexes.
- [ ] Precise type/implementation/call graphs and cross-indexer federation.
- [ ] Independent real-world correctness and performance benchmarks.

## Validation milestone (2026-10-12)

Evidence: `validation/FINAL_VALIDATION_REPORT.md` and `validation/results/`.

- [x] Real Claude Code plugin validation and MCP tool invocation (`--mcp-config`,
  `--plugin-dir`, `findex claude`) on Claude Code 2.1.281 — closes the F0/F1
  integration items for that version.
- [x] Real-data recall@k / line recall vs a lexical (`git grep`) baseline and
  the previous build on 642 golden queries over 7 pinned corpora (F3).
- [x] Path traversal, junction, Unicode, long-path, case-fold, locked-file and
  concurrent-writer tests on Windows (F2 partial; OneDrive/network volumes
  still untested).
- [x] Cold indexing no longer O(files²): FTS rows keyed by file id.
- [x] RustSec audit job, CycloneDX SBOM in the release ZIP, build-provenance
  attestation on non-PR CI runs (F5 partial; binaries still unsigned).
- [ ] Code-fix A/B outcomes: a small Haiku study exists; larger models, more
  tasks and comparison with other navigation tools remain (F4).
- [ ] Query planner beyond definition-first + lexical, graph reranking,
  embeddings (F4) — not justified by measured failures yet.

## Call-site precision milestone (2026-10-26)

Evidence: `docs/EVIDENCE.md`, `validation/results/20261026-*`.

- [x] Owner-qualified caller precision on the frozen SCIP held-out split:
  ripgrep 0.523 → 0.714, tokio 0.376 → 0.567, with site recall up
  (0.957 → 0.981, 0.829 → 0.947). Known false negatives listed in EVIDENCE.
- [x] Coverage line still 279/279 against `git grep -w`.
- [x] Router: new frozen held-out v2, 57/60.
- [x] Live tests bill only the subscription (per-session `apiKeySource` check).
- [ ] Typed multi-language graph, Authenticode, Windows 10/SMB/OneDrive tests,
  token results beyond Haiku navigation tasks.

## Relationship accuracy milestone (2026-12-25)

Evidence: `validation/results/20261225-semantic-relations/NOTE.md`. Accuracy and speed were measured on Linux; Windows CI ran the tests.

- [x] Static binding of calls, references, bases and imports in TypeScript, JavaScript and Python, with tiers and hash-checked lines.
- [x] Call precision ≥ 98%, recall ≥ 95%, F1 ≥ 96% on the first held-out set, and for Python on both.
- [ ] The same for TypeScript on the second held-out set (recall 84%), and reference recall ≥ 98% on held-out code.
- [ ] Functions whose `.d.ts` declares them as constants; types from workspace packages that are not built.
- [ ] Slowest new questions below 100 ms (up to 1.1 s measured).
- [ ] Accuracy and speed measured on Windows.

## Suspect functions milestone (2026-12-25)

Evidence: `validation/results/20261225-function-localization/NOTE.md`. Accuracy and speed were measured on Linux; Windows CI ran the tests.

- [x] A pasted report gets an ordered list of functions with reasons, relations and open questions, from the command line and over MCP.
- [x] Ahead of SweRankEmbed-Small on held-out reports, without a language model.
- [ ] Hit@1 ≥ 60%, hit@5 ≥ 85%, recall@20 ≥ 90% on held-out reports (47.9%, 73.2%, 73.3%; second round, on a fresh and easier set, 50.0%, 81.9%, 79.0%).
- [ ] Level with SweRankEmbed-Small on SWE-bench Lite (behind its published numbers).
- [x] Relations that improve the order on held-out reports, or an order without them (now without: `validation/results/20261226-function-localization-2/NOTE.md`).
- [x] No loss of needed lines in answers to reports because of the list.
- [ ] A median answer to a report as fast as before the list (9 ms, now 27 ms).
- [ ] A fresh held-out set for the next change; `holdout` and `holdout2` are used up.
- [ ] Accuracy and speed measured on Windows.

## Architecture milestone (2026-12-26)

Evidence: `validation/results/20261226-architecture/NOTE.md`. Accuracy and speed were measured on Linux; Windows CI ran the tests.

- [x] Dependencies ≥ 98% precise and ≥ 90% found (99.5% and 99.2%; Rust 98.3% and 92.9%).
- [x] ≥ 80% of key facts in 4,000 tokens (90.5%), ahead of Graphify beyond chance.
- [ ] Parts ≥ 85% pair F1 against maintainers' labels (75.9%).
- [ ] A single large package cut the way its maintainers see it, and flat folders cut at all.
- [ ] Plain modularity instead of the chosen settings, tried on fresh projects; `held` is used up.
- [ ] The right place first for a question in words in more than half of them (39.2%).
- [ ] Imports of sibling Python libraries by their installed name.
- [ ] Whether agents work better with it.

## Multi-hop investigation milestone (2026-12-26)

Evidence: `validation/results/20261226-multi-hop-investigation/NOTE.md`. Accuracy and speed were measured on Linux; Windows CI ran the tests.

- [x] Ways of 2 to 5 steps between known definitions, ≥ 98% precise steps, ≥ 85% right on held-out code, ahead of the other tools' graphs.
- [x] Evidence of every step, hash-checked, within a token budget, from the command line and over MCP.
- [ ] Questions in plain words: the whole chain at 2,000 tokens in more than a third of them (32.5%).
- [ ] Possible dispatch ≥ 90% (79.3%).
- [ ] Mark an answer incomplete whenever a value of unknown type could hide the way (31 of 52 missed chains were not marked).
- [ ] Questions in words below 500 ms in large projects (up to 1.8 s).
- [ ] Whether agents answer or repair better with it.
