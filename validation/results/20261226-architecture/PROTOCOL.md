# Architecture benchmark: rules fixed before the held-out projects were opened

Written and committed before any system was run on a held-out project. Findex is frozen at the commit that holds this file.

## Data

- **Fresh projects** (`corpus.json`): 71 GitHub projects whose own maintainers map paths to components in
  `.github/labeler.yml`. Drawn by `arch_corpus.py`: at least 100 stars, a licence, 40 to 6,000 source files, at least 4
  components that cover at least 40 % of the files, none over 70 %, at most 2 projects of an owner, none used in an
  earlier Findex benchmark. A hash of the name puts 24 in `dev` and 47 in `held`. `labeler.yml` and `CODEOWNERS` are
  not in the snapshots any system sees. Labels are what maintainers call an area of the code; they often follow folders.
- **Academic systems**: file dependencies and expert groupings published with StructSAR. Six were used in development
  (ant, argouml, sweetHome, lucene, libxml, commons). Ten are held out: archstudio, bash, chromium, hadoop, hdc, hdf,
  jabref, oodt, teammates, pandas.
- **Dependencies**: TypeScript's `resolveModuleName`, Pyright, and rust-analyzer's SCIP index. rust-analyzer gets a
  `cargo` that only reads manifests, so nothing of a project is built. It is stopped after four minutes; projects
  without an index are listed and not judged. In development the first five Rust projects were indexed before that
  `cargo` was in place, and their build scripts did run, in the closed container; their indexes were made again.
- **Questions** (`arch_questions.py`): `label` asks where a maintainers' component lives; `document` quotes a sentence
  of the project's documents about one path, asked of snapshots without documents; `uses` / `used_by` ask about
  packages, with facts from the compilers or `cargo metadata`; `whole` asks nothing and wants the declared packages.

## Systems

- **Findex**, no model beyond its own index, no setting per project.
- **Graphify** v8 at `93060102` (0.9.133), its primary, code-only pipeline (`graphify update`), no LLM. Questions go to
  its `query` with default settings; depth 1 and 3 and depth-first were tried on `dev` and were no better. `whole` gets
  its `GRAPH_REPORT.md`. Its published answer accuracy comes from an LLM that writes answers and is not compared.
- **Graphify's clustering on Findex's graph**, and **Leiden** alone on it, so that grouping is compared on equal input.
- **Folders** at depth 1 and 2, and **declared packages**.
- **SARIF** (FSE 2023): its published output, for the seven held-out systems it covers. It also reads the text of the
  source. Scored on the files its output holds. Other published numbers (GAER, Table 2) are quoted, not compared: their
  files and metrics may differ.
- **Findex before this phase** (`findex context`, `findex overview`) on the questions.

A file no system places counts as a group of its own. Graphify's communities hold symbols: a file goes to the one with
most of its symbols, the lower number on a tie. Its file dependencies are its import relations; with every relation
between symbols they are shown beside.

## Measures

- Grouping: pair F1 (first), ARI, MoJoFM, a2a, c2c at 50 %.
- Dependencies: precision and recall of file edges and of edges between components. Statements the compiler cannot
  resolve are not judged and are counted.
- Questions: share of key facts named within 500, 1,000, 2,000, 4,000 and 8,000 tokens (first: 4,000), every answer cut
  by the same estimate; for `uses` / `used_by` also the share of facts shown with a file that has the dependency.
- 95 % intervals and paired differences: bootstrap over projects, 10,000 draws. *Won* needs an interval of the paired
  difference that leaves out zero.

## Targets

98 % precision and 90 % recall of dependency edges; 85 % pair F1; 80 % of key facts at 4,000 tokens; a real improvement
over Graphify; no generative model. A target that is missed is reported as missed.
