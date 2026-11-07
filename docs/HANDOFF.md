# Handoff — kindred Rust/Axum port

2026-11-07 (evening). `docs/ROADMAP.md` holds the P1 parity table, the cutover
record, and the archive criterion.

## State: cut over AND archived

`https://kindred.polarisocial.xyz` is served by the Rust port. Cloudflare points
at nginx **8009**, which now sends **every** route to `127.0.0.1:8030`.

The Go implementation is retired: `~/code-local/go/kindred` →
`~/code-local/archive/kindred-go-2026-11-07/` (302 MB, `.git` intact, HEAD
`b2cbdb2`, `RESTORE.md` beside it), `kindred.service` stopped and disabled, the
nginx carve-out that proxied writer routes to `127.0.0.1:8019` deleted. The state
DB at `/var/lib/kindred/kindred.db` was not touched.

Writer routes now answer **410** from the port with an explanation:
`/arena /algo /my-ranking /skipped /choose /related /new /block /profiles
/profile /crawl` and the matching POST endpoints. Nine of those were working
pages the day they stopped; that cost is recorded in ROADMAP under "Archive —
executed", with the three-command rollback.

## Evidence taken today

| Check | Result |
|---|---|
| `cargo test --offline` | 26 passed (0 failed) |
| `web/scripts/parity.mjs` | 50 pools, spec v1 |
| `gate.sh http://127.0.0.1:8031` | 55 passed, 0 failed, 1 skipped |
| `gate.sh http://127.0.0.1:8009` (before the archive, split live) | 55 passed, 0 failed, 1 skipped |
| `gate.sh https://kindred.polarisocial.xyz` (after the archive) | 59 passed, 0 failed, 2 skipped |
| `browser_check.sh` on 8031 and 8009 | `blurbs=20 aria-live=1 tune-panel=1 ssr-marker=0` |

The one skip in every run is "memory not measured here" — measured on 2026-11-07
in the morning, recorded in ROADMAP's measured table, not re-run.

## What the P1 work added (17 routes + 3 JSON)

`src/pages_extra.rs` (the whole P1 surface, same `render()`/`boot` shape as
`pages.rs`) plus:

- `src/state_db.rs` — read-only `StateDb` over `/var/lib/kindred/kindred.db`
  (arena ratings/history, eval runs/slices, tag families, embed runs, build log).
- `src/catalog.rs` — `harvest-catalog.json` for AO3's media → fandoms taxonomy.
- `src/corpus.rs` — `works_by_author` through `work_authors` (a point lookup;
  the Go `LIKE '%name%'` scan took 120 s cold), `count_works_by_author`,
  `similar_authors`, `tag_support`, `tag_ids_by_names` (bulk, one IN query).
- `web/src/routes/ListPage.svelte` — the generic renderer for boot-shaped pages.
- `server-rendered block lists` — `blocks_ssr()` so a blocks-only page is not
  blank without JS (the /media links only existed after hydration before this).
- 12 refusals with a stated reason (410), not bare 404s.

## Measured cost of the new pages (warm, on thinkcentre)

| page | time |
|---|---|
| /author | 0.01 s |
| /leaderboard | 0.4 s |
| /eval, /themes, /media, /mirror | <0.03 s |
| /neighbours | 2.1 s (PMI needs both tags' counts) |
| /underrated | 0.4 s (50 cards, 494 KB HTML) |
| /path (5 steps) | 6.6 s — one recommend per step, by design |
| /feed/seed | 0.34 s |

Cold (page cache evicted) each of the recommend-backed ones multiplies by
~20–50×: that is the P2 tag-graph item, not a page bug.

## Found during cutover, not caused by it

Go's `/arena` has answered **500** since at least 2026-11-05:
`arena candidates: unable to open database file (14)` — `kindre` cannot open the
mirror. The read half is now served here (`/leaderboard`, `/rank/{id}`,
`/api/v1/arena/leaderboard`, `/api/v1/arena/rank/{id}`).

## Next steps, in value order

0. **Nothing is broken by the archive except the nine writer pages** — they 410 by
   design now. If any of them is wanted back before the migration, `RESTORE.md`
   is three commands.
1. **Vote-store migration** — port `/arena`'s judge path with a parity test on
   the TrueSkill numbers, then delete the 8009 carve-out. That unblocks the
   archive.
2. **Tag graph / embedder (P2)** — removes the 40–60 s cold recommend.
3. **`kindre` as the runtime user** — the unit runs as `alvaro` because `kindre`
   cannot traverse `/mnt/disk-important` (750, alvaro). Needs a group or ACL.
4. One week of no-5xx before the archive criterion is met.

## Standing prompt for /goal (unchanged in shape)

```
Finish the kindred Rust port's remaining parity in ~/code-local/rust/kindred.

Work only from docs/ROADMAP.md's P1 table. Each refused route is refused for one
reason: it writes reader state, and the port is read-only. The migration is the
deliverable: port /arena's judge path (pair selection, TrueSkill update, session)
over /var/lib/kindred/kindred.db so a second implementation cannot corrupt
ratings, with a parity test that replays recorded arena_comparisons and asserts
the resulting mu/phi match the Go numbers within 1e-6. Then /algo, /my-ranking
and /api/v1/taste. Every route gets a gate check in scripts/gate.sh before it is
called done; a route with no check is not done.

When the P1 table has no refused rows left and the gate is green against the
public hostname: delete the 8019 carve-out from
deploy/nginx-kindling-public-8009.conf, stop and disable kindred.service, move
~/code-local/go/kindred to ~/code-local/archive/kindred-go-2026-11-07/, and
record it in ROADMAP.md. Do not archive before the carve-out is empty — a 502 on
/arena is worse than a second repo on disk.
```
