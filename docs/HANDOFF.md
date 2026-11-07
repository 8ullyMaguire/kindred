# Handoff — kindred Rust/Axum port

2026-11-07. Read `docs/ROADMAP.md` for the P1 parity table.

## What shipped and is verified on thinkcentre

- `~/code-local/rust/kindred` (this repo, 3 commits) — Rust/Axum binary + Svelte 5 app.
- Deployed BESIDE production: app `127.0.0.1:8030`, nginx `8031`, systemd unit
  `kindred-rs.service` (enabled). Production Go on `8019` / tunnel `8009` was not
  touched; the gate asserts it is still healthy.
- Gate green twice in a row: `scripts/gate.sh` — **32 checks**: health/index,
  version + CSP + nosniff headers, 9 API routes incl. 400/404 cases, recommend
  shape (evidence on every item, seed excluded, `degraded` names embedding/als),
  five pages, AO3 markup (`li.work.blurb`, `ul.tags.commas`, `dl.stats`,
  `noopener`), 404 page, production 8019 still up.
- Tests: **25** (`cargo test`) + **50** browser/Rust parity pools
  (`web/scripts/parity.mjs`).

## Measured (thinkcentre, this mirror)

| what | value |
|---|---|
| binary | 4.9 MB (release, LTO, stripped) |
| index cache | 49 MB JSON, keyed on corpus size + work count + max id |
| first build (cold, 1.9 GB mirror) | 235 s, peak 280 MB |
| restart from cache | 1.56 s, 147 MB |
| RSS while serving | 156–216 MB |
| recommend, warm | 0.28–0.60 s |
| recommend, cold (page cache evicted) | 40–60 s |
| mirror | 116,433 works, 650,003 tags, 180,697 interactions |

The host has 15 GB RAM with ~7 GB of swap in use, so the mirror does not stay
resident. Warm is sub-second; the first request after eviction pays random I/O
(see `tags_for_works` in the phase log). Fixes, in order of value: precompute the
tag graph/embedder (P2), or give the box enough RAM to hold 2 GB of page cache.

## Not verified

- **Client hydration in a real browser.** The bundle builds clean, both assets
  serve 200 with immutable caching, and the `data-boot` payload parses (20
  items). The browser tool's daemon timed out on every navigation from this
  host, so no screenshot or console-error check exists yet. Add it as the first
  check of the P1 work: load `/recommend?…`, assert `li.work.blurb` count > 0
  AFTER hydration and zero console errors.

## What is NOT done (and therefore the cutover is not done)

1. **P1 routes** the Go app serves and this port does not: `/neighbours`,
   `/underrated`, `/surprise`, `/path/{id}`, `/author/{name}`,
   `/authors/similar`, feeds, `/arena`, `/leaderboard`, `/algo`, `/eval`,
   `/mirror`, `/crawl`, `/media/{media}/fandoms`, `/api/v1/taste`.
2. **Tunnel cutover** 8009→8019 becomes 8031→8030.
3. **Archive** of `~/code-local/go/kindred` — gated in ROADMAP.md on a complete
   parity table, a green public gate and one clean week.
4. Runtime user: the unit runs as `alvaro` because `kindre` cannot traverse
   `/mnt/disk-important` (750, owned by alvaro). A shared group or an ACL on the
   mirror is needed before handing the service to `kindre`.

## Standing prompt for /goal

```
Finish the kindred Rust port's P1 parity in ~/code-local/rust/kindred, then cut
thinkcentre over and archive the Go tree.

Work only from docs/ROADMAP.md's P1 table: implement each missing page
(/neighbours, /underrated, /surprise, /path/{id}, /author/{name},
/authors/similar, /feed/tags/{id}.xml, /feed/seed, /arena, /leaderboard,
/my-ranking, /rank/{id}, /algo, /eval, /mirror, /media/{media}/fandoms,
/api/v1/taste) in the same shape as the existing routes, or record a refusal with
the reason in the table. Every route gets a gate check in scripts/gate.sh before
it is called done; a route with no check is not done.

Constraints: no new runtime dependency; src/corpus.rs stays the only SQLite
owner; degraded signals stay named, never zeroed; AO3 markup grammar unchanged;
cargo test + web/scripts/parity.mjs must stay green.

When the table has no unexplained blanks and the gate is green against
8031: stop kindred.service, point the tunnel's 8009 route at 8031, run the gate
against the public hostname, then move ~/code-local/go/kindred to
~/code-local/archive/kindred-go-2026-11-07/ and record it in ROADMAP.md.
Do not archive before the public gate passes.
```
