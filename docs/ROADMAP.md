# Kindred Rust port — roadmap

Updated 2026-11-07. Idea ids refer to the 273-row brainstorm supplied with the
port request and to `~/secondbrain/10-Projects/kindred/BRAINSTORM-2026-11-07-rust-port.md`.

Status values: **built**, **partial**, **open**, **blocked** (with the blocker).

## P0 — vertical slice (this milestone)

| Item | Status | Evidence |
|---|---|---|
| Axum binary, one crate, `Recommender` seam | built | `cargo test` 25 tests |
| Read-only corpus, pooled connections, query_only | built | `src/corpus.rs`; only module that opens SQLite |
| Index loaded at startup (works, df, tag names, fandoms) | built | `Index::load`; readiness gate |
| `/api/v1/health` 503 until ready (#1) | built | gate: `index_loaded:true` |
| Typed config + cross-field validation (#2, #3) | built | `tests/config_test.rs` (6 cases) |
| Versioned API (#11) | built | `/api/v1/*` |
| JSON errors with codes (#178) | built | `src/error.rs` |
| `X-Kindred-Mirror-Version` (#7) | built | middleware + gate |
| CSP, nosniff, frame denial (#17, #83, #84) | built | middleware + gate |
| Compression (#5) | built | `CompressionLayer` |
| Request id + structured JSON logs (#23, #26) | built | `trace_request` |
| Rate limit counts successes only | built | `RateLimiter::record` after 2xx |
| Recommend: 7 signals, normalised, MMR 0.75, evidence | built | `tests/engine_test.rs` |
| `meta.degraded` names embedding/als/collab | built | engine test asserts |
| Rerank as a shared spec (#31) | built | `rerank.spec.json` + both interpreters |
| Rust↔browser parity over generated pools (#32) | built | `tests/rerank_parity.rs` + `web/scripts/parity.mjs` (50 pools) |
| AO3 blurb anatomy, header, tags.commas, dl.stats | built | `WorkBlurb.svelte`, `pages.rs` SSR, gate class checks |
| Server-rendered first paint + noscript content (#61) | built | `pages.rs` injects SSR list |
| Client filters: rating, warnings, words, completion, language (#66–72) | built | `FilterBar.svelte`, `filters.js` |
| Tune panel, presets, localStorage, share URL (#100, #103, #132, #40) | built | `TunePanel.svelte`, `tune.js` |
| "Why this?" evidence (#39) | built | `Evidence.svelte` |
| Copy URLs, CSV export (#99, #34) | built | Results toolbar |
| Show 20 more (#59) | built | Results |
| Dark mode, focus styles, skip link, reduced motion (#57, #209–213) | built | `kindred.css` |
| Loading skeleton (#42) | built | `Results.svelte`, `Work.svelte` |
| robots.txt, noindex (#27, #28) | built | `pages.rs`, `index.html` |
| Deployed beside production on 8030/8031 | built | unit enabled, gate 32/32; cutover pending |

Not in P0 and stated in `/about`: embeddings, ALS, summary search, accounts,
ingest, arena.

## P1 — parity with the Go web surface

| Item | Status | Notes |
|---|---|---|
| `/neighbours` (tag similarity page) | open | API `related` exists on the tag page; page needs its own route |
| `/underrated`, `/surprise`, `/path/{id}` | open | corpus-query modes to port |
| Author pages (`/author/{name}`, `/authors/similar`) | open | needs `work_authors`; the 24-rarest-tags bug (#author) must be fixed in the same port |
| Feeds: `/feed/tags/{id}.xml`, `/feed/seed/...` | open | RSS is cheap; keep the 301 from `/feed/tag/` |
| `/arena`, `/leaderboard`, `/my-ranking`, `/rank/{id}` | open | needs the state DB (votes); blocked on deciding whether votes move with the port |
| `/algo` A/B and interleaving | open | duplicates the arena's vote store |
| `/eval`, `/mirror` operator pages | open | read `eval_runs`/`embed_runs` from the state DB |
| `/media/{media}/fandoms` | blocked by DATA | needs the harvest catalogue (`harvest-catalog.json`); load at startup, 10 MB |
| `/crawl` queue page + autocrawl | blocked by SCOPE | the port is read-only; the crawler stays a separate process |
| Calibration block on results (#42 idea, Go #42) | open | `eval_positions` in the state DB |
| Taste import/export (`/api/v1/taste`) | blocked by DATA | 11 marked works from 8 owners — a vector over that is noise |
| ETag / 304 on recommend (#10) | open | hash (mirror, seed, tune, n) |
| Mirror age endpoint (#16) | built | `/api/v1/mirror/status` exposes `max_updated` |
| Prometheus `/metrics` (#172) | open | counters already in the trace middleware |
| Redis limiter backend (#33) | blocked by SCOPE | one process, one host |
| Route-parity table (every Go page → Rust page or a recorded refusal) | open | the P1 exit criterion |
| Cut the tunnel from 8009→8019 to 8031→8030; archive the Go tree | open | only after the table is complete and the gate is green |

## P2 — quality and measurement

| Item | Status |
|---|---|
| `kindred eval` port (per-reader dump, paired bootstrap) | open — must keep `--dump-users` and NO VERDICT |
| Precomputed tag graph in the mirror (#8) | blocked by DATA — `cooccurrence_edges` already exists; rebuilding needs the offline build job |
| Embedding signal (#9) | blocked by MODEL — no GPU, no embedding table in the mirror; 634k tag vectors live in the Go state DB only |
| Property tests for engine pool invariants | partial — determinism/seed-exclusion covered |
| Load test (#245) | open |
| Backup/restore of state DB | open |

## P3 — deliberately not ported

Accounts (#220), AO3 OAuth (#221), scraping queues (#222–224), mirror hosting
(#225), email (#233), mobile apps (#239), Kubernetes (#241), in-browser reader
(#260), blockchain proofs (#270). Each is a separate product or a legal risk,
not a missing feature.

## Measured on thinkcentre (2026-11-07)

| what | value |
|---|---|
| binary | 4.9 MB |
| index cache | 49 MB, keyed on corpus size + work count + max id |
| cold rebuild | 235 s, 280 MB peak |
| restart from cache | 1.56 s, 147 MB |
| RSS while serving | 156–216 MB |
| recommend warm | 0.28–0.60 s |
| recommend after page-cache eviction | 40–60 s (host has 7 GB of swap in use) |
| mirror | 116,433 works / 650,003 tags / 180,697 interactions |

The cold number is why the readiness flag exists and why the precomputed-tag-graph
item (#8) is P2 rather than optional on this host.

## The port's own traps (learned while building P0)

- **No `ORDER BY kudos` over `works` at request time.** There is no index on
  `kudos`; the sort reads the whole table. The fix is the in-memory index, and
  it is why startup pays a scan once.
- **`work_tags` is ~4M rows and `GROUP BY tag_id` takes ~20 s cold.** Only at
  startup, behind the readiness probe, never per request.
- **`cooccurrence_edges` cannot be counted in full** (a `COUNT(*)` did not finish
  in 120 s). Query it per `tag_a_id` through `idx_cooccurrence_a`.
- **The corpus path is a symlink into `/mnt/disk-important` with a 750 mode.**
  The Go unit's user cannot read it after the target moved; the port runs as the
  owner until the ACL is fixed.
- **A 600 MB `-wal` sat beside the mirror.** The first read-only connection after
  it appears pays a 45–60 s wal-index rebuild. Keep the WAL checkpointed, or the
  first request after every restart eats it.
- **`grep -q` inside a pipeline is a broken gate once the body exceeds 64 KB.**
  grep exits at the first match, the writer gets SIGPIPE, and `pipefail` turns a
  successful match into exit 141. `gate.sh` matches with `case` instead.

## Archive criterion (for the Go implementation)

Only when ALL hold:

1. The P1 route-parity table has no unexplained blanks.
2. `scripts/gate.sh` green against the tunnel's public hostname.
3. One week of production traffic with no 5xx from the port.
4. The state DB's arena/eval data has a migration decision recorded (move it,
   or freeze it with a note on `/about`).

Then: stop `kindred.service`, point the tunnel at 8030, move
`~/code-local/go/kindred` to `~/code-local/archive/kindred-go-2026-11-07/`,
and keep this roadmap's "archive" section as the record.
