#!/usr/bin/env python3
"""FB1b: is the anchor a *pull* or a near-constant?

FB1a measured a median cosine of 0.164 between readers' tag emphasis and the anchor's — but a median
74 % overlap of a reader's top-50 tags with the anchor's 2,581 tags. Those two numbers together say
something the design has to answer: **the anchor is broad and shallow**. If almost every candidate
carries some anchor tag, then `owner_taste(c) = Σ w·e / Σ e` returns a non-zero value for almost every
work, the blend `(1-g)·score + g·taste` shifts everything by a similar amount, and the prior
discriminates weakly — which is one coherent explanation for F6's NO VERDICT (Δ −0.0053, CI
[−0.0183, +0.0078]) that is not "the sample was too small".

This measures the score distribution the blend actually consumes, over a deterministic sample of works.

Reported:
  zero share          works with NO anchor tag (score 0) — the corpus the prior cannot reach
  score quantiles     p10/p50/p90/p99 of `owner_taste` over works that have at least one anchor tag
  contrast            p90 − p10, and the share of works above 0.5
  effective spread    sd of the score; the blend can only move a ranking by g × spread

Decision rule, pre-registered in docs/ROADMAP.md FB1b before this ran:
  zero share >= 50 %  -> the prior is a *filter-shaped* pull on a minority of the corpus; keep it, and
                         say in SPEC that half the corpus is unreachable by the anchor
  contrast < 0.10     -> the prior is near-constant and cannot reorder anything at any g; the instance
                         field needs a sharper shape (top-k tags, idf weighting, per-fandom folds)
                         before any ramp is built — FB5 changes shape, not just plumbing
  otherwise           -> the prior discriminates; proceed, and the g-cap arm decides the ceiling

Usage: python3 scripts/prior-density.py [--db PATH] [--profile PATH] [--sample N]
"""
from __future__ import annotations

import argparse
import json
import math
import pathlib
import random
import sqlite3


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--db", default=str(pathlib.Path.home() / ".cache/kindred-rs/search.db"))
    ap.add_argument("--profile", default=str(pathlib.Path.home() / ".cache/kindred-rs/owner-profile.json"))
    ap.add_argument("--sample", type=int, default=20000)
    args = ap.parse_args()

    con = sqlite3.connect(f"file:{args.db}?mode=ro", uri=True, timeout=30)
    anchor = json.loads(pathlib.Path(args.profile).read_text())
    w = {t["id"]: t["weight"] for t in anchor["tags"] if t["evidence"] > 0}
    e = {t["id"]: t["evidence"] for t in anchor["tags"] if t["evidence"] > 0}

    total = con.execute("SELECT COUNT(*) FROM works").fetchone()[0]
    # Deterministic sample: order by a hash of the id, so two runs pick the same works.
    ids = [r[0] for r in con.execute(
        "SELECT id FROM works ORDER BY (id * 2654435761) % 1000003, id LIMIT ?", (args.sample,))]
    print(f"corpus: {total:,} works; sample {len(ids):,} (deterministic by id hash)")

    tags: dict[int, list[int]] = {}
    for i in range(0, len(ids), 4000):
        chunk = ids[i : i + 4000]
        ph = ",".join("?" * len(chunk))
        for work, tag in con.execute(
                f"SELECT work_id, tag_id FROM tags WHERE tag_id > 0 AND work_id IN ({ph})", chunk):
            tags.setdefault(work, []).append(tag)

    scores = []
    zeros = 0
    for wid in ids:
        ts = set(tags.get(wid, ()))
        num = sum(w[t] * e[t] for t in ts if t in w)
        den = sum(e[t] for t in ts if t in w)
        if den <= 0.0:
            zeros += 1
            continue
        scores.append(min(1.0, num / den))

    if not scores:
        print("no work carried an anchor tag; nothing measured")
        return 2

    scores.sort()

    def q(p: float) -> float:
        return scores[min(len(scores) - 1, int(p * (len(scores) - 1)))]

    mean = sum(scores) / len(scores)
    sd = math.sqrt(sum((s - mean) ** 2 for s in scores) / len(scores))
    above_half = sum(1 for s in scores if s > 0.5)

    print()
    print(f"works with no anchor tag: {zeros:,} of {len(ids):,} ({zeros/len(ids):.1%})")
    print(f"scored works: {len(scores):,}")
    print(f"owner_taste: p10 {q(0.10):.3f}  p50 {q(0.50):.3f}  p90 {q(0.90):.3f}  "
          f"p99 {q(0.99):.3f}  max {scores[-1]:.3f}")
    print(f"mean {mean:.3f}  sd {sd:.3f}  contrast p90-p10 {q(0.90)-q(0.10):.3f}  "
          f"share >0.5 {above_half/len(scores):.1%}")
    zero_share = zeros / len(ids)
    contrast = q(0.90) - q(0.10)
    if zero_share >= 0.50:
        band = "FILTER-SHAPED"
    elif contrast < 0.10:
        band = "NEAR-CONSTANT"
    else:
        band = "DISCRIMINATES"
    print(f"BAND: {band} (zero share {zero_share:.1%}, contrast {contrast:.3f}; "
          f"pre-registered: >=50% filter-shaped, contrast <0.10 near-constant)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
