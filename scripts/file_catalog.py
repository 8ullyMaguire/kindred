#!/usr/bin/env python3
"""File a brainstorm sweep into the kindred Concord project, over SQL.

Why SQL and not the HTTP API: the API files one idea at 15-65 s and rate-limits at
100 requests/min, so 409 ideas is a four-hour run. A feature row is what the page
reads; the API's extra work (embedding the text, scoring duplicates) buys nothing for
a batch whose titles are already deduped here.

What it does NOT invent: `impact` and `effort_score` stay NULL. The column is
nullable precisely so a row can exist without claiming a judgement, and filling 409
rows with section-defaults would put fabricated numbers into the Impact/Effort table
and the vote ranking.

Usage: file_catalog.py [--apply]   (dry run by default)
"""
import re
import sqlite3
import sys
import time

DB = "/home/alvaro/.local/share/concord/concord.db"
PROJECT_ID = 14
AUTHOR_ID = 1
CATALOG = "/tmp/kindred-catalog.tsv"

# Items whose idea already exists as an earlier numbered feature. They are filed
# rather than dropped — the sweep is meant to be complete — but each says which row
# it collides with, because a silent duplicate costs a merge and a silent omission
# costs an idea.
OVERLAPS = {
    300: "#33 Multi-seed intersection scoring",
    305: "#43 Anti-recommendations",
    306: "#33 Multi-seed intersection scoring",
    308: "#32 Completion-aware ranking",
    315: "#51 Series-aware recommendations",
    317: "#57 Cross-fandom bridge works",
    328: "#45 Tag canonical form resolution",
    330: "#42 Calibrated recommendation confidence",
    367: "#31 Tag trend detection",
    522: "#36 Session taste vector export/import",
    621: "#40 Ordered \"reading path\"",
    623: "#59 t-SNE/UMAP tag map",
    629: "#68 Tag \"temperature\" (contested tags)",
}

STOP = {"the", "a", "an", "of", "to", "and", "in", "on", "for", "with", "by", "as",
        "is", "it", "its", "that", "this", "from", "at", "or", "not", "no", "be"}


def tokens(text):
    text = re.sub(r"[`*_/()\[\],.:;|—–-]", " ", text.lower())
    return {t for t in text.split() if t not in STOP and len(t) > 2}


def jaccard(a, b):
    if not a or not b:
        return 0.0
    return len(a & b) / len(a | b)


def main():
    apply = "--apply" in sys.argv
    rows = []
    for line in open(CATALOG):
        line = line.rstrip("\n")
        if not line.strip():
            continue
        section, num, title = line.split("\t")
        rows.append((section, int(num), title))

    conn = sqlite3.connect(DB, timeout=30)
    existing = conn.execute(
        "SELECT id, title FROM features WHERE project_id = ?", (PROJECT_ID,)
    ).fetchall()
    have = [(i, t, tokens(t)) for i, t in existing]

    keep, dupes = [], []
    for section, num, title in rows:
        tk = tokens(title)
        hit = None
        for _id, etitle, etk in have:
            if jaccard(tk, etk) >= 0.55:
                hit = (_id, etitle)
                break
        if hit:
            dupes.append((num, title, hit))
        else:
            keep.append((section, num, title))

    print(f"catalog {len(rows)} · existing {len(existing)} · keep {len(keep)} · dupes {len(dupes)}")
    for num, title, (i, etitle) in dupes[:12]:
        print(f"  dup {num}: {title[:52]}  ==  {etitle[:52]}")

    if not apply:
        by_section = {}
        for section, _n, _t in keep:
            by_section[section] = by_section.get(section, 0) + 1
        for section, count in by_section.items():
            print(f"  {count:3d}  {section}")
        print("dry run — pass --apply to write")
        return

    now = time.time()
    written = 0
    with conn:
        for section, num, title in keep:
            body = (
                f"Brainstorm sweep 2026-11-07, item {num} — {section}.\n\n"
                "Filed in bulk from the product brainstorm; unscored (impact and "
                "effort are deliberately NULL) and not yet triaged. The full text "
                "of each idea is in the sweep that produced this list; this row is "
                "the handle for deciding on it."
            )
            if num in OVERLAPS:
                body += f"\n\nPossibly already covered by feature {OVERLAPS[num]} — merge or keep both deliberately."
            conn.execute(
                "INSERT INTO features (project_id, author_id, title, body, effort,"
                " status, elo_r, elo_rd, elo_vol, strategic_weight, impact,"
                " effort_score, created_at, updated_at, origin)"
                " VALUES (?,?,?,?,'M','draft',1500,350,0.06,1.0,NULL,NULL,?,?,'import')",
                (PROJECT_ID, AUTHOR_ID, title, body, now, now),
            )
            written += 1
    total = conn.execute(
        "SELECT count(*) FROM features WHERE project_id = ?", (PROJECT_ID,)
    ).fetchone()[0]
    print(f"wrote {written}; project now has {total} features")


if __name__ == "__main__":
    main()
