#!/usr/bin/env python3
"""Does a tag-overlap "similar works" strip show the same works as today's page strip?

The page strip currently comes from a 1,200-candidate pool with eight signals. A precomputed
sidecar would come from tag overlap alone. Before pricing that as a substitution, measure whether
it is one: overlap of the two top-10s on the same seeds, and where they disagree, whether the
sidecar still shares the seed's rarest tags (i.e. is it a defensible "similar", or noise).
"""
import sqlite3, heapq, sys
from collections import defaultdict

DB = "/home/alvaro/.cache/kindred-rs/search.db"
con = sqlite3.connect(f"file:{DB}?mode=ro", uri=True)
rows = con.execute("SELECT work_id, tag_id FROM tags WHERE tag_id > 0 ORDER BY tag_id").fetchall()
postings = defaultdict(list)
names = {}
for w, t in rows:
    postings[t].append(w)
df = {t: len(v) for t, v in postings.items()}
work_tags = defaultdict(list)
for w, t in rows:
    work_tags[w].append(t)
for (tid, name) in con.execute("SELECT tag_id, name FROM tags WHERE tag_id > 0 GROUP BY tag_id"):
    names[tid] = name


def top(work, k=10, n_rare=12):
    tags = sorted(work_tags.get(work, []), key=lambda t: df.get(t, 0))[:n_rare]
    score = defaultdict(float)
    for t in tags:
        w_t = 1.0 / (1.0 + df.get(t, 1)) ** 0.5
        for other in postings[t]:
            if other != work:
                score[other] += w_t
    if not score:
        return []
    return [w for w, _ in heapq.nlargest(k, score.items(), key=lambda kv: (kv[1], -kv[0]))]


seeds = [int(x) for x in open("/home/alvaro/pool_seeds.txt").read().split()]
current = {}
for line in open("/home/alvaro/poolcmp.txt"):
    seed, a, _b = line.rstrip("\n").split("|")
    current[int(seed)] = [int(x) for x in a.split(",") if x and x != "EMPTY"]

tot = 0.0
for seed in seeds:
    mine = top(seed)
    theirs = current.get(seed, [])
    ov = len(set(mine) & set(theirs)) / 10.0 if theirs else float("nan")
    tot += ov
    shared_tags = len(set(work_tags[seed]) & set(work_tags[mine[0]])) if mine else 0
    print(f"{seed}  overlap {ov:.1f}   sidecar first shares {shared_tags} tags: "
          f"{', '.join(names[t] for t in sorted(set(work_tags[seed]) & set(work_tags[mine[0]]))[:3]) if mine else ''}")
print(f"mean overlap: {tot/len(seeds):.3f}")
