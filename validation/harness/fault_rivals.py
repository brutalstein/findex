#!/usr/bin/env python3
"""SweRankEmbed-Small, the encoder of SWERank and of SpIDER's published runs, on a CPU.

    python validation/harness/fault_rivals.py --home DIR --model DIR --split dev

The published weights (revision 745d2a06) run through the NomicBERT forward pass in bfloat16 with CLS pooling, 1,024 tokens per text and
the query prefix of SWERank's own script. The files under --model are the ones of the Hugging Face repository; no code from it is run.
Vectors are kept by the hash of the text, so snapshots of one repository share them. Needs torch, tokenizers and safetensors.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import time

import numpy as np
from safetensors.torch import load_file
from tokenizers import Tokenizer
import torch
import torch.nn.functional as F

from fault_bench import bodies
from fault_corpus import key, load, rank

PREFIX = "Represent this query for searching relevant code: "
LIMIT = 1024
KEEP = 500  # the pool SpIDER explores


class Encoder:
    def __init__(self, folder: Path):
        kind = self.kind = torch.bfloat16
        w = self.w = {k: v.to(kind) for k, v in load_file(str(folder / "model.safetensors")).items()}
        config = json.loads((folder / "config.json").read_text())
        self.tokenizer = Tokenizer.from_file(str(folder / "tokenizer.json"))
        self.tokenizer.no_padding()
        self.tokenizer.no_truncation()
        self.turn = 1.0 / (config["rotary_emb_base"] ** (torch.arange(0, 64, 2).float() / 64))
        self.layers = [[w[f"encoder.layers.{i}.{n}"] for n in ("attn.Wqkv.weight", "attn.out_proj.weight", "mlp.fc11.weight", "mlp.fc12.weight", "mlp.fc2.weight",
                                                              "norm1.weight", "norm1.bias", "norm2.weight", "norm2.bias")] for i in range(config["n_layer"])]

    @torch.inference_mode()
    def forward(self, ids: list[list[int]]) -> torch.Tensor:
        length, size = max(map(len, ids)), len(ids)
        x, mask = torch.zeros(size, length, dtype=torch.long), torch.zeros(size, length, dtype=torch.bool)
        for i, row in enumerate(ids):
            x[i, :len(row)], mask[i, :len(row)] = torch.tensor(row), True
        w, norm = self.w, lambda h, a, b: F.layer_norm(h, (768,), a, b, 1e-12)
        h = norm(w["embeddings.word_embeddings.weight"][x] + w["embeddings.token_type_embeddings.weight"][0], w["emb_ln.weight"], w["emb_ln.bias"])
        angle = torch.outer(torch.arange(length).float(), self.turn)
        angle = torch.cat((angle, angle), -1)
        cos, sin = angle.cos().to(self.kind), angle.sin().to(self.kind)

        def rotate(q):
            a, b = q.chunk(2, -1)
            return q * cos + torch.cat((-b, a), -1) * sin

        seen = None if bool(mask.all()) else mask[:, None, None, :]
        for qkv, out, up, gate, down, a1, b1, a2, b2 in self.layers:
            q, k, v = F.linear(h, qkv).view(size, length, 3, 12, 64).permute(2, 0, 3, 1, 4)
            h = norm(h + F.linear(F.scaled_dot_product_attention(rotate(q), rotate(k), v, attn_mask=seen).transpose(1, 2).reshape(size, length, 768), out), a1, b1)
            h = norm(h + F.linear(F.linear(h, up) * F.silu(F.linear(h, gate)), down), a2, b2)
        return F.normalize(h[:, 0].float(), dim=-1)

    def encode(self, texts: list[str], tokens: int = 3000) -> np.ndarray:
        ids = [e.ids if len(e.ids) <= LIMIT else [*e.ids[:LIMIT - 1], e.ids[-1]] for e in self.tokenizer.encode_batch(texts)]
        order, out, at = sorted(range(len(ids)), key=lambda i: len(ids[i])), np.zeros((len(ids), 768), np.float32), 0
        while at < len(order):
            end = at + 1
            while end < len(order) and (end - at + 1) * len(ids[order[end]]) <= tokens:
                end += 1
            out[order[at:end]] = self.forward([ids[i] for i in order[at:end]]).numpy()
            at = end
        return out


class Kept:
    """Unit vectors by text hash, as half floats in one growing file."""

    def __init__(self, home: Path, encoder: Encoder):
        self.names, self.data, self.encoder = home / "swerank.keys", home / "swerank.f16", encoder
        self.known = {}
        if self.names.exists():
            keys = self.names.read_bytes()
            self.known = {keys[i:i + 16]: i // 16 for i in range(0, len(keys), 16)}

    def get(self, texts: list[str]) -> np.ndarray:
        keys = [hashlib.blake2b(t.encode("utf-8", "replace"), digest_size=16).digest() for t in texts]
        new = {k: t for k, t in zip(keys, texts) if k not in self.known}
        if new:
            got = self.encoder.encode(list(new.values())).astype(np.float16)
            with self.data.open("ab") as data, self.names.open("ab") as names:
                data.write(got.tobytes())
                names.write(b"".join(new))
            for k in new:
                self.known[k] = len(self.known)
        table = np.memmap(self.data, np.float16, "r", shape=(len(self.known), 768))
        return np.asarray(table[[self.known[k] for k in keys]], np.float32)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--home", type=Path, required=True)
    parser.add_argument("--model", type=Path, required=True)
    parser.add_argument("--split", action="append", required=True)
    parser.add_argument("--limit", type=int)
    parser.add_argument("--most", type=int, help="leave out snapshots with more functions than this (for a quick look only)")
    parser.add_argument("--least", type=int, default=0, help="leave out snapshots with fewer functions than this")
    parser.add_argument("--minutes", type=float, help="start no further report after this time; reports come in the order of the hash of their names")
    parser.add_argument("--threads", type=int, default=4)
    args = parser.parse_args()
    torch.set_num_threads(args.threads)
    encoder = Encoder(args.model)
    kept = Kept(args.home, encoder)
    begun = time.monotonic()
    for split in args.split:
        for row in sorted(load(args.home, split), key=lambda r: rank(r["id"]))[:args.limit]:
            if args.minutes and time.monotonic() - begun > 60 * args.minutes:
                break
            out = args.home / "runs" / split / "swerank" / (key(row["id"]) + ".json")
            if out.exists() or not row["truth"]["functions"] and row["official"] is None:
                continue
            if not args.least <= sum(map(len, row["units"].values())) <= (args.most or 10**9):
                continue
            started, before = time.perf_counter(), len(kept.known)
            found = list(bodies(args.home / "trees" / split / key(row["id"]), row["units"]))
            ranked = []
            if found:
                scores = kept.get([text for _, text in found]) @ encoder.encode([PREFIX + row["issue"]])[0]
                ranked = [[*found[i][0], round(float(scores[i]), 4)] for i in np.argsort(-scores, kind="stable")[:KEEP]]
            out.parent.mkdir(parents=True, exist_ok=True)
            seconds = time.perf_counter() - started
            out.write_text(json.dumps({"id": row["id"], "seconds": round(seconds, 3), "units": len(found), "new": len(kept.known) - before, "ranked": ranked}))
            print(row["id"], len(found), "units", len(kept.known) - before, "new", round(seconds, 1), "s", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
