"""LocAgent's own code graph and tools, without its agent: `graph` stores the graph for relations_bench.py and hops_bench.py,
`serve` answers questions of hops_bench.py `words` one JSON line at a time.

Run with a Python that has the packages LocAgent pins (networkx 3.4.2, llama-index-core 0.11.22, llama-index-retrievers-bm25
0.4.0, tree-sitter 0.21.3 …) and with --locagent pointing at a checkout of github.com/gersteinlab/LocAgent. Nothing of the
measured projects is run; LocAgent reads them with `ast`.

Names of code in a question are looked up in LocAgent's dictionary of names first, as its search does with the terms it is given.
In LocAgent a language model picks the search words and the functions to walk from. Without one, `serve` gives the whole
question to its BM25 search, the first of its tools, and then prints what its graph tool says around the functions found, the
way its prompt tells the model to use them. This measures the tools, not the agent.
"""
from __future__ import annotations

import argparse
import json
import logging
from pathlib import Path
import re
import sys


def build(tree: Path):
    from dependency_graph.build_graph import build_graph
    return build_graph(str(tree), fuzzy_search=True, global_import=True)


def place(node: str, data: dict) -> tuple:
    return node.split(":")[0], int(data.get("start_line") or 0), int(data.get("end_line") or 0), node.split(":")[-1].split(".")[-1]


def links(graph) -> list:
    out = []
    for a, b, data in graph.edges(data=True):
        if data.get("type") in ("invokes", "inherits") and ":" in a and ":" in b:
            (path, line, _, _), (there, first, last, name) = place(a, graph.nodes[a]), place(b, graph.nodes[b])
            # The graph does not say on which line the call is.
            out.append([data["type"], path, line, 0, name, line, there, first, last, name, None])
    return out


def serve(tree: Path) -> None:
    from dependency_graph.traverse_graph import RepoEntitySearcher, traverse_tree_structure
    from plugins.location_tools.retriever.bm25_retriever import build_module_retriever_from_graph
    graph = build(tree)
    searcher = RepoEntitySearcher(graph)
    retriever = build_module_retriever_from_graph(entity_searcher=searcher, search_scope="all", similarity_top_k=30)
    print("ready", file=sys.__stdout__, flush=True)
    for line in sys.stdin:
        asked = json.loads(line)
        budget, out, used = 4 * asked["budget"], [], 0
        # A model would give its search the names in the question; those it looks up in its dictionary of names first.
        found = []
        for word in re.split(r"[\s`,;()\[\]{}\"'?!]+", asked["question"]):
            word = word.strip(".:")
            if re.search(r"\w_\w|\w\.\w|[a-z][A-Z]|^_|^[A-Z][a-z]", word) and not asked["question"].startswith(word):
                last = word.split(".")[-1]
                found += [n for n in searcher.global_name_dict.get(last, []) if "." not in word or n.endswith(word)][:4]
        found += [n.text for n in retriever.retrieve(asked["question"])]
        found = [n for n in dict.fromkeys(found) if graph.nodes[n].get("type") in ("function", "class")]

        def add(text: str) -> bool:
            nonlocal used
            if used + len(text) + 1 > budget:
                return False
            out.append(text)
            used += len(text) + 1
            return True

        # The functions found take half of the room as code, the graph around the first of them the other half.
        shown, listed = {}, set()
        for node in found:
            path, first, _, _ = place(node, graph.nodes[node])
            code = graph.nodes[node].get("code", "").split("\n")
            room = max(1, (budget // 2 - used) // 45)
            if used >= budget // 2:
                break
            text = f"{node}\n" + "\n".join(f"{first + i} | {l}" for i, l in enumerate(code[:min(room, 25)]))
            if add(text):
                shown.setdefault(path, []).extend(range(first, first + min(len(code), room, 25)))
        for node in found:
            tree_text = traverse_tree_structure(graph, node, direction="downstream", hops=2, edge_type_filter=["invokes", "inherits"], node_type_filter=["function", "class"])
            for row in tree_text.split("\n"):
                if not add(row):
                    break
                for word in row.split():
                    if ":" in word and word in graph:
                        listed.add(place(word, graph.nodes[word])[:3])
            else:
                continue
            break
        print(json.dumps({"text": "\n".join(out), "lines": shown, "places": sorted(listed)}), file=sys.__stdout__, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("graph", "serve"))
    parser.add_argument("--locagent", type=Path, required=True)
    parser.add_argument("--tree", type=Path, required=True)
    parser.add_argument("--out", type=Path)
    options = parser.parse_args()
    sys.path.insert(0, str(options.locagent))
    logging.disable(logging.WARNING)
    sys.stdout = sys.stderr  # its code prints
    if options.command == "graph":
        options.out.parent.mkdir(parents=True, exist_ok=True)
        options.out.write_text(json.dumps({"links": links(build(options.tree))}))
    else:
        serve(options.tree)
