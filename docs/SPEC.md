# Kindred (Rust port) — SPEC

Status: M0/P0 in progress. Written before P0 code, 2026-11-07.

## 1. Problem

Kindred is a read-only recommender and browser over a local AO3 metadata mirror
(112,937 works, 634k tags). The Go implementation works and is live, but its web
layer is 16.5k lines of hand-written HTML templates with a page registry that has
to be kept in sync by five lists, and the surrounding product has accreted
features whose data does not exist. This project replaces the serving tier with
a static Rust/Axum binary and a Svelte front end whose visual grammar is AO3's
own, so a reader who knows AO3 can use it without learning a new interface.

## 2. Goals

1. One static binary (no runtime, no Node, no Python) serving pages, JSON API and
   static assets from a read-only SQLite mirror.
2. Recommendations keep the measured behaviour of the Go engine: normalised
   weighted signals + MMR at lambda 0.75, evidence per item, skipped signals
   named in `meta.degraded`.
3. UI recognises AO3: same header nav order, same blurb anatomy
   (`li.work.blurb`, `h4.heading`, `ul.tags.commas`, `blockquote.userstuff.summary`,
   `dl.stats`), same serif-heading / `#900` link palette.
4. The re-rank is a declarative spec interpreted by both Rust and the browser,
   with generated fixtures proving the two agree.
5. Cold start is explicit: `/api/v1/health` is 503 until the index is loaded;
   no request path pays a corpus-wide aggregate.
6. Every failure is stated: typed error codes, empty states, `degraded` signals.

## 3. Non-goals (explicitly not shipping in P0)

- No ingest, crawl, harvest, or any write to the corpus. The web tier is
  read-only; the only writable state is an optional feedback table.
- No accounts, no login, no OAuth, no AO3 scraping on any request path.
- No embeddings/ALS/themes/seasons/shelf in P0. When absent they are named in
  `meta.degraded`; they are not silently scored zero.
- No arena/leaderboard/eval operator pages in P0 (P1).
- No publication of user-level dumps. Until the mirror is rebuilt with synthetic
  ids, the port publishes no user mapping at all.
- No SSR/Node runtime. Pages are an HTML shell with inlined boot JSON; Svelte
  hydrates it.

## 4. Constraints

- Corpus schema is fixed by the mirror (see `corpus.rs` doc comment); the port
  may not migrate it.
- Deploy host: thinkcentre. Bundle to `/home/alvaro/kindred-rs-web`, binary to
  `/usr/local/bin/kindred-rs`, listen `127.0.0.1:8030`, nginx `8031`.
  The production route (`kindred.polarisocial.xyz` → 8009 → 8019) is untouched
  until P1 exits.
- TMPDIR on the build host must be under `/` (the 4 GB `/tmp` tmpfs is too small
  for a release build).
- All times UTC. Dates in the mirror are AO3 display format (`07 Nov 2026`).

## 5. Interfaces

### Pages (HTML, `text/html`)

| path | content |
|---|---|
| `/` | search + seed form, corpus facts, example seeds |
| `/search?q=&page=` | works matching title/author/summary, filters, pagination |
| `/works/{id}` | AO3-style work page: blurb, tags by type, summary, stats, recommendations |
| `/tags/{id}` | tag description + works list + related tags |
| `/fandoms` | fandom index (shape-derived, cached) |
| `/about` | what this is, what is missing, data provenance |
| `/recommend?seed={kind}:{id}&tune=&n=` | scored pool + tune panel + filters |
| anything else | 404 page |

### JSON API (`/api/v1`, JSON errors)

| path | response |
|---|---|
| `GET /health` | 200 `{ok, mirror_version, uptime_s, index_loaded}` or 503 `{ok:false, reason}` |
| `GET /stats` | totals + signal availability |
| `GET /mirror/status` | version, build date (max `last_updated`), corpus bytes, counts |
| `GET /works/{id}` | work + tags by type + stats |
| `GET /works?ids=1,2,3` | compact works (max 100) |
| `GET /tags/{id}` | tag, support, related tags |
| `GET /tags?q=&limit=` | prefix search, 400 on empty query |
| `GET /fandoms?limit=` | fandom list with work counts |
| `GET /search?q=&limit=&offset=` | search results |
| `GET /recommend?seed=&n=&pool=&tune=` | items with evidence + meta |
| `POST /rerank` | `{pool, spec?, tune?}` → ordered items (stateless) |
| `GET /rerank/spec` | the declarative spec |

Error shape: `{"error":{"code":"INVALID_SEED","message":"…"}}` with HTTP 400/404/429/503.

## 6. Engine

- Pool = works sharing up to 12 rarest seed tags (capped) + up to 500 co-bookmarked
  works + up to 800 works carrying the seed's top neighbour tags. Deduplicated.
- Signals and weights in `tune.rs`; all values normalised to ~[0,1].
- MMR lambda 0.75, tag Jaccard, normalised scores.
- Evidence per item, contribution = raw × weight.
- `meta`: `{tune, weights, mirror, pool:{candidates, after_mmr}, degraded[], took_ms}`.

## 6a. Owner gravity — the admin taste prior

The site has one operator and a stated editorial position: every discovery surface
should lean toward that operator's taste, by an amount that is configurable and
visible, and the measurement surfaces must not lean at all.

**Who.** The owner is the AO3 handle `Leather_Release_9057` (13 works in the
mirror). The taste profile is the single row in the state DB's `profiles` table
(`name = leather_release_9057`), with its tag weights in `profile_tags_v2`.

**What.** A signal named `owner_taste`, scored per candidate as the evidence-
weighted mean of the owner profile's tag weights over the candidate's tags:

```
owner_taste(c) = Σ_{t ∈ tags(c)} w_t · e_t  /  Σ_{t ∈ tags(c)} e_t
```

where `w_t` is the profile weight and `e_t` its evidence (works behind that tag).
A tag with no evidence contributes weight 0, so a 1-work tag cannot outvote a
20-work tag. Candidates sharing no profile tag score 0 rather than being dropped —
gravity is a pull, not a filter.

**How much.** `gravity` g ∈ [0, 1] is the coefficient of `owner_taste` in the
active weight spec, i.e. the algorithm is `spec' = spec with owner_taste = g`.

- Configured by `KINDRED_GRAVITY` (default `0.12`), overridable per surface
  (`KINDRED_GRAVITY_WORKS`, `KINDRED_GRAVITY_HOME`, …), and per request
  (`&gravity=0.25`, `&gravity=0` to see the neutral ranking).
- **Capped at 0.30.** Above that the prior stops being a lean and starts being the
  ranking; the cap is enforced in config parsing, not in the UI.
- `g = 0` is a supported, tested configuration: the site must work as a neutral
  recommender.

**Where it applies.** Discovery surfaces only: `/recommend`, `/works/{id}`,
`/underrated`, `/surprise`, `/path`, `/feed/*`, `/neighbours` (as a tie-break
only), and the home feed.

**Where it must NOT apply.** `/eval`, `/rank/{id}`, `/leaderboard`, `/mirror`,
`/api/v1/arena/*`, and the arena's candidate pairing. These measure or report; a
prior inside them makes the site grade its own homework. They force `g = 0` even
when the environment sets one, and say so in `meta`.

**It must be legible, not implicit.** Every response from a surface where gravity
applies carries:

```json
"gravity": { "profile": "leather_release_9057", "weight": 0.12, "tags": 35,
             "evidence_works": 3, "applied": true }
```

- Profile missing or empty → `"applied": false, "reason": "no owner profile"`, and
  the ranking runs neutral. Never a silent zero, never a fabricated prior.
- The HTML surfaces say it in words where a reader will see it ("ranked with a
  lean toward the site owner's taste — turn it off"), because a prior that is
  invisible is a rigged recommendation presented as an objective one.

**Today's data is thin, and the spec says so.** The profile holds 35 tags from 3
works, all with `evidence = 0`, and eight of them are AO3 warning/category tags
(`f/m`, `multi`, `mature`, `rape/non-con`, …) that describe nearly everything.
That is a starting prior, not a taste model: it justifies a small default g, and
it makes "rebuild the owner profile from bookmarks" a prerequisite for raising it.

**Interaction with reader feedback (later).** Owner gravity is the prior for
anonymous readers. A reader with their own profile gets their own gravity instead;
the two never multiply. One profile shapes a ranking, never two.

## 7. Success criteria (measurable)

1. `cargo test --offline` green, including: rerank determinism/membership property
   tests, rerank Rust↔TS parity over generated pools, engine excludes the seed,
   config rejects `max_results > pool_cap`, only `corpus.rs` opens SQLite.
2. `cargo build --release` on thinkcentre; binary < 15 MB.
3. Live: `/api/v1/health` 200 with `index_loaded:true`; `/api/v1/recommend?seed=ao3_work:17249318`
   returns ≥10 items, non-empty evidence, `took_ms` < 2000 on the real corpus.
4. Pages render with zero console errors and the AO3 classes present (asserted by
   a DOM check in the deploy gate).
5. Memory RSS < 256 MB after the index loads.
6. `KINDRED_GRAVITY=0` and `KINDRED_GRAVITY=0.3` both serve, both name the value in
   `meta.gravity`, and `/eval` reports `applied:false` in both cases.
7. The archived Go route is not part of the production path; the port owns 8009.

## 8. Rejected alternatives

See `BRAINSTORM-2026-11-07-rust-port.md` §7 in
`~/secondbrain/10-Projects/kindred/`. Summary: Python (footprint), SvelteKit SSR
(Node runtime), parquet mirror (no pipeline), Redis limiter (one host), big-bang
cutover (loses baseline).
