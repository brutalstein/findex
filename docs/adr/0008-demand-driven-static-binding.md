# ADR-0008: Relationships are bound on demand, not stored

**Status:** Accepted for TypeScript, JavaScript and Python (2026-12-25). Rust keeps its earlier rules. Extends ADR-0006 and ADR-0007.

## Problem

`findex_context` found callers by name. In 24 development repositories that gave 86% precision and 36% recall against compiler answers,
and a caller could not be told from a namesake. `findex_impact` needed an imported SCIP index, which few projects have.

## Decision

`crates/findex-semantics` works out what a written name refers to when somebody asks. It parses with the Tree-sitter grammars Findex already
ships, lowers TypeScript, JavaScript and Python to one small representation, and evaluates it on demand:

1. **Scopes and imports.** Block, function and class scopes with hoisting and shadowing; aliases, re-exports, `export *`, CommonJS, `__all__`.
2. **Project settings.** `tsconfig` paths and references, `package.json` exports, workspaces, source folders of built files, Python roots.
3. **Light types.** Annotations, constructors, returns, literals, callbacks' parameters, generics, narrowing, and members through bases.
4. **Short library descriptions.** `src/library/` states what built-in and common standard-library functions return, so that a chain through
   `map` or `open` is not lost. They were written for Findex; none are copied from TypeScript or typeshed.

To answer "who calls this", the text index names the files that contain the name, or another name known to stand for it. Only
those are resolved.

**Nothing is stored.** Parsed files stay in memory by content hash; answers are recomputed when the index changes. There is no second
database to migrate, and no edge that outlives its source. A row whose file changed after it was read is dropped.

**Every row says how it is known:**

| Tier | Meaning |
|---|---|
| `compiler` | an imported SCIP or LSP reference whose file still has the imported hash. Only when the question asks for it (`compiled`) |
| `inferred` | bound to that definition by the rules above |
| `possible` | the call is bound to a method that the asked one overrides, so dispatch may lead there at run time |
| `unresolved` | the same name, target not found out |

A use that is bound to something else is left out and counted. A name match is never raised to `inferred`.

**Bounds.** 60,000 steps per name, 1,500 files and 20,000 places per question, eight levels of calls, nesting up to 2,000, and 24 MB of parsed source kept
between questions. Running out gives `unresolved` or a `truncated` answer, never a guess.

## Rejected

| Approach | Why |
|---|---|
| Embedding ty, Ruff's semantic crates or Pyrefly | Python only, git-only dependencies, hundreds of crates, newer Rust than our minimum |
| Running a language server | A mandatory process and installed packages; excluded by the project's boundaries |
| Copying Codegraph's resolver (MIT) | It would only tie with it, and it stops where types are needed |
| Repowise's resolver | AGPL-3.0 |
| Tables of stored edges | They would answer faster (0.2 ms in Codegraph), at the price of a schema, size and staleness. Without them a new answer takes 1.4 to 3.5 ms at the median (the slowest in a hundred up to 1.1 s) |
| Reading `package.json` files that Git ignores | Breaks the promise that ignored files are left out. A `workspace:` entry elsewhere names the folder instead |
| Resolved links in the project map | It needs the whole project resolved. Its "used by" files already agree with the compiler in 96.2% of 2,260 cases |
| Trying a question again when its budget runs out | No gain: it runs out at the same place. Answering its parts first does help |

## Consequences

- No type checker: types from packages that are not in the repository stay unknown, and so do untyped parameters and pytest fixtures.
- A file that does not parse in full may lose names; the answer says so.
- When a budget runs out, what was asked before can decide whether a name resolves. The row is then missing or `unresolved`, not wrong.
- Imported compiler evidence remains optional and is measured on its own.

Measurements: [validation/results/20261225-semantic-relations](../../validation/results/20261225-semantic-relations/NOTE.md).
