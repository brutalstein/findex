# Changelog

Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions
follow [Semantic Versioning](https://semver.org/); before 1.0, a minor version
may change CLI output, MCP tool output and the index schema. An index written
by a newer Findex is refused, not misread; `findex forget` rebuilds it.
Measured claims and their limits are listed in [docs/EVIDENCE.md](docs/EVIDENCE.md).

## [0.2.0] — unreleased

First release candidate. No earlier version was published.

### What a project is made of (2026-12-26)
- New: `findex architecture` and the MCP tool `findex_architecture` show a project's parts, their packages, purposes, interfaces and entry points, which part imports which with the line, and
  circles, for the whole project, one part or a question. Rust, TypeScript, JavaScript and Python; other languages get folders only. `findex look` ends its map with it.
- 47 fresh projects: 99.5% of the dependencies right and 99.2% found (Rust 98.3% and 92.9%); 90.5% of the key facts of 426 questions named within 4,000 tokens, Graphify 59.8%, Findex before 78.7%.
- Parts match the maintainers' components with a pair F1 of 75.9%: Graphify 10.9%, its clustering on Findex's graph 40.0%, second-level folders 70.7%. The target of 85% was missed.
- `findex overview` stays better for a bare list of packages in 1,000 tokens, `findex context` as good for finding what a sentence is about.
- Fixed: `findex investigate` could exceed its budget by a few tokens. Its `--json` now says `searched_every_known_step` instead of `complete`, and what a missing path means.
  [Method, tables and limits](validation/results/20261226-architecture/NOTE.md).

### How one definition leads to another (2026-12-26)
- New: `findex investigate` and the MCP tool `findex_investigate` show how two definitions in TypeScript, JavaScript or Python are connected: calls, base classes, methods that may
  replace the one called, and functions handed over, each step with its line. Without names it takes a question in plain words and guesses the ends.
- 840 compiler-made questions, 39 fresh repositories: 92.7% right, `findex_trace path` 69.6%, Codegraph's graph 63.6%, Repowise's 62.9%. 99.7% of the steps are ones the compiler has.
- 117 questions in plain words at 2,000 tokens: 68.3% of the functions on the chain are shown, 9.7% with `findex_context`; the whole chain in 32.5%.
- On SWE-QA, whose questions name what they are about, `findex_context` stays better (48.9% to 38.2%). A missing path is not proof that there is none.
- Fixed: `findex_trace path` printed unrelated callers as the path when its search hit a limit.
- Fixed: a Python field declared as a base class was read as the subclass first assigned to it. [Method, tables and limits](validation/results/20261226-multi-hop-investigation/NOTE.md).

### Better order of suspect functions, for less (2026-12-26)
- The 100 likeliest functions get a closer look: which part of the report meets their name, code, file and folders, and what kind of code they are. Callers and callees no longer
  change the order; they are still shown for the listed functions.
- On 232 fresh reports from 93 repositories a changed function comes first in 50.0%, 45.3% before; among the first five in 81.9%, 80.2% before, which is within chance.
  SweRankEmbed-Small, run on the same reports: 33.2% and 66.4%.
- The list in `findex_context` ends where functions fall behind, and its header is shorter. Answers show as many needed lines as before the list was added, more at small budgets.
- Peak memory of the largest answers halved (84 to 40 MiB) and the slowest take a third less time. The median answer is not faster.
  [Method, tables and limits](validation/results/20261226-function-localization-2/NOTE.md).

### Functions a bug report points to (2026-12-25)
- New: `findex locate` takes a bug report and lists the functions its fix most likely changes, each with lines, reasons and relations. `findex_context` starts its answer to a
  pasted report with the same list. No language model is called.
- On 261 held-out reports from 94 repositories, scored once: a changed function comes first in 47.9% and is among the first five in 73.2%; 16.5% and 42.5% before.
- Against SweRankEmbed-Small on 213 of them: 47.4% to 28.6% first, 73.2% to 57.7% in the first five. On SWE-bench Lite it is behind that model's published numbers
  (66.1% to 74.5% at ten), and larger rerankers are further ahead. SpIDER was not run.
- Answers to reports take longer (median 25 ms, 9 before) and show fewer lines at small budgets, because the list takes up to 15%.
  [Method, tables and limits](validation/results/20261225-function-localization/NOTE.md).

### Who calls what, bound to the right definition (2026-12-25)
- New: `findex trace` and the MCP tool `findex_trace` list callers, callees, references, implementations, impact and call paths in TypeScript, JavaScript and
  Python. Each row has its line and says how it is known: `inferred`, `possible` or `unresolved`. No compiler or language server is needed.
- `findex_context` uses the same analysis: calls that belong to a namesake are left out and counted.
- `findex_impact` no longer needs an imported index in these languages.
- Two held-out sets, 32 repositories, against TypeScript and Pyright, precision / recall of caller-to-callee pairs: 99.7 / 98.0 on the first,
  92.7 / 90.5 on the second. Codegraph 94.8 / 87.2 and 93.6 / 83.4; Repowise 99.9 / 81.6 and 99.5 / 81.9.
- On the second set call-site precision as registered is only 69%, below both, mostly because of names TypeScript types as `any`; without judging those, 99%.
  TypeScript recall there is 82%.
- Codegraph answers faster (0.2 ms against 1.4 to 3.5 ms) and more shortly. [Method, both tables and limits](validation/results/20261225-semantic-relations/NOTE.md).
- Fixed: on Linux the watcher took its own reads for changes and scanned the project again and again.

### Lines chosen by evidence (2026-12-25)
- `findex_context` no longer shows a fixed number of lines per file or keeps a place for a test. It spends the budget where it expects
  the most useful lines: one more file, or more of a likely file already open. File order is unchanged.
- Answers fit the budget they were given: 1 of 3,328 benchmark answers exceeds it, 453 before. The token estimate now counts
  words and punctuation, so `used_tokens` is higher than before for the same text.
- Held-out Semble benchmark, recall at 500 / 1,000 / 2,000 / 4,000 tokens with the model: 0.931 / 0.971 / 0.983 / 0.983; before 0.886 / 0.958 / 0.975 / 0.976;
  Semble 0.834 / 0.910 / 0.958 / 0.982. At 4,000 tokens the two are level, and Semble's chunks cut to three lines beat both.
- 140 fresh issue reports at 2,000 tokens: 70% of the shown lines are needed ones (29% before, Semble 25%) and 14% of the needed lines
  are shown (4%, 3%). At 1,000 tokens reports show fewer of the needed files than before (54%, 58%).
- Answers take 2 to 3 ms longer at the median. [Method, controls and limits](validation/results/20261225-region-budget/NOTE.md).

### Whole bug reports (2026-12-25)
- `findex_context` reads a pasted issue report as a document: title, prose, code blocks, stack frames, file paths and links
  each count for what they are. Before, words such as "calls" or "test" inside a report sent it to the wrong kind of search.
- It answers with up to ten likely files and calls them suspects.
- On 237 reports from 32 repositories never used for fitting, scored once: a file the fix changed comes first in 53.6%
  (44.3% before, Semble 38.4%), and is among the first five in 83.5% (66.2%, 63.7%). With the model 54.4% and 85.2%.
- Short questions are untouched: 3,753 benchmark answers rank the same files in the same order as before.

### `findex look` (2026-12-25)
- `findex look https://github.com/owner/name` keeps a GitHub repository on this computer, indexed, with a map of its parts,
  central files and most used definitions. Later calls need no network. `--ref` picks a branch, tag or commit. `--update` and `--remove` do what they say, and
  refuse when you have edited the copy.
- MCP tools take `repo: "owner/name"` for a saved repository. The property only appears once something is saved.
- This is the only command that uses the network. It runs your own Git over HTTPS and nothing from the repository.

### Dependencies (2026-12-25)
- Bundled SQLite moves to 3.54.1 (`rusqlite` 0.41), which fixes RUSTSEC-2026-0459. The minimum Rust version
  is now 1.89, up from 1.85. Ranking is unchanged; the median question takes about 0.5 ms longer (FX-BM-026).
- `serde_json` 1.0.157 and `rustix` 1.1.7 fix RUSTSEC-2026-0649, -0650, -0659 and -0486.

### Plain-language ranking (2026-12-25)
- `findex_context` and `findex_rank` share a new ranker with fitted weights in place of the hand-tuned
  multipliers described below. On 42 benchmark repositories never used for fitting: NDCG@10 0.878 without a
  model, 0.897 with it, Semble 0.865.
- Instructions around a subject (`Find the code for X. I need to modify it, so list the files first.`, in English or
  Turkish) no longer take part in ranking. Plain questions and names are untouched.
- The ranker learns from the project while answering: files that define what the best matches use, or sit beside
  them, move up. It adds no file and stores nothing.
- Each file's words are counted once, when it is indexed. Median answer 17.9 ms to 6.1 ms on 21 repositories.
- `findex_context` accepts tasks up to 8,000 bytes (was 1,000), and a long report that names an identifier is
  ranked as a report.
- Optional local embedding table in `findex-model/`; checksum-pinned, never downloaded, not required.
- A question that mentions a type or the word "test" is ranked as a question. Tests are shown when asked for
  (`tests for ...`, `which tests ...`, or any test word beside quoted code). A bare name defined in several files
  lists those files in rank order.
- `findex_rank` hits now carry `line`, `score`, `reason` and `excerpt`; `bm25_score` and `signals` are gone.
- Known loss: without the model, the 65 issues the old multipliers were tuned on go from hit@1 0.585 to 0.462
  (hit@10 0.923 to 0.985). The 55 later issues go from 0.382 to 0.418 (hit@10 0.800 to 0.909).

### Performance and installation
- Bound native source reads to at most eight workers while keeping SQLite
  writes ordered and transactional; recheck cloud-only, size and link status
  immediately before each read. Fall back to serial reads if workers cannot start.
- Rank and limit full-text candidates before fetching their bodies in the same
  SQLite read snapshot; retain ranking, source verification and truncation flags.
- Install Codex runtimes by verified content hash so active Windows MCP sessions
  do not block upgrades; reject a corrupt runtime before changing configuration.
- Record native 200–100,000-file scaling and wide-source query measurements,
  with source-equivalence, idle-resource and over-budget rollback assertions.
- Serialize `bm25_score` to three decimals in MCP and CLI JSON output. Ordering
  and hits are unchanged; the 17-digit tail cost about six model tokens per hit
  (mean raw tokens per query on the 115 frozen lookups: 263.8 to 243.0).

- Natural-language (concept) ranking demotes vendored copies (×0.5) and
  docs/examples/support scripts (×0.7) on the BM25 score, so project source
  outranks them on comparable matches. Issue localization (65 tasks): hit@1
  0.446 to 0.462, recall@10 0.808 to 0.823; five tasks improved, none worsened.
  A nested `packages` directory counts as vendored; a top-level one does not.
- Concept ranking also relaxes FTS5's fixed BM25 length normalisation (b 0.75
  to 0.3), so large central files are not penalised for their size. Together
  with the path weights: hit@1 0.446 to 0.538, recall@10 0.808 to 0.869 on 65
  issues (held-out half 0.464 to 0.536); 19 tasks improved, 5 worsened by one
  to three ranks.
- Concept ranking scores a file higher when query words name its definitions
  (symbol-name field, weight 1). hit@1 0.538 to 0.585 on 65 issues (held-out
  half 0.536 to 0.607); 11 tasks improved, 2 worsened by one rank. Measured on
  the same tasks, Graphify reaches 0.123 and codebase-memory 0.246 hit@1 from the
  raw issue title. Targets 0.60 overall / 0.90 recall@10 are not yet met.
- A task that names an identifier and adds at least two descriptive words (a problem report such as
  `MissingSchema error raised when schema present`) now also runs the concept search: identifier
  evidence stays first, `ranked` lists definition files first, and the concept matches fill the remaining
  budget. Bare lookups and "where ... defined" questions are unchanged. On the 65 development tasks this
  removes four cases where the gold file was missing from the output. Fresh 55-issue holdout: gold
  recall@10 0.706 to 0.761, hit@10 0.745 to 0.800, hit@3 0.691 to 0.727, hit@1 0.364 to 0.345; the
  60% / 90% targets remain unmet (FX-DEC-20261030-004).
- Concept-task text output opens with `ranked files, most likely first: ...`
  (five files, rank order); packing groups snippets by kind, so the rank was
  not visible. The JSON report carries the same list in a `ranked` field. In a live Claude Haiku study on eight
  held-out issues, Findex-only sessions went from 4/8 to 6/8 correct and from
  420k to 143k tokens each (same issues the change was designed on; not an
  independent test).

### Added
- Optional lossless `format="compact"` for MCP lexical and exact-symbol results;
  the existing JSON object format remains the default.
- Exact-symbol `truncated` diagnostic for unexamined candidates, including
  stale candidates that exhaust the bounded verification window.
- `findex_context` / `findex context`: one call returns a name's definition,
  call sites with their enclosing function, or its tests, with a coverage line
  checked against `git grep`. Intent routing in English and Turkish.
- Owner-qualified call sites (`Type::method`, `self.method`, generics), with
  external-crate exclusion for Rust.
- Native Claude Code plugin (marketplace, skills, bundled MCP runtime).
- Codex plugin: the same MCP server and skills (`plugin/.codex-plugin`,
  `plugin/scripts/install-codex.ps1`).
- Persistent Tree-sitter definitions (Rust, Python, TypeScript/JavaScript, C++),
  SCIP and captured-LSP reference imports, bounded file impact.
- Watcher-backed MCP server (ReadDirectoryChangesW) with safe fallbacks.
- `findex forget`: deletes this project's cached indexes; imported SCIP/LSP
  evidence must be imported again.
- Release ZIPs with a CycloneDX SBOM, SHA-256 files and build-provenance
  attestation.

### Fixed
- Windows MSVC packages link the CRT statically and are tested with only
  Windows system directories on PATH, exposing hidden compiler-DLL dependencies.
- Excerpt redaction now precedes truncation, preventing a quoted credential
  from escaping masking when its closing quote crosses the excerpt boundary.
- Evaluation guards freeze corpus/tool identities, count interrupted live
  attempts, require successful MCP evidence and correct nDCG duplicate ranks.
- Cloud-only OneDrive (Cloud Files) placeholders are no longer read, so
  indexing no longer downloads them. `findex index` reports how many were left
  out.
- MCP tool errors no longer contain engine text or local paths.
- Removed, excluded or access-denied file text no longer survives in SQLite
  free pages, FTS5 segments or the WAL.
- A corrupt or newer-schema index fails closed instead of being rebuilt or
  misread.

### Security
- Offline-by-default validation; live model tests need explicit approval and
  verified Claude or Codex subscription login. API billing routes are blocked.
- No symlink or junction following; sensitive file names excluded from
  indexing, reads and imports.

### Known limitations
- Binaries are not Authenticode-signed; certificate signing is not configured.
- Call sites outside Rust are name-based, not type-resolved.
- Cloud-only files are not searchable until made available offline.
- Tested on Windows 11 and Windows Server CI images; not on Windows 10.
