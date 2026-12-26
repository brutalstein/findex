# ADR-0012: A project's parts are its folders, cut where imports cross least; nothing is stored

**Status:** Accepted (2026-12-26).

## Problem

`findex_overview` counts files by top folder and `findex look` links files by names only one file defines. Neither says which parts a project has, what each is for, what it offers and which
lines tie it to the others. Clustering a symbol graph, as other tools do, gives hundreds of groups that match what maintainers call a component poorly.

## Decision

1. `imports.rs` reads import statements and `findex-semantics::project` finds the file they lead to. An edge between files exists only with such a line. Equal names never make an edge.
2. The file graph is read from indexed text for each question and not stored. No answer can be older than the index, and cited files are compared with their hash once more.
3. A part is a folder, or the loose files of a folder whose subfolders are parts. Which folders are split is decided by modularity over the import graph, with hub files weighted down. Modularity
   adds up over parts, so the best cut is found exactly from the leaves up: no seed, no chance, the same answer for the same files.
4. A split must gain something (0.02, inside a declared package 0.05), and two packages are never merged into one part. Expected size counts 0.8, which favours larger parts.
5. Declared, observed and inferred stay apart: packages and purposes are quoted with their line, dependencies are import lines, parts are called inferred.
6. A question in words is answered with parts, functions and files that fit it, called guessed, unless it names a path.
7. A tool of its own, `findex_architecture`: `findex_overview` takes no arguments and its output is relied on.

## Rejected, after measurement on development projects

Leiden and Louvain on imports, alone or with folders as extra nodes: much worse than folders alone. Weights by file count besides degree: no gain. Splitting whatever holds more than a share of all
files: loses F1. Merging small leftovers: no gain. Splitting flat folders by clusters: helped one project of thirty and gives parts without a name. A stored graph: reading takes well
under a second in most projects. A classifier for roles (infrastructure, domain, interface): no independent labels to measure it by. Calling something a boundary violation: no rule to
measure against; circles and heavy use are reported as facts.

## Consequences

- A project that keeps everything in one folder is one part, and a component spread over unrelated folders is not found as one.
- Where maintainers' components are simply the folders of the second level, taking those folders does as well.
- Imports only: calls over a network, plug-ins found at run time and generated code are not seen, and no arrow is no proof.
- Results and limits: [report](../../validation/results/20261226-architecture/NOTE.md).
