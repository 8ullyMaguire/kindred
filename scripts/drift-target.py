#!/usr/bin/env python3
"""FB1, first half: how far is a reader's field from the instance anchor?

The owner asked for a pull that makes readers' taste converge toward theirs over time. Before any
code exists, the cheapest question is the one that decides whether the pull is doing work at all:
**how similar is a typical reader's tag profile to the anchor's, on this corpus?**

This is not a taste metric — it is overlap of *stated* tags, idf-weighted so that common fandom tags
do not decide it. A high number means readers already resemble the anchor (the pull is a no-op); a
low number means convergence is a large behavioural claim and the ramp should be conservative.

Definition, fixed before the run so the number cannot be re-read afterwards:
  reader vector   v_r[t] = count_r[t] * idf[t], L2-normalised over t
  anchor vector   v_o[t] = weight_t * evidence_t * idf[t], L2-normalised over t
  similarity      cosine(v_r, v_o) in [0, 1]  (all components are non-negative)
  idf[t]          = ln(1 + N_works / df[t]), df[t] = works carrying t
  cohort          readers with >= 10 bookmarked works, ordered by user_id, capped at --limit
  overlap         share of the reader's top-50 tags that appear in the anchor profile at all

Pre-registered bands (written into docs/ROADMAP.md FB1 before this ran):
  median >= 0.60  -> readers already resemble the anchor; the pull as specified is a no-op and the
                     premise needs revisiting before any code
  0.20 .. 0.60    -> the pull moves something; proceed to FB2 (reader key)
  < 0.20          -> readers are far from the anchor; convergence is a large behavioural claim,
                     keep the 0.30 ceiling and expect the ramp to cost recall (the g-cap arm prices it)

Usage: python3 scripts/drift-target.py [--db PATH] [--profile PATH] [--limit N]
"""
from __future__ import annotations

import argparse
import json
import math
import pathlib
import sqlite3
from collections import Counter, defaultdict


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--db", default=str(pathlib.Path.home() / ".cache/kindred-rs/search.db"))
    ap.add_argument("--profile", default=str(pathlib.Path.home() / ".cache/kindred-rs/owner-profile.json"))
    ap.add_argument("--limit", type=int, default=2000)
    args = ap.parse_args()

    con = sqlite3.connect(f"file:{args.db}?mode=ro", uri=True, timeout=30)

    # df over works: one pass over the tags table, distinct work per tag.
    df: Counter = Counter()
    for (tag_id,) in con.execute("SELECT tag_id FROM tags WHERE tag_id > 0"):
        df[tag_id] += 1
    n_works = con.execute("SELECT COUNT(*) FROM works").fetchone()[0]
    print(f"corpus: {n_works:,} works, {len(df):,} tag ids")
    idf = {t: math.log(1.0 + n_works / max(1, c)) for t, c in df.items()}

    anchor = json.loads(pathlib.Path(args.profile).read_text())
    anchor_ids = {t["id"]: t for t in anchor["tags"]}
    v_o = defaultdict(float)
    for t in anchor["tags"]:
        if t["evidence"] > 0:
            v_o[t["id"]] += t["weight"] * t["evidence"] * idf.get(t["id"], 0.0)
    norm_o = math.sqrt(sum(v * v for v in v_o.values())) or 1.0
    print(f"anchor: {anchor['works']} works, {len(anchor['tags']):,} tags, "
          f"{sum(1 for t in anchor['tags'] if t['evidence'] > 0):,} evidenced")

    # Reader tag sets: count per tag over that reader's works.
    by_reader = defaultdict(list)
    for user, work in con.execute("SELECT user_id, work_id FROM interactions ORDER BY user_id, work_id"):
        by_reader[user].append(work)

    work_tags: dict[int, list[int]] = {}
    readers = [(u, ws) for u, ws in by_reader.items() if len(ws) >= 10][: args.limit]
    wanted = {w for _, ws in readers for w in ws}
    print(f"cohort: {len(readers):,} readers with >=10 works ({len(wanted):,} distinct works)")

    for chunk in _chunks(sorted(wanted), 4000):
        q = ",".join("?" * len(chunk))
        rows = con.execute(f"SELECT work_id, tag_id FROM tags WHERE tag_id > 0 AND work_id IN ({q})", chunk)
        for work, tag in rows:
            work_tags.setdefault(work, []).append(tag)

    sims = []
    overlaps = []
    for user, works in readers:
        counts: Counter = Counter()
        for w in works:
            counts.update(set(work_tags.get(w, ())))
        if not counts:
            continue
        v_r = {t: c * idf.get(t, 0.0) for t, c in counts.items()}
        norm_r = math.sqrt(sum(v * v for v in v_r.values())) or 1.0
        dot = sum(v_r[t] * v_o.get(t, 0.0) for t in v_r) / (norm_r * norm_o)
        sims.append(min(1.0, max(0.0, dot)))
        top50 = [t for t, _ in counts.most_common(50)]
        overlaps.append(sum(1 for t in top50 if t in anchor_ids) / max(1, len(top50)))

    if not sims:
        print("no reader produced a vector; nothing measured")
        return 2

    sims.sort()
    overlaps.sort()

    def pct(xs: list[float], p: float) -> float:
        return xs[min(len(xs) - 1, int(p * (len(xs) - 1)))]

    print()
    print(f"readers scored: {len(sims):,}")
    print(f"cosine to anchor:  median {pct(sims,0.5):.3f}  p10 {pct(sims,0.1):.3f}  "
          f"p90 {pct(sims,0.9):.3f}  p99 {pct(sims,0.99):.3f}  max {sims[-1]:.3f}")
    print(f"top-50 tag overlap with anchor: median {pct(overlaps,0.5):.1%}  "
          f"p90 {pct(overlaps,0.9):.1%}  max {overlaps[-1]:.1%}")
    above = sum(1 for s in sims if s >= 0.60)
    print(f"readers at or above 0.60 cosine: {above:,} ({above/len(sims):.1%})")
    med = pct(sims, 0.5)
    band = "NO-OP" if med >= 0.60 else ("MOVES" if med >= 0.20 else "FAR")
    print(f"BAND: {band} (median {med:.3f}; bands pre-registered: >=0.60 no-op, 0.20-0.60 moves, <0.20 far)")
    return 0


def _chunks(xs: list[int], n: int):
    for i in range(0, len(xs), n):
        yield xs[i : i + n]


if __name__ == "__main__":
    raise SystemExit(main())
