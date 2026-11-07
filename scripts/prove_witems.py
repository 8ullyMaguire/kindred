#!/usr/bin/env python3
"""Prove W1-W5 from the running server, reading the SSR boot payload.

The API is rate-limited per client hour and a day of gate runs exhausts it, so the
proofs come from the pages a reader actually loads (which carry the same boot JSON)
and from the one API call each where the API is the point.
"""
import html
import json
import re
import sys
import urllib.request

BASE = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8030"


def get(path):
    with urllib.request.urlopen(BASE + path, timeout=180) as r:
        return r.read().decode("utf-8", "replace")


def boot(path):
    page = get(path)
    m = re.search(r'data-boot="([^"]*)"', page)
    if not m:
        return None, page
    return json.loads(html.unescape(m.group(1))), page


def main():
    print("== W1: oppose only within a tag type")
    b, page = boot("/neighbours?tag=slow%20burn&mode=repel")
    blocks = (b or {}).get("blocks") or []
    first_kind = None
    for blk in blocks:
        rows = blk.get("rows") or []
        if rows and first_kind is None:
            first_kind = rows[0].get("type")
        print(f"  block: {blk.get('heading','?')[:62]}  rows={len(rows)}")
        for r in rows[:3]:
            print(f"    {r.get('label','?')[:28]:28} type={r.get('type','?'):11} {r.get('note','')[:56]}")
    rows0 = (blocks[0].get("rows") if blocks else []) or []
    top_types = {r.get("type") for r in rows0}
    print(f"  first block types={top_types} -> same-type-at-top={'OK' if len(top_types) == 1 else 'MIXED'}")
    print(f"  blocks named 'same kind': {sum(1 for b2 in blocks if 'same kind' in (b2.get('heading') or ''))}")

    print("== W2: NPMI bounded, under-powered note, lift preserved")
    b, page = boot("/neighbours?tag=slow%20burn")
    blocks = (b or {}).get("blocks") or []
    rows = [r for blk in blocks for r in (blk.get("rows") or [])]
    npmi = []
    for r in rows:
        m = re.search(r"NPMI (-?[0-9.]+)", r.get("note") or "")
        if m:
            npmi.append(float(m.group(1)))
    print(f"  rows={len(rows)} npmi parsed={len(npmi)} "
          + (f"min={min(npmi):.2f} max={max(npmi):.2f} in-range={all(-1.0 <= v <= 1.0 for v in npmi)}" if npmi else ""))
    for r in rows[:3]:
        print(f"  {r.get('label','?')[:26]:26} {r.get('note','')[:96]}")
    under = [r for r in rows if "under-powered" in (r.get("note") or "")]
    diffshelf = [r for r in rows if "different shelf" in (r.get("note") or "")]
    print(f"  under-powered rows={len(under)} different-shelf rows={len(diffshelf)}")
    slowrom = [r for r in rows if "Slow Romance" in (r.get("label") or "")]
    if slowrom:
        print("  slow romance row: " + slowrom[0].get("note", "")[:110])

    print("== W3: algorithms change the order, the pool is reused")
    ids = {}
    for algo in ("canon", "overlap", "apart"):
        b, _ = boot(f"/recommend?seed=ao3_work:30788489&algo={algo}")
        items = (b or {}).get("items") or []
        ids[algo] = [i["id"] for i in items[:3]]
        meta = (b or {}).get("meta") or {}
        pool = meta.get("pool") or {}
        print(f"  {algo:8} first3={ids[algo]} pool_cached={meta.get('pool_cached')} "
              f"scored={pool.get('scored')} returned={pool.get('returned')}")
    print(f"  canon != overlap: {ids['canon'] != ids['overlap']}")

    print("== W3b: the coverage sentence (R16)")
    b, page = boot("/recommend?seed=ao3_work:30788489")
    print("  " + str((b or {}).get("coverage"))[:150])

    print("== W4: disagreement view")
    b, _ = boot("/disagree?seed=30788489&a=overlap&b=canon")
    rows = (b or {}).get("rows") or []
    gaps = [r.get("gap") for r in rows if r.get("gap") is not None]
    print(f"  rows={len(rows)} top gaps={gaps[:5]}")

    print("== W5: eval page renders the runs")
    page = get("/eval")
    print(f"  /eval bytes={len(page)} mentions NO VERDICT={'NO VERDICT' in page or 'NO-VERDICT' in page}")


if __name__ == "__main__":
    main()
