#!/usr/bin/env python3
"""Does the semantic axis change answers in the direction it claims?

Two arms on the same seeds: embed=0 and embed=W. What this reports, and what each number is for:

  identical  how many seeds return the same top-10 with and without the lean.
             All of them means the knob does nothing; that is a verdict, not a slow day.
  jaccard    mean overlap of the two top-10s. Below 0.2 means the lean replaced the ranking
             instead of leaning on it, which is what the cap exists to prevent.
  hits       mean `meta.embed.hits` — candidates that actually carried a vector. A sidecar with
             poor coverage is visible here rather than as a mysterious absence of effect.

Seeds come from the snapshot with stdlib sqlite3: this is a measurement tool, not the server,
so it may read the file the server keeps read-only.

Usage: measure-embed.py [BASE] [N_SEEDS] [WEIGHT]
"""
import json
import sqlite3
import sys
import time
import urllib.error
import urllib.request

BASE = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8030"
N_SEEDS = int(sys.argv[2]) if len(sys.argv) > 2 else 120
WEIGHT = float(sys.argv[3]) if len(sys.argv) > 3 else 0.25
DB = "/home/alvaro/.cache/kindred-rs/search.db"


def get(path):
    # The server rate-limits per address and answers 429 with Retry-After; a measurement that
    # dies on its own limiter is measuring the limiter, so wait and continue.
    for attempt in range(12):
        try:
            with urllib.request.urlopen(BASE + path, timeout=600) as r:
                return json.load(r)
        except urllib.error.HTTPError as e:
            if e.code != 429:
                raise
            wait = int(e.headers.get("Retry-After") or "10")
            print(f"  429, waiting {wait}s", flush=True)
            time.sleep(min(wait, 120))
    raise SystemExit("NO VERDICT: the server rate-limited the measurement for 12 retries")


def seeds():
    conn = sqlite3.connect(f"file:{DB}?mode=ro", uri=True)
    rows = conn.execute(
        "SELECT id FROM works WHERE complete = 1 AND kudos > 200 ORDER BY kudos DESC LIMIT ?",
        (N_SEEDS,),
    ).fetchall()
    conn.close()
    return [r[0] for r in rows]


def main():
    ss = seeds()
    if len(ss) < 60:
        print(f"NO VERDICT: only {len(ss)} seeds")
        return
    same = 0
    jac = 0.0
    hits = 0.0
    empty = 0
    for i, seed in enumerate(ss):
        a = get(f"/api/v1/recommend?seed={seed}&n=10&embed=0")
        b = get(f"/api/v1/recommend?seed={seed}&n=10&embed={WEIGHT}")
        ai = [x["id"] for x in a["items"]]
        bi = [x["id"] for x in b["items"]]
        if len(ai) < 2 or len(bi) < 2:
            empty += 1
            continue
        same += ai == bi
        jac += len(set(ai) & set(bi)) / max(1, len(set(ai) | set(bi)))
        hits += (b["meta"].get("embed") or {}).get("hits") or 0
        if (i + 1) % 20 == 0:
            print(f"  {i + 1}/{len(ss)}", flush=True)
    n = len(ss) - empty
    if n < 60:
        print(f"NO VERDICT: only {n} seeds returned a usable list (empty={empty})")
        return
    jac /= n
    hits /= n
    print(f"seeds: {n}  weight: {WEIGHT}  empty: {empty}")
    print(f"identical top-10: {same} ({100 * same / n:.0f}%)")
    print(f"mean top-10 Jaccard between arms: {jac:.3f}")
    print(f"mean candidates with a vector: {hits:.0f} of 1200")
    if hits < 100:
        print("VERDICT: too little coverage for this to mean anything; finish the sidecar build")
    elif same == n:
        print("VERDICT: the knob does nothing on this corpus; do not ship it on")
    elif jac < 0.2:
        print("VERDICT: the lean replaces the ranking rather than leaning on it; lower the weight")
    else:
        print("VERDICT: it leans — proceed to the held-out recall comparison (expect NO VERDICT)")


if __name__ == "__main__":
    main()
