---
name: map-project
description: Explore a new or unfamiliar codebase from scratch using Findex and verified source files. Use when asked to understand project architecture, entry points, modules, responsibilities, call relationships, tests, or where to start implementing a feature.
---

# Findex: project discovery

Use this skill in Codex or Claude Code, with the client's built-in source-reading and search tools for verification and fallback.

Goal: Build a **bounded, source-backed map for the current task**, not a fictional complete understanding of the repository.

For a GitHub repository outside this project, `findex look owner/name` prints a ready map (parts, central files, definitions used most) and keeps an indexed copy; it downloads that repository, so run it when the user asked about it. Links in the map come from names and imports, not from resolved calls. With `repo`, every step below works on that copy.

Check `findex_capabilities` only when you need to know the engine's supported languages, bounded scan limits, or when to choose native Claude tools. It does not scan the project or prove that all project files have been indexed.

1. When a new project is unfamiliar, call `findex_architecture` **once** without `about` (2,000 tokens; 4,000 for a large monorepo). It names the parts, their packages, entry points, what others import from them, and which parts use which, each with an import line. Parts are inferred from folders and imports; packages are declared; a stated purpose is the project's own words. For languages other than Rust, TypeScript, JavaScript and Python it shows folders only, and says so. `findex_overview` remains the plain inventory of file types and manifests. If the scan limit fails, continue with built-in tools.
2. Go closer with `about`: a folder, package or part name (`direction` `uses` or `used_by` to look one way), or a question such as "which part handles login". For a question the parts are guesses: check them against the cited files. No dependency shown is no proof that none exists.
3. Read the README, the manifests and the decision records it cites before you describe intent.
4. Ask `findex_context` targeted questions about entry points, startup, configuration, routing, storage, and tests. Prefer several small focused questions over a single massive context dump; start with a 1200–2000 token budget.
5. Call `findex_find_symbol` for exact discovered definitions, `findex_symbols` for selected files, and `findex_search` for implementation concepts. For independent subsystems, gather the relevant evidence separately.
6. Follow verified direct references only. If SCIP/LSP was explicitly imported, `findex_graph_symbol` can show source-backed typed *observations* for an exact opaque ID. Ordinary references are **not** proven calls. For runtime control/data flow, inspect actual implementations and tests.
7. Summarize per subsystem: entry point, responsibilities, dependencies observed, critical data flow (if proven), tests, known gaps, and file/line evidence. Mark uninspected, ignored, too-large and unavailable areas **not assessed**. Never claim 100% mastery.
8. For huge monorepos, scope by package/module and repeat this process locally. If index safety limits are reached or a scan fails, use Claude's built-in exploration and report the limitation. Do not disable index limits or spawn repeated indexing jobs.

Do not run builds, import third-party semantic indexes, modify the repository or launch external model calls as part of discovery unless separately required and authorized.
