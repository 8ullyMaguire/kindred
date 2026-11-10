#!/usr/bin/env python3
"""Price a per-work "similar works" sidecar before anyone builds it.

Question: can 116,433 works each get a top-10 neighbour list computed offline, at a cost a
frozen corpus makes acceptable? The naive answer (run the pool builder once per work) is
25 s x 116k = 32 days. The candidate shape is much cheaper: build tag->postings once, then for
each work union the postings of its TWELVE RAREST tags and score by idf-weighted overlap.

This measures the SHAPE, in Python, which is a deliberately pessimistic proxy: the real artefact
would be Rust. So the numbers that matter are rows touched and candidates per work; the wall
clock is an upper bound on what the binary would take.
"""
import sqlite3, time, heapq, random
from collections import defaultdict

DB = "/home/alvaro/.cache/kindred-rs/search.db"
t0 = time.time()
con = sqlite3.connect(f"file:{DB}?mode=ro", uri=True)
rows = con.execute("SELECT work_id, tag_id FROM tags WHERE tag_id > 0 ORDER BY tag_id").fetchall()
t_read = time.time() - t0
print(f"read {len(rows):,} tag rows in {t_read:.1f}s")

postings = defaultdict(list)
for w, t in rows:
    postings[t].append(w)
t_post = time.time() - t0 - t_read
sizes = sorted(len(v) for v in postings.values())
print(f"built postings for {len(postings):,} tags in {t_post:.1f}s")
print(f"posting size: median {sizes[len(sizes)//2]}, p90 {sizes[int(len(sizes)*0.9)]}, max {sizes[-1]:,}")

df = {t: len(v) for t, v in postings.items()}
work_tags = defaultdict(list)
for w, t in rows:
    work_tags[w].append(t)
avg_tags = sum(len(v) for v in work_tags.values()) / len(work_tags)
print(f"{len(work_tags):,} works, mean {avg_tags:.1f} tags each")


def neighbours(work, k=10, n_rare=12):
    tags = sorted(work_tags[work], key=lambda t: df.get(t, 0))[:n_rare]
    score = defaultdict(float)
    for t in tags:
        w_t = 1.0 / (1.0 + df.get(t, 1)) ** 0.5
        for other in postings[t]:
            if other != work:
                score[other] += w_t
    if not score:
        return [], 0
    top = heapq.nlargest(k, score.items(), key=lambda kv: (kv[1], -kv[0]))
    return top, len(score)


sample = random.Random(7).sample(list(work_tags), 500)
t1 = time.time()
cands = []
for w in sample:
    _, c = neighbours(w)
    cands.append(c)
dt = time.time() - t1
per = dt / len(sample)
print(f"500 works scored in {dt:.1f}s = {per*1000:.1f} ms/work (python)")
print(f"candidates per work: mean {sum(cands)/len(cands):.0f}, max {max(cands)}")
print(f"extrapolated full build: {per * len(work_tags) / 60:.1f} min in python here")
print(f"sidecar size: {len(work_tags)} works x 10 ids x 4 B = {len(work_tags)*10*4/1e6:.1f} MB + header")
