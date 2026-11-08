# Handoff — kindred Rust/Axum port

2026-11-07 (evening). `docs/ROADMAP.md` holds the P1 parity table, the cutover
record, and the archive criterion.

## 2026-11-07, later: search speaks a language, and it has OR

**What shipped.** `src/searchq.rs` — a total parser for a boolean query grammar (precedence
`NOT` > `AND` > `OR`, juxtaposition is AND, `|`/`OR`, `&`/`AND`, `-`/`!`/`NOT`, parentheses,
field groups, trailing-`*` prefixes) that compiles itself to SQL. `src/search_db.rs` — the
snapshot it queries: its own 505 MB SQLite file, never `ATTACH`ed to the mirror, holding
`works`, `tags` and an FTS5 index, built by `kindred-rs build-search` in 169 s. The search
handler builds cards from one bulk read instead of 50 round trips; the page renders the
field rail and the `understood` reading of the query server-side, so the no-JS path gets
them too.

**The correction that shaped it.** The first draft refused OR, on the argument that AO3 has
none. AO3 does have `|` and parentheses — the user said so, and it is true. So the language
has them, with the one honest consequence documented rather than hidden: bm25 is a property
of a single `MATCH` expression, so when text sits inside an OR the query cannot be ranked by
relevance. Those pages are ordered by kudos and the payload says
`"ranking":"popularity"` with a `ranking_note`, printed above the results.

**Measured.**

```
cargo test --offline                 81 passed, 0 failed
gate http://127.0.0.1:8030           121 passed, 0 failed, 2 skipped
gate https://kindred.polarisocial.xyz 121 passed, 1 failed, 2 skipped   <- load-test RSS
```

The one failure was real and is fixed: the first deployment measured **RSS 486 MB against a
400 MB budget** after the load test, because every concurrent search request opened the
505 MB snapshot with SQLite's default page cache. With `cache_size = -4096`, `mmap_size = 0`,
`query_only = 1` and the health check caching the snapshot's `meta` for a minute, the same
load test measures **254 MB, p50 6 ms, p95 115 ms, 120×200, 0×429**. Latency of the
language itself: `coffee` 556 hits in 4 ms, `coffee freeform:"slow burn"` 99 in 5 ms,
`(slow burn | fluff) words:>50000` 10 349 in 115 ms, `fandom:("harry potter" | "naruto")
-kudos:<100` 27 in 214 ms.

**Wired, not just tested.** `kindred-ingest.service` now runs `build-search` as its
`ExecStartPost`, so the snapshot is rebuilt by the job that changed the mirror; the server
opens the snapshot per request and `build-search` replaces it by rename, so no reload
protocol was needed. 14 gate checks assert the language against the live corpus — including
that an OR widens the set, that `(A | B) -B` equals `A -B`, and that OR-with-text reports
`ranking: popularity`.

**Deliberate refusals.** `sort=comments` and `sort=posted` name the missing column instead
of quietly returning kudos order. `crossover:` names the missing flag and points at the
fandom group that expresses the same question. No stemming: the snapshot's tokeniser is
`unicode61`, and adding `porter` would fold `loving` into `love` at the cost of exact
phrases — a measurable trade nobody has asked for yet.

## 2026-11-07, late: the ingest is kindred's

kindling is **archived** (`/personal/documents/code/_archive/kindling-2026-11-07/`,
`RESTORE.md` included), its user unit stopped and disabled, and its `8012` nginx vhost
(`gravity-prod2`) removed. **Nothing else moved:** `gravity.polarisocial.xyz` is served by
the `gravity` vhost on `8007` → `127.0.0.1:8015` and still answers 200 (checked after the
removal), and grep finds no other config naming `8012`.

The mirror now has exactly one writer, and it is this repo:

| piece | proof |
| --- | --- |
| `kindred-ingest` (separate binary, `--features ingest`) | `strings kindred-rs \| grep -c rustls` → **0** |
| parser against the AO3 grammar | `cargo test --features ingest` → **58 passed, 0 failed** |
| the nightly refresh records refusals | `--refresh-incomplete 3` → `418 I'm a teapot` ×3, `0 applied`, mirror mtime unchanged |
| the server notices a changed mirror | copy of the DB, one `UPDATE`, `reloads=1`, `last_ms 999`, page title changed, no restart |
| the gate knows all of it | `107 passed, 0 failed, 2 skipped` on `127.0.0.1:8030` |

Two bugs were found by that proof and are fixed in the same commit: the watcher must hold
**one** connection for `PRAGMA data_version` to mean anything, and the index cache
fingerprint had to include `max(last_updated)` or a refresh-only harvest was invisible.

Still open from the live-mirror programme: **I8** (the load test and the backup drill do
not yet name the mirror version each response came from).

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

## 2026-11-07 — W1–W7 session (algorithms, evaluation, and one honest refusal)

State: **cut over, archived, and now measured**. Twelve commits on top of the archive.

| W | what shipped | the number that proves it |
| --- | --- | --- |
| W1 | opposition only within a tag kind; every repel row states its kind; `verdict_of` has six unit tests | gate asserts `same kind (freeforms)` and `Different kind of tag`; BTS-vs-Batman is now "a different shelf" |
| W2 | NPMI, G², Dirichlet-shrunk lift, `under-powered` when expected < 5 | slow burn × slow romance keeps `lift 5.69× · NPMI 0.33`; a 1-together pair reads `0.02× → shrunken 0.84×` |
| W3 | eight named algorithms, `?algo=`, `&w.` overrides, pool cache, spec v2 | first algorithm 403 ms, every later one **3–4 ms**; `parity ok: 50 pools, 48 algorithm cases, spec version 2` |
| W4 | `/disagree`, and `kindred promote` refusing on a sample | 5 readers → `difference -0.0400  95% CI [-0.1200, +0.0000]`, exit 1 |
| W5 | `kindred eval --dump-users`, paired bootstrap, runs as files, `/eval` lists them | interval printed, NO VERDICT below 30 readers, `/eval` shows `run-… · canon vs full` |
| W6 | Glicko-2 ported and pinned to Glickman's example — **writes refused** | parity `max |dmu| 85.007178 · max |dphi| 49.138744`, and one comparison cannot reach `phi 222.57` (floor 247.19) |
| W7 | backup drill, load test, pool property tests | drill hashes match; load `p50 8 ms / p95 324 ms / p99 438 ms`, 200×200; 40 random profiles keep the pool contract |

Next highest-value row: **W6's `--reset` re-rate** (see DECISIONS.md) — it is the only
path to the nine writer pages that does not require emulating a bug, and it needs a
product decision because it changes 15 displayed ratings.

## 2026-11-07 (later) — R10–R18 closed or corrected

| item | outcome | the proving number |
| --- | --- | --- |
| R10 | already shipped, my "absent" was wrong | `GET /api/v1/mirror/status` → `"age_days"`; gate asserts it |
| R11 | **built** — weak ETag inside the compression layer, 304 on revalidation | `W/"ee8d5b17fe27430d"` → `304/0` on `/recommend`; `/about` and `/` too |
| R11b | **built** — `page_meta()` strips `took_ms`/`pool_cached` from the SSR boot | two requests for one URL were 358,729 bytes each and differed in exactly one field; after the strip the validator is stable |
| R12 | already shipped | `x-kindred-mirror-version` present on health and pages |
| R13 | already shipped — but site-wide, which conflicts with R2 | `web/index.html` line 7 |
| R14 | already shipped | `downloadCsv()` in `Results.svelte` |
| R15 | **built** — movement since the last weight change | badge in the shipped bundle; gate asserts the string |
| R16 | **built** — coverage sentence from `meta.pool` | `considered N candidate works — X sharing a seed tag, …` |
| R17 | already shipped | `Retry-After: 5` on every 503 |
| R18 | **built** — health reports the warm-up's own result | `self_test {seed, items, took_ms: 17594, ok: true}` |

Gate after: **104 passed, 0 failed, 2 skipped** on both `http://127.0.0.1:8031` and
`https://kindred.polarisocial.xyz`.
`cargo test --offline` 50 passed; `node scripts/parity.mjs` → `50 pools, 48 algorithm
cases, spec version 2`.

The lesson that cost an hour is in DECISIONS.md: **a zero grep is not an absence** —
`grep "Retry-After"` misses `header::RETRY_AFTER`, `grep "noindex" src/` misses
`web/index.html`, and a route named `mirror/status` is not the `mirror/age` the
brainstorm asked for.

### Two more bugs, both mine, both in the tooling

- The gate's new R11 branch used `echo "$pub" | grep -q …` under `set -o pipefail`.
  `grep -q` exits at the first match, `echo` takes SIGPIPE, the pipeline returns 141, and
  a **successful** match reads as failure — it reported "neither a validator nor the
  estate chrome" on a page carrying both. Fixed by writing to a temp file.
- The load test counted `429` as a failure. `/api/v1/recommend` allows 120/hour and my
  repeated gate runs exhausted it, so the "load failure" was the rate limiter working.
  429s are now reported and excluded; other non-2xx still fail the run. Measured after
  the fix: `p50 4 ms, p95 204 ms, p99 292 ms, max 351 ms, 106×200, 14×429, 0 other
  non-2xx, RSS 223 MB` → LOAD PASS.

## Next — the mirror is live (SPEC §6c, ROADMAP I1–I8)

**The measurement that reframed it**, taken 2026-11-07 before any code was written:

```
ls -lh ~/kindling-data/ao3_metadata.db      → 1.9G, mtime Nov 7 12:45 (today)
sudo lsof ~/kindling-data/ao3_metadata.db   → python 2357984 3ur (kindling, read-write)
                                               kindred-rs 2374580 3rr (read-only)
crontab -l | grep -i kindl                  → (nothing)
```

The corpus has always been live — `kindling` (Python/Flask, `kindling.service`, :8082)
writes it. `kindred-rs` was the frozen half: `Index::load` once at startup, `Corpus` pool
opened once per process, nothing that notices a new row. So the work, in order:

1. **I2 reload** — rebuild the `Index` *and* reopen the `Corpus` pool (a POSIX rename does
   not move an open descriptor), swap both behind one `Arc`. This is worth more than any
   harvesting code.
2. **I3 stable version** — trigger on a version (`max(updated_at)` + count) that repeats
   across two reads, so a mid-harvest WAL is never read as a state.
3. **I4 budget** — log `reload_ms`; a reload builds 48 MB of index + 10 MB of head on a
   host that swaps, so it is rate-limited and never blocks a request.
4. **I5 freshness** — `stale: true` + `age_days` in `/api/v1/mirror/status`; the field
   exists, the condition does not.
5. **I6 the actual harvest gap** — nothing schedules kindling; `api.py` says it itself
   ("the cron is a mirror endpoint nobody checks"). May be one scheduler line.

I1 (who owns the write) and the shared-component extraction (docs/SHARED-COMPONENTS.md)
are owner decisions and are written up rather than started.

## 2026-11-08, early: readiness, the boot scan, and a gate that measured the host

The item was findability (R2 + R13). It is done — per-page robots, canonical, OG/Twitter,
a sitemap, CORS — but the afternoon went into three things the work exposed.

**1. `X-Kindred-Mirror-Version` was silently absent.** The version string is the mirror's
newest work date, and AO3 spells that `26 Jun 2026`. A space is not a legal header value,
so `HeaderValue::from_str` failed and the insert was skipped with no log line. The gate
said `FAIL no x-kindred-mirror-version` and looked like a middleware problem. Versions are
ISO now (`2026-06-26@116433`), the failure logs instead of vanishing, and a cached index is
re-spelled on load rather than rebuilt for a string.

**2. A restart could leave the site 503 for fifteen minutes.** Two causes, both measured:

- `health` reported `ok:false` until a recommendation had been *built*, so "the corpus is
  loaded and answerable" read as "down". Now `ok` = index loaded, `warm` = a pool exists.
- `Index::load` validated its cache by scanning `works` for `COUNT(*)`, `MAX(id)` and
  `MAX(last_updated)`. On a busy host that scan did not finish in 40 minutes. It is now a
  `stat` stamp (`dev:ino:size:mtime:ctime` of the mirror and its WAL): the index loads in
  the same second, and the log says so (`fingerprint scan skipped`).

**3. The gate was measuring the host, not the site.** Three fixes, each one a false
failure removed rather than a check weakened:

- `python3 - "$BASE" <<'PY'` reads the *script* from stdin, so the `sys.stdin.read()` that
  was supposed to receive the sitemap always got nothing — the reason `sitemap.xml failed
  (parse-failed no element found: line 1, column 0)` appeared gate after gate. The document
  goes in a temp file now.
- The R8 drill counted six assertions from one un-warmed work page: a cold pool build on
  this host is minutes. It warms once with a 600 s timeout, then asserts the budget.
- The R2 work-page checks picked a fresh work id from search (cold) instead of the page the
  rest of the script already fetched (warm), and the header probe had no retry, so a single
  socket miss reported three missing headers.

A fresh eval run is also opt-in now (`KINDRED_GATE_EVAL=1`): it loads the whole index in a
second process, took >10 minutes here, and is a measurement rather than a regression check.
The gate still asserts that the recorded run is listed.

```
$ curl -s -D - -o /dev/null http://127.0.0.1:8030/api/v1/health | grep -i mirror-version
x-kindred-mirror-version: 2026-06-26@116433
$ ./target/release/kindred-rs build-sitemap --out /home/alvaro/kindred-rs-web/sitemap.xml
sitemap: 8 urls under https://kindred.polarisocial.xyz, written to ...   (0.67 s, was 4 m 29 s)
$ fsck of the sitemap: urls=8 bad=0 fail=0
```

Still open from this session: the cold work-page render. `30788489` answers in
milliseconds once its pool is cached and has been measured at over 240 s cold on a loaded
disk; the precomputed tag graph (P2) is the fix, and this host is why it matters.
