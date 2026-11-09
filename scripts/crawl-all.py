#!/usr/bin/env python3
"""Crawl every surface kindred serves and report the ones that answer with an empty body.

The gate checks specific pages; this checks *all* of them, which is how a page like
/themes/255 -- a real route, HTTP 200, a heading, and nothing under it -- stays invisible.

Rules:
  * 200 with a marker like "Nothing to list here yet" is a FAIL: a page that renders a heading
    and no rows is a lie about having content.
  * 410 with "Not available here" is reported separately: it is a recorded refusal, not a bug.
  * anything 5xx, or a body under 400 bytes, is a FAIL.

Usage: python3 scripts/crawl-all.py [base] [outfile]
"""
import json
import re
import sys
import urllib.error
import urllib.request

BASE = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8030"
OUT = sys.argv[2] if len(sys.argv) > 2 else "/tmp/crawl.json"

EMPTY_MARKERS = [
    "Nothing to list here yet",
    "Nothing to show",
    "no rows",
    "No family with that id",
]
REFUSAL_MARKERS = ["Not available here"]


def get(path, timeout=45):
    url = BASE + path
    req = urllib.request.Request(url, headers={"User-Agent": "kindred-crawl/1.0"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace") if e.fp else ""
    except Exception as e:  # timeout, connection reset
        return 0, f"__error__ {e}"


def sqlite(db, sql, limit=None):
    import subprocess

    try:
        out = subprocess.run(
            ["sqlite3", "-readonly", db, sql], capture_output=True, text=True, timeout=60
        ).stdout
        vals = [v.strip() for v in out.splitlines() if v.strip()]
        return vals[:limit] if limit else vals
    except Exception:
        return []


def sample_dynamic():
    picked = []
    snap = "/home/alvaro/.cache/kindred-rs/search.db"
    for tag in sqlite(snap, "SELECT tag_id FROM tags GROUP BY tag_id ORDER BY COUNT(*) DESC LIMIT 8"):
        picked.append(f"/tags/{tag}")
        picked.append(f"/feed/tags/{tag}.xml")
    for work in sqlite(snap, "SELECT id FROM works ORDER BY kudos DESC LIMIT 6"):
        picked.append(f"/works/{work}")
    state = "/var/lib/kindred/kindred.db"
    themes = sqlite(
        state,
        "SELECT f.id FROM tag_family f JOIN tag_family_member m ON m.family=f.id "
        "GROUP BY f.id ORDER BY COUNT(*) DESC LIMIT 6",
    )
    # 255 is the family the owner found: a stored size with no member rows. Keep it in the set
    # so the crawl fails if the page ever goes back to claiming a count it cannot show.
    picked += [f"/themes/{t}" for t in themes] + ["/themes/255", "/themes/24", "/themes/999999"]
    return picked


def main():
    # The static surface, stated here rather than scraped, so a route added without a check
    # shows up as a diff in this file.
    paths = [
        "/", "/about", "/fandoms", "/media", "/stats", "/search?q=harry+potter",
        "/surprise", "/surprise?max_words=5000", "/today", "/room", "/neighbours",
        "/opposing", "/mix", "/themes", "/leaderboard", "/underrated", "/disagree",
        "/mirror", "/eval", "/arena", "/arena/vote", "/path", "/author?q=orphan_account",
        "/api/v1/health", "/api/v1/stats", "/api/v1/arena/leaderboard",
        "/feed.opml", "/sitemap.xml", "/robots.txt",
    ]

    # Dynamic ids taken from the live files, not invented: a hard-coded id is how a crawl
    # passes on a page that has been empty for months.
    status, sitemap = get("/sitemap.xml")
    if status == 200:
        for loc in re.findall(r"<loc>([^<]+)</loc>", sitemap):
            p = loc.split("kindred.polarisocial.xyz", 1)[-1] or "/"
            if p.startswith("/") and p not in paths:
                paths.append(p)

    # Dynamic ids from the live data, not invented. A crawl that only visits the sitemap cannot
    # see /themes/255, because the sitemap lists pages and not rows.
    paths += sample_dynamic()

    rows = []
    for p in paths:
        code, body = get(p)
        empty = [m for m in EMPTY_MARKERS if m in body]
        refusal = [m for m in REFUSAL_MARKERS if m in body]
        rows.append(
            {
                "path": p,
                "status": code,
                "bytes": len(body),
                "empty_marker": empty[0] if empty else None,
                "refusal": refusal[0] if refusal else None,
                "title": (re.search(r"<title>([^<]*)</title>", body) or [None, ""])[1][:80],
            }
        )
        too_small = len(body) < 400 and p != "/robots.txt"
        mark = "FAIL" if (code == 0 or code >= 500 or empty or too_small) else "ok"
        if refusal:
            mark = "410"
        print(f"  {mark:4} {code:3} {len(body):8} {p} {('<' + empty[0] + '>') if empty else ''}", flush=True)
        # Append as we go: a sweep that dies on a hung page still has the rows it already saw.
        with open(OUT + "l", "a") as fh:
            fh.write(json.dumps(rows[-1]) + "\n")

    with open(OUT, "w") as fh:
        json.dump(rows, fh, indent=1)
    # robots.txt is legitimately 150 bytes; a small body is only suspicious on a page.
    bad = [
        r
        for r in rows
        if r["status"] == 0
        or r["status"] >= 500
        or r["empty_marker"]
        or (r["bytes"] < 400 and r["path"] not in ("/robots.txt",))
    ]
    refused = [r for r in rows if r["refusal"]]
    print(f"\nCRAWL: {len(rows)} paths, {len(bad)} with nothing to show, {len(refused)} refused")
    for r in bad:
        print(f"  FAIL {r['status']} {r['path']} marker={r['empty_marker']}")


if __name__ == "__main__":
    main()
