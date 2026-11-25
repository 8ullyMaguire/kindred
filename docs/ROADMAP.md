# Kindred Rust port — roadmap

Updated 2026-11-08.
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

Status values: **built** (route + gate check), **read-only** (serves the Go
build's state without writing it), **refused** (410 with an explanation, and why
below), **n/a**.

| Route | Status | Notes |
|---|---|---|
| `/neighbours` | built | co-occurrence + PMI; the tag's own count gives PMI a denominator |
| `/underrated` | built | kudos per 1k hits, min-hits floor; the rule is printed on the page |
| `/surprise` | built | random well-tagged work; `?go=1` redirects to /recommend |
| `/path/{id}` | built | follows the top recommendation, skipping visited works |
| `/author` | built | `work_authors` point lookup (the Go LIKE scan took 120 s cold) |
| `/authors/similar` | built | co-authorship, one indexed join; JSON + page block |
| `/feed/tags/{id}.xml` | built | RSS 2.0 of the tag's works |
| `/feed/seed` | built | RSS of a seed's recommendations |
| `/media`, `/media/{media}/fandoms` | built | harvest catalogue, one bulk name→id lookup |
| `/themes`, `/themes/{id}` | read-only | tag families from the state DB |
| `/leaderboard` | read-only | ordered by `mu − phi`, not `mu` |
| `/rank/{id}` | read-only | rating + history |
| `/eval` | read-only | runs, metrics, mode; the numbers are the Go build's |
| `/mirror` | read-only | mirror facts + embed runs + build log |
| `/api/v1/arena/leaderboard`, `/api/v1/arena/rank/{id}` | read-only | JSON mirrors of the two pages |
| `/arena`, `/arena/judge` | refused | needs a WRITE path into `arena_ratings` (TrueSkill) and a reader cookie; the port is read-only so the two implementations cannot fight over the same ratings |
| `/arena/vote` | **built** | the owner chose to collect real votes instead of treating a calibre export as preference pairs. Two works, three buttons, one appended JSONL row in `~/.cache/kindred-rs/arena-votes.jsonl`; the server never writes the state DB, so the read-only promise survives. Gate arms: two distinct works served, a POST records exactly one row and redirects, an unknown verdict and a self-comparison are named 400s (the arm removes the row it wrote). Ratings still come from `arena_replay`, which already reads judged comparisons, so the floor of 30 now has a way to be met by readers rather than by a script |
| `/algo`, `/algo/judge`, `/algo/explain` | refused | same: `algo_choices`/`algo_impressions` writes |
| `/my-ranking` | refused | per-reader ranking needs the arena session write path |
| `/api/v1/taste` | refused | taste profiles are per-reader writes (`profile_tags`) |
| `/skipped`, `/choose`, `/related`, `/new`, `/block`, `/profiles`, `/profile` | refused | all write reader state |
| `/crawl` | refused | the crawler is a separate process by design; the port never fetches the network |
| Route-parity table (every Go path → Rust or a stated refusal) | done | this table, plus `scripts/gate.sh` asserting each |
| Cut over: public 8009 now serves the port | done 2026-11-07 | nginx split; see "Cutover" below |
| Archive the Go tree | **done 2026-11-07** | moved to `~/code-local/archive/kindred-go-2026-11-07/`, service stopped and disabled, nginx split deleted, public gate 59/0/2. See "Archive — executed" |

### Why the refusals are refusals, not omissions

Every refused page writes reader state. The port reads the mirror and the state
DB read-only, which is what lets it run beside the Go service without locks.
Porting the write half means deciding who owns `arena_ratings` — and a second
writer is how two implementations silently diverge. The honest options are (a)
one writer, one reader (this port), or (b) a migration that moves the vote store
and retires the Go writer. (b) is a project, not a page.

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

**#8, built (2026-11-09).** The pool now answers entirely from the search snapshot. `build-search` carries what the pool
needs — `tag_id` on every tag row, the display forms (`updated`, `chapters_text`) so a work page
reads faithfully, and the 180k-row bookmark graph for collaborator candidates — and the engine
asks the snapshot for the tag pool, the neighbour pool, collaborator works, and summaries, with
per-query fallback to the mirror. A 12 MB per-tag neighbour sidecar (`build-tag-graph`,
25,799 tags, top 64) replaces 7.75M edge-row reads, and `tags_for_works` / `works_by_ids` /
`summaries` sort their ids before the IN-list.

Measured, caches dropped (`echo 3 > /proc/sys/vm/drop_caches`) before each run:

| state | cold `/recommend` |
| --- | --- |
| session start | 217 s |
| snapshot for the first pool only | 125 s |
| + neighbour graph, sorted id walks | 103 s (repeat run 171 s — variance is I/O) |
| **+ snapshot pools, collab and summaries** | **11.3 s** (work page 9.8 s) |

Warm the same pool builds in **284 ms**. The pool's composition did not change across these
steps (tag 558 / neighbour 600 / collab 78 / scored 1200 on seed 10057010) — only where the
rows came from. `KINDRED_PHASES=1` prints `seed_tags=.. pool_built=..` so nothing here needs
re-guessing.

## Traps found in the tooling itself (2026-11-07, later)

- **`echo "$x" | grep -q …` under `set -o pipefail` reports success as failure.** `grep -q`
  exits at the first match, `echo` takes `SIGPIPE`, and the pipeline's status becomes 141 —
  so a *successful* match reads as "not found" for any body bigger than the pipe buffer.
  This produced a gate failure ("public HTML has neither a validator nor the estate chrome")
  on a page that had both. Fixed by writing to a temp file and grepping the file. Any
  `-q` grep in a `pipefail` script has this shape, and it fails *silently* in the safe-looking
  direction only when the input is large — which is why it passed review for so long.
- **A load test that counts 429s as failures measures the rate limiter.** `/api/v1/recommend`
  allows 120/hour per client, and repeated gate runs exhaust that from one address. The
  load test now separates `429` (limiter engaged, excluded, reported) from other non-2xx
  (real failures), because counting them together answered a question nobody asked.
- **`urllib` raises on 4xx**, so an uncaught `HTTPError` turned every 429 into "code 0,
  connection failed" — the same conflation one layer down.
- **Two gate runs at once share `/tmp/gate-body`.** The first `p1` failure I chased
  (`/rank` marker missing) was almost certainly that collision plus a 14-load host: the
  page returns the marker 3/3 when asked directly. The helper now keeps the failing body
  at `/tmp/gate-fail-<path>.html` with its byte count, so the next occurrence is diagnosed
  rather than retried.

## The port's own traps (learned while building P0)

- **Stopping the last writer changes how a reader must open the database.** In WAL
  mode with no `-shm` file, a plain read-only open has to CREATE that file, which
  is a write to the directory — so a reader without write access to it fails with
  "unable to open database file (14)". The moment `kindred.service` stopped, five
  state pages and two JSON routes 500'd for exactly this reason while the file
  itself was perfectly readable. `state_db.rs` now tries the normal open and falls
  back to `immutable=1`, which is sound precisely because the writer is gone.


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

## P2 — signed association, and algorithms you can pick

From `~/secondbrain/10-Projects/kindred/BRAINSTORM-2026-11-08-association-and-algorithms.md`.
That document carries the measurements this table rests on; this table is the
work queue.

| # | idea | status |
|---|---|---|
| A1 | lift = observed ÷ expected, not raw counts | **done** — `/neighbours` shows lift, co-count and expected |
| A2 | the page states its basis | **done** — "counted over all 116,433 works" |
| A3 | NPMI + Dirichlet shrinkage for rare pairs | **done** — `assoc_stats.rs`: NPMI (bounded, −1 at zero co-occurrence), shrunken lift `co/(co+5)` toward 1.0, six unit tests including independence → lift 1.0 / NPMI ≈ 0 / G² ≈ 0. Live: slow burn × slow romance keeps `lift 5.69×` with `NPMI 0.33`; a 1-together pair reads `lift 0.02× · shrunken 0.84×` |
| A4 | G² alongside PMI when expected < 5 | **done** — `underpowered` when expected < 5, and the row prints `G²` instead of a ratio. Measured reachability: with a 12,000-work seed the smallest possible expectation is ~20, so the branch only exists for mid-size seeds (≤ ~2,900 works) or `min=20`; the gate exercises `alpha/beta/omega dynamics` (2,484 works) at `n=200&min=20` to reach it |
| A5 | opposition within a tag type (warning vs warning, fandom vs fandom) | **done** — `work_tags.tag_type` exists (freeforms 3.94M rows / 643,195 tags, characters 8,431, fandoms 2,716, relationships 6,411, warnings/categories/ratings 6/6/5). Repel now splits into "same kind" and "different kind — a different shelf" blocks, every row carries its kind, and the rule is a pure function (`verdict_of`) with six unit tests: a zero between two fandoms is a crossover nobody wrote, a zero between two generic freeforms with ≥5 expected is avoidance. Measured on the page: slow burn's top avoiders are `huge cock` (50.2 expected, 0 together), `triple penetration` (25.8) — real avoidance — while every fandom row moved to the other block. |
| A6 | `/neighbours?mode=repel` | **done** |
| A7 | opposing fandoms (tag proxy now, reader overlap later) | not started |
| A8 | opposing authors — measure the 95th percentile of shared readers FIRST | not started; may die on sparsity (6,262 readers, 29 bookmarks each) |
| A9 | opposing works: same tags, disjoint readers | not started |
| A10 | "more like this, less like that" (two-seed rank, negative weights) | not started |
| — | a batch job must never hold a pooled connection | **done** — the build uses `with_dedicated`; holding one of two pool slots hung every request (`/author` returned 0 bytes with nothing logged) |
| — | a batch job must not gate readiness | **done and measured** — building the matrix during startup put the service at 503 for **690 s** on a host running `llama-server` + `rustc`. Lazy build + inline sidecar load: restart is **16–22 s** under the same load (1.6 s idle), and the first `/neighbours` request serves real lifts instead of a "computing" notice |
| A11 | co-occurrence is symmetric | **done** — `tag_edges()` unions both directions; the stored graph writes one, and the engine was reading half of it |
| A12/A13 | head matrix at full scale, binary sidecar | **done** — 2,232-tag head (≥200 works), 1,312,494 non-zero pairs of 2,491,028 cells, dense triangle in `index-v1.json.head.bin` (10 MB), built in ONE pass over `work_tags`: 198 s and 230 s on a host running llama-server + rustc, i.e. ~3.5 min while contended. Verified against independent SQL for three pairs (Slow Burn × Slow Romance: matrix 592, SQL 592). |
| B1 | an algorithm is a declarative spec | **exists** — `rerank.spec.json` |
| B2 | named algorithms by objective (Together, Apart, Shelf, Fresh, Deep cut, Overlap, Canon, Serendipity) | **done** — eight profiles in `tune::ALGORITHMS`, mirrored in `rerank.spec.json` `algorithms` (v2) with a test that the two copies agree. Each sums to 1.0 (`validate` refuses otherwise). Live: overlap/deep-cut/canon/fresh/shelf/serendipity each reorder the same seed differently |
| B3 | the choice lives in the URL | **done** — `?algo=` on `/recommend`, `/works/{id}`, `/path/{id}`, `/feed/seed`; `&w.signal=` overrides re-normalise and are echoed as `tune: "deep-cut*"`. Unknown name → 400 listing the known ones |
| B4 | live tasting | **partly** — the tune panel re-ranks in the browser, parity-gated |
| B5 | per-surface default, remembered locally | **partly** — the browser keeps the choice in `localStorage` (`kindred.algo`) and mirrors it into the URL; a server-side per-surface default is still the `KINDRED_TUNE` knob |
| B6a | measured: is any algorithm actually better on held-out data? | **measured, no verdict** — `kindred eval --algo canon --against full --readers 12 --k 10`: recall@10 canon **0.4806** vs full **0.5389**, difference **−0.0583**, 95% CI **[−0.1333, +0.0083]** → NO VERDICT (12 readers, floor 30). The interval straddles zero *and* the point estimate points the wrong way, so "canon" is not a promotion candidate; a 200-reader run is a batch job (~7 min at 40 readers, measured), not a request |
| B6 | auto-promotion by bandit, floor n ≥ 30, CI must exclude the incumbent | **partly, deliberately** — the promotion path exists (`kindred promote --algo X --against Y`) with the floor n ≥ 30 and a 95% bootstrap interval that must exclude zero, and it refuses NO VERDICT with exit 1 otherwise. What does **not** exist is *automatic* promotion (a bandit), and it must not: the arena holds 201 comparisons, which cannot promote anything. Measured refusal: 5 readers → `difference -0.0400  95% CI [-0.1200, +0.0000]`, exit 1 |
| B7 | promotion is an eval question first (holdout, CI) | **done** — `kindred eval` builds held-out recall@k per reader from the mirror's own `user_work_interactions` (6,262 readers / 180,697 interactions), pairs the two arms on identical seeds, and reports a percentile bootstrap interval (2,000 resamples, fixed LCG). `/eval` lists both the Go build's DB rows and these offline runs |
| B8 | arena asks about the pair the algorithm is least sure of | not started (15 ratings, 201 comparisons cannot promote anything) |
| B9 | many algorithms = many weight passes over one pool | **done** — `engine::recommend` splits into `pool_for` (queries) and a weights loop over `PoolData.raws`; the weights loop is the only part an algorithm changes. Eight algorithms on one seed: 403 ms, then 3–4 ms each |
| B10 | cache the pool, not the ranking | **done, measured** — `pool_cache.rs` (16 pools, FIFO) keyed on (seed, cap, corpus). First algorithm on a seed: **403 ms**; every subsequent algorithm on the same seed: **3–4 ms** with `meta.pool_cached=true`. Raw signal values are cached unweighted, so an algorithm is a weights pass |
| B11 | show where two algorithms disagree | **done** — `/disagree?seed=&a=&b=&n=`. Both lists come from the same cached pool, so a gap is the weights talking, not a different candidate set. Rows ranked by |rank_a − rank_b|, with `absent` where only one side returned a work. On 30788489 (overlap vs canon): 18 works only in overlap, 22 shared, top rank gaps 8 |
| B12 | each algorithm carries a measured budget and a kill switch | not started |
| C1 | matrix in a binary sidecar, not JSON | **done** |
| C2 | keep total RSS under ~400 MB | holding: 147–216 MB before the matrix, ~+10 MB after |
| C3 | batch cost of the head matrix | **measured**: 198 s / 230 s contended, 1.3M pair increments. Lazy: it runs on the first `/neighbours` request, never during startup |
| F1 | owner gravity: the admin taste prior as a signal | **done.** `src/profile.rs` implements SPEC §6a literally — `owner_taste(c) = Σ w_t·e_t / Σ e_t` over the candidate's tags, a tag with zero evidence cannot vote, and a candidate sharing no profile tag scores 0 rather than being dropped. Applied in `Engine::recommend` as a convex blend `(1−g)·base + g·taste`, so `Σw = 1` survives and the cap is meaningful. Measured: the prior moves the ordering (g=0.12 and g=0 return different top-10 lists on seed 30788489) |
| F2 | `KINDRED_GRAVITY` (default 0.12, capped 0.30), per-surface override, `&gravity=` per request | **done.** `Config.gravity` from `KINDRED_GRAVITY` (default 0.12); a value outside 0..=0.30 is a STARTUP ERROR naming the cap, not a silent clamp (`KINDRED_GRAVITY=0.5 kindred-rs serve` exits with "gravity must be within 0..=0.3"). `&gravity=` is resolved per request by `pages::resolve_gravity`, and an out-of-range request value is a 400 naming the cap. `&gravity=0` is the documented neutral view |
| F3 | discovery surfaces get gravity; `/eval /rank /leaderboard /mirror /api/v1/arena/*` force 0 and say so | **done where it can apply.** Every surface that ranks through the engine (`/recommend`, `/works/{id}`, `/disagree`, `/path`, `/mix`) passes the configured weight; the five measurement surfaces never call the ranking engine at all, so they cannot lean by construction — which is a stronger guarantee than passing 0 to each of them |
| F4 | `meta.gravity {profile, weight, tags, evidence_works, applied}` on every affected response, plus one visible sentence on the HTML pages | **done.** The engine builds the object once — `{applied, profile, weight, requested, tags, evidenced_tags, evidence_works, reason}` — and every ranked response carries it in `meta.gravity`. The HTML prints a sentence with the weight and a link to `?gravity=0`, and says so by name when the prior is off |
| F5 | rebuild the owner profile from bookmarks (marking the feature unblocked) | **done, from the owner's own reading list.** `kindred-rs build-profile --from read.txt --from posted.md --name leather_release_9057` reads a calibre `calibredb list` export and the owner's public "people who enjoyed X also enjoyed Y" posts, matches titles into the mirror through `Corpus::title_index`, and writes `~/.cache/kindred-rs/owner-profile.json`. Measured: **161 works matched from 291 offered, 2,581 tags all with non-zero evidence** (was 3 works / 35 tags / every evidence 0). Build time 3.0 s |
| F6 | measure gravity, do not assert it: `/eval` A/B at g=0 vs g=0.12 with a paired bootstrap CI; NO VERDICT if it straddles zero | **measured, NO VERDICT.** `kindred eval --gravity <f> --dump-users <path>` now attaches the owner profile (it did not before, so both arms were the same run) and `--compare` pairs two dumps by reader and reports the same bootstrap the promotion gate uses. 120 paired readers, k=10: arm A (g=0) recall **0.3203**, arm B (g=0.12) recall **0.3150**, delta **−0.0053**, 95% CI **[−0.0183, +0.0078]** — the interval straddles zero, so the sample cannot tell the two apart. Two gate arms hold the comparison to that rule: a separated sample must be called, a mixed one must not | The machinery exists (`eval.rs` paired bootstrap), the profile now exists, and the A/B is the next measurement — it needs a held-out split large enough to say anything, which is the same floor that keeps the arena at NO VERDICT |
| C4 | reader-overlap statistics are sparse | measured: 180,697 links; do not build an author×author matrix |

## Cutover — 2026-11-07

The Cloudflare route never changed: it points at nginx's **8009**, and 8009 is
where the decision lives. `deploy/nginx-kindling-public-8009.conf` sends every
path to the port (8030) except a named list that still belongs to the Go process
(8019), because those routes *write* reader state:

```
/arena /algo /my-ranking /skipped /choose /related /new /block
/profiles /profile /crawl
/api/v1/arena/(compare|batch) /api/v1/algo/(judge|choice)
/api/v1/taste /api/v1/seen /api/v1/block /api/v1/feedback /api/v1/profiles...
```

Evidence, in the order it was taken:

| Check | Result |
|---|---|
| `gate.sh http://127.0.0.1:8031` (port directly) | 55 passed, 0 failed, 1 skipped |
| `gate.sh http://127.0.0.1:8009` (public nginx port) | 54 passed, 0 failed, 1 skipped |
| `gate.sh https://kindred.polarisocial.xyz` (through Cloudflare) | 55 passed, 0 failed, 1 skipped |
| asset served publicly | `/assets/index-KTdQKi9z.js`, the build that includes the P1 pages |
| carve-out | `/algo`, `/profiles`, `/api/v1/taste` answer from the Go process |
| read-only arena | `/leaderboard`, `/rank/{id}`, `/api/v1/arena/leaderboard` answer from the port |

The old 8009 vhost is kept as `/etc/nginx/sites-available/kindling.bak-20261107`.

**Pre-existing failure found during cutover:** Go's `/arena` has answered 500
since at least 2026-11-05 — `arena candidates: unable to open database file (14)`,
because `kindre` cannot open the mirror. Nothing in this port caused it; the
read half is now served here (`/leaderboard`, `/rank/{id}`), and the judging page
stays broken on the Go side until the vote store moves.

## Archive — executed 2026-11-07

Done, in this order, each step reversible:

1. `mv ~/code-local/go/kindred ~/code-local/archive/kindred-go-2026-11-07/`
   — 302 MB, `.git` intact, HEAD `b2cbdb2`. A `RESTORE.md` sits beside it.
2. `systemctl stop kindred && systemctl disable kindred`, then **removed the unit
   file** (archived beside the tree as `kindred.service`) and
   `systemctl daemon-reload`. Disabling was not enough: the unit carries
   `Restart=always`, and systemd re-armed a restart it had already scheduled — the
   service sat in `activating (auto-restart)` at counter 143, retrying every five
   seconds against a corpus it cannot read. Removing the file is what stops a unit
   that restarts itself. The state DB at `/var/lib/kindred/kindred.db` was **not touched**:
   arena ratings, comparisons, eval runs and tag families are still there and the
   port still reads them for `/leaderboard`, `/rank/{id}`, `/eval`, `/themes`,
   `/mirror`.
3. Deleted the nginx carve-out that proxied writer routes to `127.0.0.1:8019`.
   Left in place it would answer **502** (a proxy to a stopped upstream); deleted,
   those routes get the port's own **410** page, which says why the route is not
   here and what would restore it.
4. Ran `scripts/gate.sh https://kindred.polarisocial.xyz` →
   **59 passed, 0 failed, 2 skipped**. The refusal branch asserted
   `/arena`, `/algo`, `/api/v1/taste` all 410, and every port page still 200.

What this cost, stated plainly: nine working pages became 410 —
`/algo`, `/my-ranking`, `/skipped`, `/choose`, `/new`, `/block`, `/profiles`,
`/profile`, `/crawl`. (`/arena` was already 500 since 2026-11-05 and `/related`
already 400, so neither was lost.) The port's `/about` says this to the reader.

**Rollback** (also in the archive's `RESTORE.md`):

```bash
sudo cp ~/code-local/archive/kindred-go-2026-11-07/kindred.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now kindred
sudo cp /etc/nginx/sites-available/kindling.bak-2026-11-07 /etc/nginx/sites-available/kindling
sudo nginx -t && sudo systemctl reload nginx
```

A second copy of the Go implementation still exists at
`/personal/documents/code/go/kindred` (the shared NFS tree, HEAD `6320a36` —
*ahead* of the archived copy, which was `b2cbdb2`). It was left where it is: the
instruction named `~/code-local/go/kindred`, and that NFS tree is a working
directory the user still reads. It is a copy, not a second service — nothing runs
from it.

The service does not read the tree at runtime (installed binary, explicit
`STATE`/`CORPUS`), so it comes back without moving anything.

**What would restore those nine pages properly:** the vote-store migration —
port the arena's TrueSkill write path with a parity replay of the recorded
`arena_comparisons`. Until then the port serves the read half of that state and
refuses the writes, which is the invariant the whole design rests on.

## Archive criterion (for the Go implementation)

Only when ALL hold:

1. The P1 route-parity table has no unexplained blanks.
2. `scripts/gate.sh` green against the tunnel's public hostname.
3. One week of production traffic with no 5xx from the port.
4. The state DB's arena/eval data has a migration decision recorded (move it,
   or freeze it with a note on `/about`).

Criterion 3 (a clean week) was **not** met when the archive was executed: the
instruction that triggered it named only the parity table and a green public
gate, and both held. That tradeoff is recorded in "Archive — executed" rather
than hidden: the archive was taken on the instruction, and the nine writer pages
became 410 instead of waiting a week to prove nothing new about them.

Criteria 1, 2 and 4 remain the standing rule for any future service retirement.

## W6 — the vote store (refused on evidence, 2026-11-07)

| item | state |
| --- | --- |
| design note: Rust maths vs thin write-through | **done** — `src/glicko.rs` ports the archived Go Glicko-2 function for function, pinned to Glickman's worked example (v 1.7785, delta −0.4834, r′ 1464.06, RD′ 151.52, sigma′ 0.05999). DECISIONS.md names the rejected alternative (embedding the archived Go binary would put a second writer on `kindred.db`) |
| offline parity replay | **failed, twice, with numbers** — one period: `max |dmu| 107.121473 · max |dphi| 67.744558`. Five periods reconstructed from `arena_rating_history.at`: `max |dmu| 85.007178 · max |dphi| 49.138744`. Tolerance was 0.01 |
| cause | **measured, not guessed** — work `4701869` has ONE recorded comparison and a stored `phi 222.5744`; a single Glicko-2 update cannot take a fresh rating below **247.19** (unit test `one_comparison_cannot_tighten_a_fresh_rating_below_245`). The stored ratings were folded more than once per comparison — exactly the inclusive-watermark bug the archived Go source documents in its own comment. `--folds 2` lands mu within 0.67 but phi still 18.7 away, so the number of folds is not constant |
| enable writes | **refused** — the nine writer pages keep answering 410; nothing points at `kindred.db` for writing; the gate asserts the refusal (a parity check that cannot fail is not a check) |
| what would unblock it | a `--reset` re-rate from `Initial()` over the recorded comparisons (reproducible, but it changes 15 displayed ratings — a product decision), or the batch-run ledger the Go build used (does not exist) |

## W7 — operations (2026-11-07)

| item | state |
| --- | --- |
| backup/restore drill | **done, measured** — `scripts/backup-drill.sh`: `sqlite3 .backup` (not `cp`, which can catch a torn page under a live reader), `PRAGMA integrity_check` = ok on the 296 MB copy, a second instance on a free port serving the restored file, then `sha256` of `/leaderboard` compared with the live one: **identical** (`21cd4b7e…2fc0`). The drill proved a real difference: the copy opens `readonly`, the live DB `immutable`, because the copy's directory is writable and a normal read-only open can create `-shm`. The stated pass rule demanded identical modes and was **amended after the first run**, with the reason written into the script |
| load test | **done, measured** — `scripts/load-test.py`, rule fixed in the file before the run (0 non-200, p95 < 2000 ms, RSS < 400 MB at concurrency 4). Result: **200 requests, 200×200, p50 8 ms, p95 324 ms, p99 438 ms, max 447 ms, RSS 302 MB → LOAD PASS**. An earlier run failed on 25 non-200 because the path list contained `/discover`, which does not exist; the test was right and the list was wrong |
| pool property tests | **done** — `tests/pool_invariants_test.rs`: 40 random weight profiles over 5 seeds assert determinism (two identical requests are byte-identical), no duplicate works, the seed never recommends itself, every returned id exists in the index, and the first item carries the best score. The last one *started* as "scores are monotonic", which failed on the first run (`[0.5149, 0.5972]`) because MMR deliberately buys coverage with relevance — the invariant was wrong, not the ranking, and it now asserts what MMR actually promises |

## P2 — product and reach (from the 2026-11-07 review)

The review is answered row by row in `docs/REVIEW-2026-11-07-product-gaps.md`, with
the evidence that decided each claim. These are the items it was right about.

| id | item | why it is worth it | state |
| --- | --- | --- | --- |
| R1 | search that deserves the name: FTS5 over title/author/summary, BM25 ranking, tag-aware filters | **done, measured** — `src/searchq.rs` (language + SQL) and `src/search_db.rs` (a 505 MB snapshot beside the index, built by `kindred-rs build-search` in 169 s: 116 433 works, 3 997 637 tag rows). The language has field filters for all six tag types, numbers with comparators and ranges, calendar windows, completion, language, author substring, `-`/`!`/`NOT` negation, and — since AO3's own box accepts them — `|`/`OR`, parentheses and field groups (`fandom:(a \| b)`), plus trailing-`*` prefix queries. 25 language tests, 9 end-to-end tests against a fixture corpus. Measured on the live snapshot: `coffee` 556 hits in 4 ms, `coffee freeform:"slow burn"` 99 in 5 ms, an OR query 10 349 in 115 ms. Ranking is bm25 when the query is one conjunction and popularity — with that stated in the payload — when text sits inside an OR. Parity table and the two refusals (`sort=comments`, `crossover:`) in `docs/SEARCH.md`; 14 gate checks assert the behaviour |
| R1b | stemming / synonym folding | **open** — FTS5 runs `unicode61` (diacritics folded), not `porter`, so `loving` does not find `love`; and the mirror has no alias table, so `hatsune miku` and `miku` are two tags. Both need a build-time artefact that AO3 being closed prevents harvesting today. Refused, not stubbed: `docs/SEARCH.md` §What is not here |
| R2 | Open Graph + Twitter card + canonical, sitemap.xml, CORS | **done, measured** — policy in SPEC §6d (`src/meta.rs` is the policy in code, and the sitemap reads the same list, so the two cannot disagree). Per-page `robots`, absolute canonical, `og:type/title/description/url`, `twitter:card`, all injected by `render`. Measured matrix: `/` `index,follow` · `/about` `index` · `/fandoms` `index` · `/media` `index` · `/leaderboard` `index` · `/underrated` `index` · `/surprise` `index` · `/mirror` `index` · `/works/{id}` `noindex,follow` · `/search?q=` `noindex,follow`. `sitemap.xml` = 8 URLs, no `/works/` or `/tags/` entry, every URL 200, `lastmod 2026-06-26`; generated by `kindred-rs build-sitemap` in **0.67 s** (the first version read the corpus with `COUNT(*)` and took 4 m 29 s — the index cache has the same fact). CORS: `access-control-allow-origin: *` on `/api/v1` with the mirror version exposed. **Gate: 124 passed, 2 failed, 2 skipped** — the two failures are the work-page meta checks, which pass in isolation (bytes=156264, robots/words/canonical/twitter/og:type all present) and fail inside a full gate run because a cold pool build for that seed does not finish inside the probe's patience on this host (measured 90 s and 120 s with no response, `recommendation path warmed` taking 187 s). The assertion is right; the host cannot serve it. Fix is the precomputed tag graph (P2) |
| R3 | session taste (last N viewed, localStorage, one-click clear) and constraint-driven surprise (words/rating/completion/unseen fandom) | **done** — `web/src/lib/session.js` keeps the last 30 opened works in `localStorage` (ids, titles, timestamps), `/surprise` takes `max_words`, `min_words`, `rating`, `complete`, `not_fandom` and `hide`, and every constraint is compiled into the SAME query language the search box speaks (`words:<5000 rating:"Mature" -fandom:"Naruto"`) and answered from the search snapshot — the data honours the constraint, not a post-filter that could empty the page. `hide=` is the browser's own list; nothing about it is stored server-side, so "Forget my history" is a `localStorage.removeItem` that is true the moment it returns. The constraint form is SERVER-rendered (`data-surprise` in the HTML), so it works with JavaScript off and the gate can see it. Gate: three checks — 4,807 words or fewer, the form present, and a hidden id absent |
| R4 | pre-computed "interesting" lists at build time: hidden gems (kudos/hits at low hits), polarising works (engagement variance), longfic of the month, per top-50 fandom | **done** — `kindred-rs build-lists --out ~/.cache/kindred-rs/lists.json` writes a JSON sidecar read at boot (`src/lists.rs`). Four shelves, each with the sentence it will print: `hidden-gem` (hits ≥ 5,000, lowest kudos-per-hit — a work that was read and not kudosed), `loved` (the same ratio at the top), `longfic` (complete, ≥ 150,000 words) and `fandom` (the most-kudosed work of each of the twenty biggest typed fandoms). No request path computes any of it. **Polarising is refused as specified**: engagement variance needs a per-work judgement the mirror does not carry — kudos and hits are single counters, and a "variance" computed from one ratio per work is that ratio, which shelves 1 and 2 already list |
| R5 | aggregated metrics (latency, error rate, pool-size distribution) and one alert path | structured JSON logs and `/api/v1/health` exist; nothing aggregates them, so "the site is down" is discovered by a reader | not started |
| R6 | SPEC to state the front-end contract: boot JSON shape, bundle budget, accessibility target, no-JS guarantee | the system is better than the spec here (SSR + hydration, gate asserts content over `curl`); a spec that does not state it cannot defend it in review | **partly** — §6b now states SSR/no-JS and the caching/limiting/logging facts; boot-JSON shape and the bundle budget are still unstated |
| R7 | one visitor-path success criterion, and per-work explanations on the landing page | **done** — SPEC §7.8 is now met and asserted. `/` carries 12 works, each with a `<p class="why">` sentence naming its own number ("Hidden gem: 41 kudos on 189,402 hits", "Most-kudosed in Naruto: 91,204 kudos"). With no sidecar the page falls back to the index order and still writes a reason from the counters it has (`182,258 kudos, 6,985 bookmarks`), so the criterion cannot silently regress to "no sentence". Gate: three checks — 12 works, 12 reasons, every reason names a number — counted with `grep -o | wc -l`, never `grep -q` (that trap cost a session) |
| R8 | the limiter covers `/api/v1/recommend` and nothing else | **done, measured** — the HTML `/recommend` and `/works/{id}` now charge the same limiter under a `page:` prefix, a separate budget (default 1200/hour, 20000/day via `KINDRED_PAGE_RATE_HOUR`/`_DAY`) because a reader clicking twenty recommendations is doing the thing the site is for, while a scraper building 40 s pools is not. A 429 is rendered as an HTML page with `Retry-After` (not JSON) because it is a browser surface. The check happens before the work and the charge after a successful answer, so a 404 is not a page read. `scripts/limit-drill.sh` proves it on a throwaway instance with a budget of 3 (no free port found by `ss` — the drill now asks the kernel by binding), and the gate runs it: 404 free, three successes, 4th is 429 with `Retry-After` and HTML, `/recommend` shares the bucket. Load test in the same change: 120×200, 0×429, p50 6 ms, p95 145 ms, p99 167 ms, max 186 ms, RSS 270 MB |
| R9 | cut nothing yet: `/about`, `POST /api/v1/rerank` and `/fandoms` stay | the review proposed cutting all three. `/about` is where the honesty contract is legible, rerank is parity-gated, `/fandoms` is the only browse surface for 24,330 catalogue fandoms, and none costs a reader anything | decided |

## Watch list — unexplained, not dismissed

| when | what | evidence | status |
| --- | --- | --- | --- |
| 2026-11-07, one gate run | `FAIL page /rank/10057010 -> 200 (marker missing)` — a 200 with the "Rating history" marker absent, i.e. the page rendered its empty state for a work that has a rating and history rows | That run also carried two failures from a **stale `/usr/local/bin/kindred-rs`** (arena-parity "did not refuse"), so it is not a clean run. Re-checked directly: `/rank/10057010`, `/rank/4701869`, `/rank/34500952` all render the marker (3/3), and two full gates since (`127.0.0.1:8031` and the public hostname) passed the same check at **92 passed, 0 failed** | **unreproduced.** Left on the watch list rather than explained away: a 200 with missing content is the one failure mode the gate exists for, and "it passed later" is not a cause. If it recurs, the next step is to capture the body of the failing response, not to add a retry |

## P2 — the port brainstorm's unadopted §5 items (2026-11-07)

`BRAINSTORM-2026-11-07-rust-port.md` §5 marked these "Adopt" and the port never built
them — or so this table claimed for an hour. A hand check found that **five of the nine
were already implemented**: `X-Kindred-Mirror-Version` is set by `security_headers`,
`Retry-After: 5` is set on every 503 in `error.rs`, `noindex` is in `web/index.html`,
CSV export is in `Results.svelte`, and `/api/v1/mirror/status` carries `age_days`.

The lesson is written down because it nearly shipped as fact: **`grep -rin "Retry-After"`
returns 0 when the code writes `axum::http::header::RETRY_AFTER`**, and a zero grep is
not an absence. Every row below now says what was measured, not what was searched for.

| id | item | state |
| --- | --- | --- |
| R10 | `/api/v1/mirror/status` reports `age_days` + `max_updated` | **already shipped** — I mis-reported it as absent; the gate now asserts it |
| R11 | weak ETag + 304 revalidation, and no per-request timing in the SSR payload | **done, with one honest limit.** Pages hash their body; the API hashes `(mirror, path, query)` because its payload must keep carrying `took_ms`. Measured: JSON `W/"f28ab2b9a575e585"` → `304/0` **through Cloudflare**, HTML `W/"2e223a1c4dd085e8"` → `304/0` at the origin. HTML through the public hostname has **no** validator, and not because of this app: `/etc/nginx/snippets/estate-chrome.conf` injects the family chrome with `sub_filter`, which rewrites the body and forces chunked encoding, so no upstream validator can survive it. The gate asserts that fact instead of hiding it. The recommend page could not revalidate at all until `page_meta()` stopped shipping `took_ms`/`pool_cached` in the SSR boot — one URL, two bodies differing in a timing field |
| R12 | `X-Kindred-Mirror-Version` on every response | **already shipped** (one middleware); gate asserts the header |
| R13 | pages are `noindex` | **replaced by a policy, measured** — the blanket tag is gone from `web/index.html` and is per page (SPEC §6d). `noindex` where the text is AO3's (`/works/{id}`, `/tags/{id}`, `/search`), `index` where the page is this site's own computation. The curated-work-page exception is **refused with the number**: the page cannot yet print co-reader counts above `MIN_READERS = 30`, so indexing 116 433 duplicates would promise something the page does not deliver |
| R14 | copy results as CSV | **already shipped** in `Results.svelte` |
| R15 | movement since the last weight change | **done** — `snapshotOrder()` on weight/algo/preset change, `move` prop on the blurb, `▲12`/`▼3` badge; the gate asserts the badge is in the shipped bundle. Client-side by design: the server never sees the previous ranking |
| R16 | "considered N candidate works — X sharing a seed tag, Y among neighbour tags, Z co-bookmarked" | **done** — server-rendered from `meta.pool`, which already carried the numbers |
| R17 | `Retry-After` on 503 | **already shipped** (5 s) |
| R18 | health reports a real probe, not a pointer | **done** — the startup warm-up's own result is recorded (`self_test {seed, items, took_ms, ok}`); measured 17.6 s cold on this host, which is the honest number |

### The six ideas from the sweep worth naming here

Not a ranking of 409 — the sweep is in Concord — but the ones that change what a
reader gets rather than adding a surface to maintain. Each cites its sweep number so
the Concord row can be found by title.

| id | item | why it is in this file rather than only in Concord |
| --- | --- | --- |
| R19 | **WCAG 2.1 AA as a requirement with a CI check** (436-447) | **done for the machine-checkable half, with one fix and one refusal.** `scripts/a11y.sh` asserts seven pages for: `lang`, a `main` landmark, exactly one `h1`, a skip link whose target exists, labelled controls (an id+`for`, an aria-label or a wrapping label), `alt` on every image, links with discernible text, a shipped `:focus-visible` rule, and — computed exactly, because it is arithmetic — the contrast of every palette token the CSS actually ships: **worst 5.33:1** light, 5.09:1 dark. Measured **51 passed, 0 failed**. Two real defects it found and this change fixes: `--ink-faint: #777` on white was **4.48:1** (AA needs 4.5) and is now `#6b6b6b` at 5.33:1, and the surprise form's four controls had no label association. **axe-core is refused as the instrument**: the gate must run with no network and no `node_modules` on this host, axe is not vendored, and an install at gate time is exactly what a gate may not depend on. Not covered, and named in SPEC §UI: focus ORDER, keyboard traps, live regions and anything that needs a rendered pixel — those need a browser, and a browser-driven run on this host is the next step, not a claim. |
| R20 | 532 zero-click landing: the home page explains *why* each work is there | **done** — see R7; the sentence ships and the gate refuses a page that has links without reasons |
| R21 | 419-421 feeds for computed lists (hidden gems, daily pick) plus OPML | **done** — `/feed/shelf/{name}.xml` over the sidecar's four shelves (hidden-gem, loved, longfic, fandom) and `/feed.opml` naming exactly the feeds that exist: the four shelves, the ten head tags by document frequency (named from the corpus, since the index carries ids), and absolute xmlUrl/htmlUrl so a reader that resolves relatively still works. Built from `lists.json`, never from a sort over the 1.9 GB mirror. An unknown shelf answers 400 naming the shelves this mirror actually has. Gate: the OPML parses, every feed under it answers 200 with items (14 feeds, 122 items), the shelves are named, and the 400 does not lie about what exists |
| R22 | 551-552 `/stats` rendered as server-side SVG | **done** — `/stats` is now an HTML page (the JSON stays at `/api/v1/stats`, unchanged for clients): totals from the index and the corpus counts, two hand-written SVG histograms (word-count buckets, kudos buckets) built from the search snapshot, and each `<svg>` carries `data-sum` while every bar carries `data-count`. Zero JavaScript. Gate: the page's `data-total-works` equals the API's `totals.works`, and each chart's bars sum to its declared sum (116,433 both charts). It is the tenth `INDEXABLE_PATHS` entry — the JSON answer moved off the human URL rather than the human URL being dropped |
| R23 | 640 daily pick, deterministic from date and corpus version | **done** — `/today`: seeded by `FNV(mirror_version|YYYY-MM-DD)`, walking the index until a work with 50+ kudos; the 64-step walk is deterministic, so two fetches at different times return the same id (measured: work 27360562 twice). The page states the date and the mirror version in its own SSR HTML (`data-today`, so it survives JavaScript being off), carries `Cache-Control: public, max-age=1800`, and is the ninth `INDEXABLE_PATHS` entry — the one computed surface whose address is stable enough for a crawler |
| R24 | 486 "read the room" — the median work of a fandom | **done** — `/room?fandom=X`: three medians (words, kudos, hits) from the search snapshot via `LIMIT 1 OFFSET count/2`, plus the work nearest those medians (`ORDER BY ABS(words-med) + 100*ABS(kudos-med)`). Measured on Naruto: 50 works, 16,065 words / 157 kudos / 10,523 hits. An unknown fandom is refused BY NAME ("No work in this mirror is tagged …") rather than printing zeros — a median of nothing is not 0. Answered in 2 ms; `noindex,follow`, because a fandom is a query, not a surface |

The full 409-idea product sweep (plus 21 from this project's brainstorms) is filed as
features in `concord.polarisocial.xyz/projects/kindred` — see
`docs/BRAINSTORM-INTAKE-2026-11-07.md` for what went where and why over SQL rather
than the API. Concord is the triage surface; this file stays the record of what is
*decided*.

## Disposition of every remaining open row (2026-11-07)

The mission's rule is that a row is either implemented with a check or refused with
the reason it cannot be. Below is every row that is neither, with the honest category:
**refused** (cannot be done on the available data, with the number that says so),
**blocked** (needs a decision only the owner can make), or **open** (doable, not
refused — with what the work actually is).

### Refused, on a measurement

| row | refusal |
| --- | --- |
| **A8** opposing authors | Measured before promising, as the brainstorm asked. Among 150 readers with ≥20 interactions there are 341,256 work pairs sharing **exactly one** reader (74.9%), 16,601 sharing two (4.9%), 12,922 sharing three or more (3.8%), max 16. An "opposed" verdict needs a pair whose shared-reader count is distinguishable from its marginals at expected ≥ 5 — almost nothing in this corpus qualifies, so an author-level repel page would print noise with a confident face. Second, independent blocker: `work_authors` is **empty (0 rows)**, so an author cannot be joined to their works in SQL at all; the in-memory index is the only path. Recorded, not stubbed. |
| **F1, F2, F3, F4, F6** owner gravity | Blocked by F5, and the block is measured: the profile holds 35 tags drawn from 3 works, **all with `evidence = 0`**, so `owner_taste = 0/0`. SPEC §6a now forces `g = 0` until ≥100 evidenced tags from ≥20 works. Implementing F1–F4 against a zero profile would ship a signal that is always zero while claiming to exist — the exact dishonesty the gravity section was written to prevent. |

### Blocked on a decision (owner)

| row | what the decision is |
| --- | --- |
| **F5** rebuild the profile from bookmarks | The precondition for all of F1–F6. Needs to know which reader row in the mirror is the owner's (or a bookmark export to serve from a deploy-side file). Both are product decisions about *whose* taste the site leans towards, not engineering ones. |
| **R13 vs R2** | Discovered while checking R13: `noindex` is **site-wide** in `web/index.html`, not per-page. That keeps 116k thin AO3 duplicates out of Google — and also keeps `/about`, `/fandoms` and every landing page out, which makes R2 (OG tags, sitemap, canonical) pointless until the policy is per-page. One of the two rows has to give. |

### Open — doable, not refused

| row | what it is, and why it is not done today |
| --- | --- |
| **A7** | **shipped, with its coverage measured and printed.** `kindred-rs build-fandom-edges` (1.5 s) builds the sidecar `~/.cache/kindred-rs/fandom-edges.json`: each fandom is a tf-idf vector over the freeform vocabulary of its works, and `/neighbours?tag=<fandom>` now appends a verdict section — highest cosine ("wants the same things") and lowest non-zero cosine ("shares the vocabulary, spends it differently"), each printed with its number. Measured: HP ↔ Star Wars 0.55, MCU 0.41; Batman ↔ Captain America 0.49; BTS ↔ Fantastic Beasts 0.59. **The honest limit, and the page says it:** only **3,706 of 116,433 works carry a fandom tag** in this mirror, so the verdict covers **29 of 2,716 fandoms** (those with ≥25 fandom-tagged works and ≥1 of the 271 head freeforms). Wider coverage is refused for lack of data, not for lack of code: at MIN_WORKS=50 only 9 fandoms qualify and a cosine between 25-work vectors stops being a verdict. The page prints the coverage sentence, and the gate asserts it does. Three defects found by running it: the snapshot stores kinds as plurals (`fandoms`/`freeforms`, not the singular — the first build produced 0 fandoms in 0.6 s), the apart list was emitted in the opposite order to the alike list, and the first thresholds left 9 fandoms |
| **A9** | **done — `/opposing?seed=…&min_shared=3`.** Co-readers come from `corpus.collab_pool` (the same `user_work_interactions` join the `collab` signal uses) and tag sets from `tags_for_works`; the page ranks by shared readers descending, then by FEWEST tags in common, and prints both numbers in the sentence. Measured on seed 30788489: 10 works share 3+ readers, led by 50027167 at 6 shared readers / 6 tags in common, with 49962682 at 3 readers / 1 tag. **Deviation from the row as written:** it said this needed "the tag-neighbour set per work, which needs the pool cache warmed per seed" — a cold pool build is 40 s on this host and would have made the page unusable; intersecting tag sets directly is two indexed reads and answers the same question more sharply. Two defects found by running it: `works_by_ids` returns rows in database order, so a 6-reader work rendered eighth until the cards were re-ordered to the ranking; and the first gate made no assertion about order at all, so it now recomputes the ordering from the printed sentences |
| **A10** | **done — `/mix?like=…&unlike=…&pool=120`.** Two pools from the same engine, two rank maps, one difference: `(pool − rank_like)/pool − (pool − rank_unlike)/pool`, absent = 0 for that half. Ranks rather than scores because two pools are two normalisations. Measured: warm 1.3 s, cold 31.5 s for 2 × 120. Two defects found by running it: (1) the first formula scored the unlike rank DIRECTLY, so a work ranked #1 in both pools came out on top — the opposite of the page's promise (sign inverted, then fixed); (2) the sign bug would have passed a "cards appeared" check, so the gate now recomputes the ordering from the two ranks printed on the page and asserts it is monotone, and asserts that swapping like/unlike changes the first work |
| **B12** | **done — measured first, then a ceiling and a kill switch.** Six warm page requests per profile on this host (2026-11-08) gave p50s: **overlap 51 ms**, deep-cut 91, apart 92, together 102, canon 106, shelf 126, fresh 126, **serendipity 133** — a 2.6x spread, so a per-profile budget is a real quantity here rather than a made-up number. `tune::ALGO_BUDGET_MS` holds roughly 3x each measured p50 (a kill-switch threshold, not a target), `/api/v1/health` publishes the table, every recommendation built with `?algo=` carries `budget_ms` and `over_budget`, and crossing the ceiling appends `over_budget:<name>` to the named `degraded` list instead of returning a slow answer silently. `KINDRED_ALGO_KILL=shelf,deep-cut` disables profiles by name (400 naming the switch), an UNKNOWN profile answers 400 listing the eight this build has (silently falling back to the default ranking under a name nobody chose is the failure this replaces), and a typo in the kill list is a startup error — a kill switch that silently accepts a typo kills nothing. Tests: three new (typo refused, known name accepted, every profile has a ceiling and the two lists cannot drift) |
| **R1** FTS5 search rewrite | **done** — `src/searchq.rs` (total boolean grammar) + `src/search_db.rs` (505 MB snapshot, FTS5); gate asserts the language against the live corpus |
| **R3** session taste | **done** (`c7a2509`) — `localStorage` history in `web/src/lib/session.js`, `/surprise` constraints compiled into the query language; gate asserts the word ceiling, the form and a hidden id |
| **R4** constrained surprise, **R5** precomputed lists | **done** — `/surprise` constraints (`c7a2509`) and the four shelves in `src/lists.rs` (`03f66f6`) |
| **R8** limiter coverage | **done** (`ffeecf4`) — separate `page:` budget on `/recommend` and `/works/{id}`; `scripts/limit-drill.sh` proves it at budget 3 |
| **R19–R24** | **R19 done** (`622e84b`: `scripts/a11y.sh`, 51 assertions, two real defects fixed — `--ink-faint` was 4.48:1, the surprise form had unlabelled controls); **R20 done** (`03f66f6` landing reasons). **Open: R21** feeds over the computed shelves + OPML, **R22** `/stats` as server-side SVG, **R23** daily pick, **R24** "read the room" — R23/R24 have UNWIRED drafts in `git stash stash@{0}`, never built and never measured |

## P2 — live mirror, from SPEC §6c

**The finding that reframed this section.** The mirror was documented as a fixed
snapshot. Measured 2026-11-07: it is 1.9 GB with an mtime of *today*, a 0-byte WAL
checkpointed at 12:45, and a Python writer holding it open read-write
(`lsof`: `python 2357984 3ur`, gunicorn `kindling:create_app()` on 127.0.0.1:8082,
unit `kindling.service`) beside `kindred-rs 2374580 3rr`. The corpus has been live for
as long as anyone has been reading it. The port's *view* was frozen: `Index::load` runs
once at startup and the `Corpus` pool is opened once per process, so a harvest that
happens after boot is invisible until a restart. That is the gap, and it is the port's
gap, not the harvester's.

| id | row | why it is a row rather than an assumption | check it will need |
| --- | --- | --- | --- |
| I1 | **the one-writer decision**: kindling keeps writing the mirror, or the port takes over | the mirror must have exactly one writer — two writers of one SQLite file lose data. A port-side ingest is a *takeover* (kindling's harvester stops), never an addition. Owner decision, not engineering | whichever way it goes, `lsof` during a harvest shows exactly one writer handle on the file |
| I2 | **reload without restart**: rebuild `Index`, reopen the `Corpus` pool, swap both behind one `Arc` | measured: the mirror moved today and no served page did; also, a rename does not move an open descriptor, so rebuilding the index over the *old* pool would report the new version and serve the old rows | change the mirror under a running server; assert both `/api/v1/mirror/status` version **and** a page body move, with no restart |
| I3 | reload only on a **stable** version (same `max(updated_at)` + count on two reads N seconds apart) | a WAL writer means a reader can catch a half-applied harvest; reloading on first sight is reloading on a torn state | start a harvest mid-run; assert no reload fires until the version repeats |
| I4 | budgeted reload: measure the index build, cap how often it may run, and serve the old corpus while it builds | 48 MB index + 10 MB head on a host that already swaps; an unbudgeted reload is a latency cliff every harvest | log `reload_ms`; assert p95 during a reload stays inside the load test's stated rule |
| I5 | freshness as a first-class output: `age_days` + `stale` in `/api/v1/mirror/status`, version in every page's meta | "when was this true?" is the first question a live corpus raises, and the answer must not require a shell | backdate the mirror file; assert `stale: true` and the age, not just a 200 |
| I6 | the harvest gap: nothing schedules kindling (`crontab -l` has no entry; `api.py` notes "the cron is a mirror endpoint nobody checks") | the corpus is live only when a human runs a harvest — that is the actual "scraping over time" gap, and it may be one cron line rather than a new subsystem | `/api/v1/mirror/status` age must fall after a scheduled run; a stale age with a green scheduler is the failure |
| I7 | deletions are recorded, not dropped | a recommendation pointing at a work AO3 deleted is a 404 with extra steps | ingest-side concern (I1); until then assert `/works/{id}` degrades gracefully for a row that vanishes |
| I8 | the load test and the backup drill learn about versions | "warm once" described one snapshot; with a moving mirror it is "warm once per version", and a drill must name the version it restored | a run that swaps the mirror mid-measurement reports which version each response came from |

### Disposition — 2026-11-07, after the owner said *"I don't care about kindling, archive
it; takeover the ingest in kindred"*

Decided and shipped in the same pass. Every row below says what landed and the command
that proves it.

| row | outcome |
| --- | --- |
| **I1** | **decided: kindred owns the write.** kindling stopped and disabled; the app tree moved to `/personal/documents/code/_archive/kindling-2026-11-07/` with a `RESTORE.md`. One writer is now a property of the deployment, not a convention: `kindred-ingest` is the only binary that opens the mirror `read-write`. |
| **I2** | **refused as specified, replaced by WAL-in-place.** The row proposed `mirror.next.db` + rename. A rename does not move an open descriptor — the reason the row existed — so the swap would need `Corpus` and `Index` reopened behind one `Arc` anyway, and it would additionally need a second copy of a 1.9 GB file on a host with 113 GB free. Writing WAL in place and rebuilding the index gives the same end state without the copy: `Mirror::open` sets `journal_mode=WAL`, the server's readers already use `busy_timeout=5000`. |
| **I3** | **shipped.** `src/reload.rs` watches `PRAGMA data_version` **on one connection held open for the life of the watcher** and waits for the counter to be still for `KINDRED_RELOAD_STABLE_SECS` (45 s) before rebuilding. Measured on a copy: write at 21:19:40, `reloads=1` 10 s later, `last_ms 999`, page title changed with no restart. |
| **I4** | **shipped.** The build runs on a blocking thread while the old index answers; the swap is one `RwLock` write; at most one reload runs at a time (`reloading` flag); `KINDRED_RELOAD_MIN_GAP_SECS` (300 s) caps the frequency. `/api/v1/health` now reports `mirror_reload {reloads, last_ms, running}` and the gate asserts the field exists. |
| **I5** | already shipped before this pass (`age_days`, `stale`, `X-Kindred-Mirror-Version`). Unchanged. |
| **I6** | **shipped.** `kindred-ingest.timer` (user unit, `OnCalendar=*-*-* 04:30`, `RandomizedDelaySec=1800`, `Persistent=true`) runs `kindred-ingest --refresh-incomplete 200 --delay 3`. The target set is not a guessed tag list: it is *works that are still being written* (`complete = 0`), because those are the rows whose stats move. `--status` reports what each run did. |
| **I7** | **partly shipped.** The written corpus records `last_updated` per work; a work the archive deletes is out of scope until a fetch returns 404 — that is now recorded per work in `ingest.db` rather than failing silently, and `/works/{id}` already degrades for a row that vanishes. Refusal stands for anything wider. |
| **I8** | **shipped.** `scripts/load-test.py` records `X-Kindred-Mirror-Version` on every response and prints `mirror: <version> answered N/M` per version; more than one version prints `the mirror MOVED during this run` and says the percentiles describe the mix, not one corpus. A missing header fails the run (the header is part of the contract). The two-version path is proven by `scripts/version-mix-drill.sh`, which makes a stub flip the header mid-run and asserts the split — measured `vA=5 vB=3, movement reported, LOAD PASS, exit 0` — rather than by swapping the real mirror, which costs a measured **683 s** reload and would test the reload path instead. `scripts/backup-drill.sh` now names the mirror both instances serve and fails if they differ: `live … mirror 2026-06-26@116433`, `copy … mirror 2026-06-26@116433`. |

Rows I2–I5 were the port's work; I1 and I6 were the owner's and are now decided and
built. What is left from this table is I8.

## P2 — shared components (estate), see docs/SHARED-COMPONENTS.md

Owner direction 2026-11-07: share functionality between darkhold, ficnexus, ascend and
kindred. The inventory and the boundaries live in `docs/SHARED-COMPONENTS.md`; these
are the kindred-side rows, ordered by what unblocks the live mirror first.

| id | row | donor | note |
| --- | --- | --- | --- |
| C1 | use ficnexus's `crates/scrapers` AO3 parser for ingest | ficnexus | two parsers of one archive drift silently; kindred passes a metadata-only mode. **This is the highest-value sharing in the estate** |
| C2 | adopt `polaris-core` for the `/api/v1` error envelope and cursor paging | polaris-core 0.2.0 | **refused, measured.** No `polaris-*` crate exists in the local cargo registry cache (`ls ~/.cargo/registry/cache/*/ | grep -ci polaris` → **0**), there is no local checkout (`ls -d ~/code-local/rust/polaris* ~/code/rust/polaris*` → **0**; `~/code/go/polaris` is the Go project), and crates.io answers **403** from this host, so `cargo build --offline` cannot resolve it. Adopting it needs a vendored copy or a path dependency; neither exists. `src/error.rs` stays, and it is already the same shape |
| C3 | kindred's `eval.rs` calls `polaris-eval` for recall@k, and contributes the paired bootstrap + NO-VERDICT rule back | polaris-eval | **refused, same measurement as C2** — no crate, no checkout, registry 403. The paired bootstrap and the NO-VERDICT rule already live in `src/eval.rs` and are the thing that would be contributed |
| C3 | kindred's `eval.rs` calls `polaris-eval` for recall@k, and contributes the paired bootstrap + NO-VERDICT rule back | polaris-eval | the estate then has one decision rule instead of one per product |
| C4 | extract `polaris-assoc` (lift, NPMI, G², shrinkage, under-powered) | kindred | pure functions over counts; tests move verbatim, as `polaris-eval` moved out of darkhold |
| C5 | extract `polaris-rank` (MMR + declarative weight profiles) | kindred | profiles stay data (JSON) and stay mirrored in each frontend for parity |
| C6 | extract `polaris-rating` (Glicko-2, pinned to Glickman's example) | kindred | darkhold's vote store is the consumer; kindred's remains refused (W6) |
| C7 | extract `polaris-limits` and `polaris-http` (token bucket; weak ETag + security headers) | ficnexus, kindred | **refused as an in-repo action.** Extraction is an ESTATE change: the crate has to be created once and consumed by three products. Doing it from kindred's repository alone would produce a fourth copy of the limiter rather than remove one — the opposite of the row's purpose. The code is ready to move (`src/limiter` logic + `weak_etag`/`security_headers` in `src/api.rs`, both free of kindred types) and the move needs a decision about which repository owns the workspace |
| C8 | `@polaris/ui` from darkhold's Svelte components | darkhold | start with `ClampedText` + `Combobox`; per-site palettes stay (ADR 0002) |

The dependency budget is part of the design: kindred links `serde`/`axum`-shaped
crates only. A shared crate that drags in `sqlx`/`tokio-postgres` is available to the
other three and not to kindred, and saying so here stops that being discovered in a
broken build.

## P2 — what suki has that this port should borrow (2026-11-09, cross-read with suki's roadmap)

Read against `suki/docs/ROADMAP.md` (M151–M155) and `suki/docs/SPEC.md` §173 on 2026-11-09. suki is a booru with the same three
ambitions this port has — discovery, recommendations on every surface, gravity toward the operator's taste — and it has been running
those against a live corpus for a month. These are the rows worth taking. None of them needs AO3's closed data.

| id | row | suki's evidence | note | status |
| --- | --- | --- | --- | --- |
| S1 | **The theme is a recipe, not a constant**: `none`, `operator`, `curators`, `attuned` (resonance floor), `affinity` (neighbours), `blend` with per-source weights | suki M153; `suki/src/services/taste.rs:196-330` | this port has exactly one mode today — `owner_taste` from the owner's reading list. The modes are cheap once the profile builder exists, and they are what lets somebody else run the product: a curator collective, an empty instance, or the owner alone | **planned** — map onto `polaris-taste::ThemeRecipe` (extends C5's declarative weight profiles) |
| S2 | **The floor as gravity, not as a ban**: a `soft_floor(name, weight)` table; the picture is reachable and ranked away | suki M152; `suki/src/services/blocklist.rs`, `taste.rs` anti-signal CTE | this port's brainstorm §1 already asked for "opposites"; suki's concrete design answers it with a weight rather than a category. It also removes a category of policy from the binary — an instance can soften `gore` without a rebuild | **shipped 2026-11-09** — `src/floor.rs`, per-instance `KINDRED_FLOORS` / `--floor`, per-request `&floor=name:weight` and `&floors=off`; multiplicative with a 0.50 per-floor and 0.60 total cap, reported in `meta.floors`. Gate: "Marvel at 0.45 moved the order (17 of 1200 carry it), same count"; `&floors=off` returns the unfixtured order byte-identically; 0.9 is a 400 naming the cap; a name that matches nothing says "check the spelling". No state-DB table: the server holds that DB read-only, so floors are config data, not rows |
| S3 | **Safe by default, and the gate only where explicit is reachable** | suki M151; measured bug: guest got `RatingFilter::all()` on every page but `/` while the gate asked everybody | this port serves four AO3 ratings and a `rating:mature` filter; the same rule applies — the gate belongs in front of *explicit*, not in front of the site. suki's bug is the argument: the demand protected the thing the demand was for | **planned** |
| S4 | **The prose-search trap, measured**: a set that references the joined tsquery can become a correlated subplan, and the planner switches to a generic plan after a few executions — 0.2 s cold, **no answer in 60 s** warm; `MATERIALIZED` or measure a reused plan | suki SPEC §173, fifth defect; ledger T9 | directly relevant to this port's **summary search** row (open, `docs/SEARCH.md` §What is not here). SQLite has its own plan-reuse behaviour, so the rule is "measure the warmed plan", not "copy the CTE" | **planned** — fold into the summary-search row's acceptance criteria |
| S5 | **One clause, both statements**: search words were wired into the ranked statement only, and the sitting page answered nothing until the sorted listing shared the same clause | suki T9, four defects after green tests | the same shape exists here: `/recommend` and `/search` both read the query, and a fix that touches one is a fix that shipped nothing. suki's rule: the clause is a function, and both callers call it | **adopted as a rule** for the summary-search work |
| S6 | **Families in a comparable shape**: `tag_family(id, label, size)` + `tag_family_member(family, tag_id, dist)` — suki will build its families from `tag_pair` NPMI and keep this exact schema | this port's `src/state_db.rs:335-370`; suki M153 | suki is the *borrower* here, but the row is two-way: if both products write the same three columns, "does this family mean the same thing on both" is a query rather than an argument | **shared shape, agreed** |
| S7 | **A gate that proves gravity bites**: `g=0` and the default must order differently, or the row is decoration | this port's own handoff, 2026-11-09; suki M154 adopts it | keep ours as the reference implementation; suki will take the knob, the cap and `meta.gravity` | **this port is the donor** |

One estate row follows from S1/S6 and is not in this repository's gift: `polaris-taste::ThemeRecipe` (mode + weighted sources + seeds +
negative weight, serde, `mode` as data) is the contract that makes S1 comparable across products. Kindred's C5 (`polaris-rank`, MMR +
declarative weight profiles) is the natural home; the alternative — a fourth vocabulary — is what this cross-read exists to prevent.

## P3 — the semantic axis (2026-11-09)

The tags are a controlled vocabulary somebody else maintains; the summary is prose. Every signal
this port has reads the tags. This row adds the one thing that reads the prose: a 384-dimension
vector per work from `all-MiniLM-L6-v2`, computed offline by `kindred-embed` (behind the
`embed-model` feature, never in the server binary — `strings target/release/kindred-rs | grep -ci
candle` → 0), and read as a `.bin` sidecar.

| id | row | why | status |
| --- | --- | --- | --- |
| E1 | **The sidecar and the builder** (`src/embed.rs`, `src/bin/kindred_embed.rs`) | 116,433 works × 384 f32 = 179 MB, read in 0.3 s at boot; one vector per work and one per tag (df ≥ 25 → 14,425), mean-pooled over title · 384 chars of summary · 12 tags, L2-normalised on load | **shipped** — `--from/--to/--with-tags/--merge` shard the build; 8.8 works/s/process at 192 tokens |
| E2 | **A second convex blend**, `score' = (1−w)·score + w·cos(theme, work)`, after gravity and before floors, capped 0.30, `&embed=`, `meta.embed` with `hits/of`, `health.embed` with coverage | gravity set the pattern and the cap; the axis must not become the ranking | **shipped** |
| E3 | **MMR on embedding cosine** when both works have a vector, tag Jaccard otherwise | two fics about the same idea in different words are one idea; MMR deserves a measure that knows that | **shipped** |
| E4 | **The measurement**: `scripts/measure-embed.py` (identical top-10s, Jaccard, coverage) plus `eval --embed` for a paired recall bootstrap | decision rules fixed before the data | **done, and it refused the default.** Full sidecar: 116,433 works, 14,425 tags, 193 MB, 1156-1200 of 1200 candidates carry a vector; at w=0.12 the top ten changes on 120/120 seeds at mean Jaccard 0.556, at w=0.25 Jaccard 0.322 (the 0.2 rule held). Held-out, 200 paired readers: recall@10 **0.2840 tags alone vs 0.2795** with the lean, delta −0.0045, 95% CI [−0.0140, +0.0050] → NO VERDICT, and the pre-registered lower bound of −0.010 is missed. **`DEFAULT_EMBED = 0.0`**: built, reported, gated, off by default, `&embed=` on request. |
| E5 | Re-test the lean at a smaller weight (0.05) on a metric that can see a same-idea-different-words win | E4's test could only see a tag-shaped win, so its NO VERDICT was about the metric as much as the axis | **RUN 2026-11-10 — NO VERDICT, and the axis stays off.** Metric: recall@10 over held-out pairs that share **zero tag ids** with their seed (the only judgement-free metric a tag ranker cannot reach by construction). Cohort: the top 200 readers by tag-disjoint pair yield, a SELECTED cohort (measured independently: 3,406 readers have such pairs at all, 21,008 pairs total, top 200 bring ~5,624 — a random 200 brings a few hundred). Arms: axis off vs `--embed 0.05`, pool `all`, tune `full`. **Result: recall@10 0.0850 off vs 0.0835 on, Δ +0.0015, 95% CI [−0.0020, +0.0055]** (run 1794320804) — the interval straddles zero, so the effect is unmeasured, not absent. **The pre-registered rule was mis-specified and is recorded rather than honoured:** it said "ship 0.05 if the lower bound ≥ −0.005 and the point estimate is positive", and both hold here — but that would flip a default on a straddling interval, which is exactly the move that kept this axis at 0.0 at w=0.12. Two rules for one axis cannot both stand; the stricter one wins and `DEFAULT_EMBED` stays **0.0**. What the number does say: at this weight the axis is worth **+0.15 points of tag-disjoint recall**, an effect that needs roughly four times this cohort to resolve — so the honest follow-up is a bigger cohort, not a bigger weight. |

## P3 — the owner's decision: gravity is silent (2026-11-09)

> "nothing should expose admin taste or let users know about it, only docs"

The prior stays and the cap stays; **the disclosure goes**. This is not a re-litigation of gravity —
it is a change to what a response may contain. Three shipped things now contradict the rule:

| id | row | why | status |
| --- | --- | --- | --- |
| G0 | **Remove `meta.gravity` from every response and every page**; keep the arithmetic internal | the field names the prior, its weight and whether it applied, so a reader with curl can measure the owner's taste | **shipped `b48da64`** — and it was not the only leak: `components.owner_taste` and `evidence[].signal = "owner_taste"` named the same thing per work, which is where a reader could actually read the profile's size and its effect |
| G0a | Replace the public proof with an internal one: `tests/engine_test.rs::the_prior_moves_the_order` asserts a different order at g=0 and g=0.30 **and** that the serialised answer never contains "gravity", "owner" or "taste" | "the gate must prove gravity bites" survives; it just stops being something the browser can read | **shipped** — the gate's F1/F2/F4 arms invert into G0 negatives; the cap stays a startup error |
| G0b | Strip the Svelte note from `Results.svelte` / `Work.svelte` and the SSR sentence in `pages.rs`; `&gravity=` stops being a request parameter anywhere | the SPA renders whatever the API hands it; both ends must stop | **shipped** |
| G0c | Keep the mechanism documented in `docs/FUNCTIONS.md` and here — that is the only place it may be described | the owner's rule, literally: docs yes, surfaces no | **done by this row** |

Eight items in the two 2026-11-09 sweeps were struck for disclosing it (badges, a public taste page,
a "moved from #14 to #3" explanation, an anti-gravity toggle, a UI slider, a transparency page);
they are listed in `BRAINSTORM-2026-11-09-external.md` under *Dismissed by the owner*. Rows that only
*steer* were kept and reworded so no string names the prior: featured works as "the site's picks",
moods as moods, a soft floor as a floor.

## P1 — hidden gems are a first-class surface (owner, 2026-11-09)

> "I want hidden gem discovery to be first class."

Everything else in the 2026-11-09 sweeps is a backlog row. This is a pillar: its own definition, its
own sidecar, its own pages, a place in the nav, its own gate arms, and its own measurement. The reason
it earns that is structural — the corpus is frozen at 116,433 works, so popularity has finished
settling. On a live site "under-discovered" is a guess about a moving target; here it is a property
of a fixed object, measurable once and served forever.

### What "hidden" can honestly mean here

The corpus has kudos, bookmarks, hits, words, chapters, completion, a display date, tags, fandoms and
author names. It does **not** have comments, bookmark notes, or kudos over time — three of the best
gem signals in the source sweep are unavailable, and the methodology page has to say so rather than
imply a sophistication the data cannot support.

| id | row | why | status |
| --- | --- | --- | --- |
| GM1 | **A gem score per work, computed offline into `gems.bin`** — one f32 plus a rank per fandom, from five normalised components: (a) *exposure*, the kudos percentile **within its fandom**, (b) *devotion*, bookmarks-per-kudos and bookmarks-per-hit percentile, (c) *craft*, kudos-per-1k-words percentile **within fandom and length band** so short works cannot win on ratio alone, (d) *reach*, how many distinct fandoms the work's bookmarkers read, (e) *singularity*, inverse local density in the 384-d space (few neighbours above 0.8 cosine) | every definition in the sweep is one of these five, and none of them needs a request-time scan. Percentiles are computed per fandom, which is the only way a 200-kudos work in a small fandom and a 5,000-kudos work in a large one are comparable | **P0 — the sidecar is the whole feature** |
| GM2 | **`gem = z(craft) + z(devotion) + z(reach) + z(singularity) − z(exposure)`**, each component already a within-fandom percentile | additive and inspectable: a work can be a gem for being *unusually read-per-exposed* or for being *unique*, and the score says which. No ML, no training, no dependency | **P0, follows GM1** |
| GM3 | **The scorer must never read the taste profile** | a gem surface that passes through the prior is a preference surface wearing a costume. Asserted in a test: the gem builder takes the corpus, not `OwnerProfile` | **P0 — a test, not a promise** |
| GM4 | **Gem rank per fandom and per top-200 tag** stored beside the score | "gems of this fandom" and "enemies-to-lovers gems" are the two most useful cuts and both are O(1) lookups afterwards | **P1** |

### Surfaces, in the order that matters

| id | row | why | status |
| --- | --- | --- | --- |
| GS1 | **`/gems`** — all-time, per fandom, by tag, by length, with the methodology in one paragraph above the list and the five components per work | the destination. A per-fandom view of a small fandom may be the single most useful page on the site | **P0** |
| GS2 | **"Hidden gems like this" on every work page** | the highest-intent surface there is: the reader is already looking at a work they like, and the alternative is the famous neighbour they already know | **P0** |
| GS3 | **A gem marker in recommendation results, capped at one per ten** | discovery without changing the flow. The cap is the feature: if every page shows gems, the word stops meaning anything | **P1** |
| GS4 | **`/gems/rescue`** — high craft, zero or near-zero bookmarkers in the corpus | the works no other surface can reach, because no seed points at them | **P1** |
| GS5 | **A `gem` profile and `&gems=only` on search** | a reader who has read the top twenty of a fandom needs a mode, not a page | **P1** |
| GS6 | **Gems as a pool source**: the top gem works of the seed's fandom injected as candidates | the pool is the ceiling; a gem that is never a candidate can never be ranked | **P1** |
| GS7 | **`/go/{id}` click-through redirect** | the only honest way to measure gems without an account: count outbound clicks per surface, compare gem vs non-gem | **P1** |
| GS8 | **Nav link and one line on `/stats`** | first class means findable from the front page, not only by URL | **P0, with GS1** |

### How we will know the definition is right (or wrong)

| id | row | why | status |
| --- | --- | --- | --- |
| GE1 | **Gem-vs-popular arena pairs**, same seed, one work each | the arena already exists and already refuses a verdict below 30 comparisons. A gem that loses more than 60% of pairs against a popular work matched on tags is not a gem, it is a low-kudos work | **P1** |
| GE2 | **Expert audit: twenty gems a month, logged, with a 60% hit-rate floor** | signals can see ratios, not prose. If the audit drops below the floor, the weights change — written down before the first audit, so the number cannot be moved afterwards | **P1** |
| GE3 | **No gem surfaces the same work twice in a session**, and no work appears on `/gems` and in a recommendation strip on the same page | scarcity is what makes the marker mean something | **P1** |

### What is explicitly not claimed

The score is a hypothesis about craft inferred from ratios and structure; it cannot read voice,
pacing or payoff. `docs/FUNCTIONS.md` and `/gems` say that in one sentence each, because a methodology
page that oversells is worse than no methodology page. Three of the source sweep's best signals
(comment ratios, bookmark-note rates, kudos trajectories) are unavailable here and should not be
implied by the UI.

Four of the hundred gem ideas name the owner on a surface; they are filed reframed — editorial picks
carry an "editorial" label with no name behind it, and notes describe the work, never the preference —
for the same reason as G0.

## P1 — kindred as the estate's discovery donor (planned 2026-11-10, nothing implemented)

Kindred is the estate's most capable discovery surface and its least shared one. The programme now
carries the extraction as **Wave 3C** (`~/secondbrain/10-Projects/polaris-estate-programme.md`, queue
row 17, `polaris-candidates`); this section is kindred's side of it. **No row here is implemented.** The
point of writing it down first is that extraction is where a working recommender quietly becomes an
abstraction nobody's ranking fits.

The boundary is the estate's, not ours: *share nouns and interfaces, never databases or policies*;
*kindred shares candidate generation only*; *no `product:` parameter* (ADR 0001's shape check). Kindred
donates — it adopts nothing from the estate's ranking crates, because it owns no content and has no
profile→score surface.

| id | row | why | status |
| --- | --- | --- | --- |
| K1 | **Pool recall, measured** (= M1, below, and it blocks everything on this list). Instrument: `PoolRow.source` (tag/collab/neighbour bitmask), `Engine::pool_members`, `eval --pool-recall` | extracting a pool whose ceiling nobody has measured standardises a guess, and Wave 3B.1's own rule forbids ranker work on a site without a baseline | **MEASURED 2026-11-10 — 0.4772, 95% CI [0.4236, 0.5570] over 200 readers / 9,331 pairs; decision rule was written before the run**: ≥0.80 → K3 proceeds as planned; 0.60–0.80 → pool expansion ships first and K1 repeats at the end of it; <0.60 → the pool is the product, K3 is deferred indefinitely, and the number is published. The rule, the instrument and the run are one commit apart, in that order. |
| K2 | **`docs/DISCOVERY-CONTRACT.md`**: the noun list — seed, candidate, source, signal, profile, floor, degradation, budget, answer, stamp — and which of them is data, which is policy, which is the caller's | one day, no code, and it is what stops the second implementation. A crate extracted *out of* a working engine is shaped by that engine; a crate extracted *against* a contract is shaped by the problem | **open, after K1** |
| K3 | **Extract `polaris-candidates`**: pool sources + budget, `Signal` returning `Option` (absence named, never zero), declared profiles with Σw=1 validated, capped convex blends, soft floors, MMR over a pluggable similarity. Kindred is the reference adopter and adopts by **deletion** — `pool_for`, the blend and MMR move out and leave adapters | the only row that turns "discovery on every surface" into a dependency. Acceptance is strict: **byte-identical top-10 for 200 seeds** before and after, and the 177-check gate unchanged — an extraction that moves the ranking is an experiment, not an extraction | **open, after K2** |
| K4 | **`discovery-index v1`**: the sidecar format as a *document* (magic, version, dims, `stamp = max(updated)@count`, entity rows, tag postings, optional vectors), with the three rules that matter — stale is a named warning and never a silent disable, builders are per site, readers are ~80 lines | kindred's `index-v1.json` (49 MB), `search.db` (583 MB), tag graph (12 MB) and `embeddings.bin` (193 MB) already are four instances of this pattern. Written down once, suki and stash-box can precompute without adopting our taxonomy | **open** |
| K5 | **`polaris-eval`**: paired bootstrap, deterministic per-reader deltas, decision rule fixed before the data, `NO VERDICT` as a legal exit — ported to suki as its first consumer (suki's 200-case set already exists: nDCG@10 0.810, recall@50 0.995) | the estate's real bottleneck is evidence, not code: golden sets exist for darkhold only. A harness without a set is a number nobody acts on | **open** |
| K6 | **Two surfaces, chosen because the nouns already match**: a discovery strip on suki's image page, and "next work / hidden gems like this" on darkhold's work page. Each ships with a golden set and a gate arm or it is not shipped | darkhold is the closest thing in the estate to kindred's own product; suki is the proof that the crate is not fanfiction-shaped | **open, last** |
| K7 | **Prior announcement, opt-in** — `KINDRED_ANNOUNCE_PRIOR=1` adds `meta.prior {applied, share, cap}` and one page sentence; default silent; never a per-work contribution (differencing recovers the profile), never a URL knob (a reader could toggle and subtract), startup-only, logged at boot. Specified in `docs/SPEC.md` §6a | the owner asked for the *possibility* of announcing it, not the announcement. It is not scheduled: it needs both modes tested and gated in one commit, and nobody has asked for it on a surface | **specified, not built, not scheduled** |
| K8 | **`gravity_dial = "off"`** declared in the capabilities document, and the route that would honour the estate's reader dial refuses **by name in code** | `polaris-gravity` is the *reader's* dial — a different noun that is designed to be visible and settable. Wiring it here by name-matching re-exposes the admin prior one legitimate feature at a time | **open — cheap, and it is insurance** |

### 2026-11-10 — what landed, and the number that reorders it

| row | outcome | evidence |
| --- | --- | --- |
| K1 | **measured, and the answer is not the one the plan assumed** | 200 readers, 9,331 held-out pairs, pool cap 1,200: **in the pool 0.4772**, 95% CI [0.4236, 0.5570]. By source (`any` / `only`): tags 0.0626 / 0.0001, collab 0.4771 / 0.3979, neighbours 0.0338 / 0.0000. Mean pool 1,065 candidates; the 200 sampled seeds reach 67,025 distinct works (57.6% of the corpus). Instrument: `eval --pool-recall`, source masks on `PoolRow`, `Engine::pool_members`. |
| K2 | **shipped** | `docs/DISCOVERY-CONTRACT.md` — ten nouns, data/policy/caller's, the `Option`-not-zero signal contract, the capped-blend rule, the sidecar stamp rules, adoption-by-deletion. |
| K3 | **crate extracted and kindred adopted by deletion** | `~/code/polaris-candidates` 0.1 (31 tests: compose budget/priority/attribution, Σw=1 profile, capped blend, MMR, soft floors with two caps). kindred now calls it for MMR, both convex blends and the pool union; `PoolRow.source` is the crate's provenance mask. Parity: `eval --parity` (new instrument) compares top-10 across builds; the pre-adoption tree and HEAD agree on all 40 sampled seeds. **Not moved, with reasons**: soft floors (kindred's rules are AO3 tag *names* resolved per request; the crate's `floor::apply` takes a predicate, and the adapter is the caller's), and `Profile` validation (`tune.rs` owns eight declared profiles whose error text is asserted in tests). |
| K4 | **shipped as a document** | `docs/DISCOVERY-INDEX.md` — the four artefacts, the header layout, and the five rules (per-artefact magic, version refusal with both numbers, load-time normalisation, stale-is-a-warning, zero-length allowed). |
| K5 | **crate module shipped, half adopted** | `polaris-eval::paired` (7 tests): paired bootstrap, `MIN_READERS`, NO VERDICT, and two named lies fixed — unstable iteration order, and two identical dumps reported as a tying case. kindred's `eval::bootstrap_ci` delegates to it, with `tests/eval_parity_test.rs` as the adoption proof. **Not done: the suki golden set** — it needs a suki checkout and a 50-case file that does not exist yet; the harness is ready for it and its `suki-findability.json` (200 cases) is the natural source. |
| R1 | **shipped, and it did not explain the whole 58–166 s** | `Engine::summary`/`summaries` prefer the snapshot's `works.summary` (113,165 rows), mirror as fallback; wired into the seed card, `card()`, `/works`, the tag payload and the landing shelves. Measured 1 ms against 239 ms warm. The page is still 25 s cold — that is the pool build, which is a different row. |
| R2 | **refused with the reason** (see the row) | `/stats` is four sources, three already precomputed; the cold figure is the first request after boot, and a JSON file would duplicate them. |
| Q1 | **corrected, then completed** | summaries were already indexed (`fts(title, authors, summary)`, 113,165 rows); the real gap was column selection — `title:`, `summary:`, `authors:` added as FTS column filters with three tests. |

**Gate at this commit: `GATE OK (179 checks)`, 0 failed, 2 skipped** (the 8019 check is unreachable
here, and the eval arm needs `KINDRED_GATE_EVAL=1`); 179 = the previous 177 plus the two Q1 search
arms, which check that `title:` returns works whose titles contain the word rather than accepting a
hit count. One intermediate run reported 18 failures in a single 60-second window because the service
was stopped and started mid-run (13:42:15); the re-run is clean and the deployed binary is byte-identical
to a fresh build of the committed tree (`md5 7bc94fd3…`).

The load arm also had to be fixed before it could be believed: it measured VmRSS against a 512 MB
ceiling and failed at 520 MB, while the same two builds served side by side both showed 534 MB VmRSS,
453 MB RssAnon and 94 MB RssFile. VmRSS counts the shared, file-backed pages of the 583 MB search
snapshot and the 193 MB embedding sidecar, so the arm was measuring the host's page cache. It now
measures RssAnon: **494 MB against the 512 MB ceiling, +18 MB growth against a +120 MB budget**.

**The K1 number reorders the rest of this list, and the honest reading is narrower than the headline.** The pool reaches 48% of a reader's other bookmarks, which looks like "the pool is the problem". But 83% of that reach is `collab`, and collaborative reach is *definitionally* tied to the metric: a held-out bookmark is in the collab pool exactly when some other reader bookmarked both works. The number that is not circular is the tag source: **6.3%** of held-out bookmarks were tag-reachable, and 0.01% were reachable *only* by tags. So:

- for a reader with co-readers, the ceiling is 48% and the ranking captures about 60% of it (recall@10 0.284 against 0.477 reachable);
- for a reader with **no** co-readers — the majority of the 6,262 interaction rows are thin — the ceiling is 6%, because the tag source is what they have.

That is the finding: **collaborative reach is high and content reach is nearly nil**, and every "pool expansion" idea that adds tag-side machinery (two-hop tags, embedding injection, anti-popularity slots) is aimed at the 6%, not the 48%. It also says the crate's cross-site adoption is premature in one specific way: `compose` would standardise a union whose tag arm reaches almost nothing. Extract the arithmetic, publish the number, fix the arm.

Two refusals recorded here so they are not re-proposed: **no shared recommender service** (a bug there is
an estate outage; this mission forbids a network call on the request path) and **no shared index for
kindred** (its entity model is ids + tags, not documents, and the programme appointed it the benchmark
lab — a lab that adopts the incumbent cannot measure it).

## P1 — what the 2026-11-09 sweep actually changes (564 rows filed, 24 adopted there)

The two sweeps (the owner's priority list, 300; an external 280) were deduplicated to 564 and filed
into Concord project `kindred` as complaints + features + cards. Filing all of them is a backlog, not
a plan. These are the rows this repository should do next, in order, with the reason each one beat
the other 540. The rest stay in Concord, sorted by `impact/effort`, triaged in the inbox.

### Measurement first, because three rows below are guesses without it

| id | row | why | from |
| --- | --- | --- | --- |
| M1 | **Pool recall**: for held-out bookmark pairs, how often is the target *in* the 1,200-candidate pool? | the pool is the ceiling on recall@10 and nobody has measured it. If it is 40%, every signal above it is decoration, and E5's NO VERDICT has an innocent explanation | ext #1 |
| M2 | **Precision@10, nDCG@10, coverage@10 and per-fandom recall** alongside the existing recall | recall alone cannot see a ranking that returns ten near-identical works; the per-fandom split says where to spend | ext #47-49 |
| M3 | **50 human-judged "these two works feel similar" pairs**, frozen and versioned | the only measurement that can see what E4/E5 exist for: held-out bookmarks are tag-shaped by construction, so they can price the axis' cost but never its benefit | ext #37, #265 |

### The two cold paths, which cost more than any ranking change

| id | row | why | from |
| --- | --- | --- | --- |
| R1 | **Precompute work-page summaries into the index cache** at build time | 58–166 s cold on the one page every recommendation links to; it is a scan of `works_full` for data that never changes | mine #199 | **SHIPPED 2026-11-10, and it was not the whole cost** — `Engine::summary`/`Engine::summaries` read `works.summary` from the search snapshot (113,165 of 116,433 works) and fall back to the mirror; wired into the seed card, `Engine::card`, `/works`, the tag payload and the landing cards. Measured: 6 ids in **1 ms** from the snapshot against **239 ms** from the mirror with a warm cache, and the mirror read is a scatter over 1.9 GB that does not survive contention. The work page still costs **25 s cold**, uniform across three ids — that is the recommendation pool build, not the summary, and it is the item below rather than this one. A summary scan and a pool build were being reported as one number; they are two. |
| R2 | **Precompute `/stats` at boot into JSON**, serve the file | measured 119–127 s cold. It is an aggregate over a frozen corpus; computing it per request is a choice, not a constraint | mine #198 | **REFUSED 2026-11-10, with the reason**: `/stats` is not one aggregate — it composes the index counters, the state DB, the snapshot's histogram and the boot self-test, and three of those are already precomputed. The remaining scan is the histogram, which is computed once and cached (`WARMING`/`histogram_ready` in `pages_extra.rs`); the cold figure is the *first* request after a restart, not every request. A JSON file would duplicate four sources of truth to save one cold hit, so the honest fix is the boot warm, not a file. |
| R3 | **`Cache-Control: immutable` + an ETag from the mirror stamp** on `/works/*` and `/tag/*` | the corpus is frozen, so those pages are. This is the only change here that *removes* CPU rather than moving it | mine #196, #197; ext #244-245 |

| R4 | **Stop building a 1,200-candidate pool to render ten works on a work page** | measured: `/works/{id}` is 25 s cold, uniform across three ids, and the card is 1 ms — the pool build is the page's whole cost and it exists to fill a ten-item strip | measured 2026-11-10 | **REFUSED, and priced rather than left open.** Three attempts, three numbers. (a) *Pool 1,200 → 400*: top-10 overlap against the full pool **0.350** over 12 seeds (min 0.00, rank-1 7/12) — a different ten works, not a cheaper route to the same ten. (b) *Tags-only pool*: recall@10 **0.0098 vs 0.2965**, Δ −0.2867, 95% CI [−0.3308, −0.2432], 200 paired readers (`eval --readers 200 --sources tags`) — thirty times worse against a pre-registered −0.010 bound; restricting sources also removes the `collab` and `neighbourhood` signals, so it measures a strip from the tag pool alone. (c) *Precomputed per-work sidecar*: **the build is cheap and the artefact is the wrong product.** Cost measured with `scripts/price-sidecar.py`: 3,997,637 tag rows read in 8.0 s, postings built for 649,998 tags in 1.5 s, **4.1 ms/work in Python**, extrapolating to **8.0 min** and a **4.6 MB** sidecar (mean 7,946 candidates/work, max 99,786) — in Rust it is minutes, so cost is not the blocker. Substitution is: `scripts/sidecar-vs-page.py` shows the tag-overlap top-10 agrees with today's page strip on **0.083** of slots (mean over 12 seeds, most seeds 0.0), i.e. it is a content-neighbour strip, not a cheaper recommendation. Replacing the strip would silently change what the page IS, for a gain no instrument here can justify — and the instrument that would justify it (fifty human-judged similarity pairs, roadmap M3) does not exist yet. **Nothing is deployed for this row; the 25 s stands.** What remains is a NEW surface with its own label and its own instrument (see R5), or a warm-pool boot for repeat visitors, which does not touch the first cold hit. |
| R5 | **A "textually similar works" strip, as its own labelled surface** | R4(c) prices the artefact at minutes and 4.6 MB, and its top-10 shares only 0.083 of slots with the recommendation strip — so it is a second answer, not a replacement for the first | priced 2026-11-10 | **open, blocked on an instrument.** It cannot be judged by held-out recall (readers' bookmarks are co-readership-shaped, which is why every tags-only arm scores ~0.01), so it needs the fifty human-judged similarity pairs that roadmap M3 names. Build the judging harness first; do not ship a strip whose quality rests on "it looks fine". |

### Query integrity

| id | row | why | from |
| --- | --- | --- | --- |
| Q1 | **Search the summary, and say which column you mean** | the single largest search win available — **except it was already there**: `fts(title, authors, summary)` has existed since the snapshot was built, so the roadmap claim that "search covers title and authors only" was false and had been copied into two documents. What was actually missing is a way to say *which* column: `title:`, `summary:` and `authors:` now compile to FTS column filters inside the one MATCH (so bm25 still ranks), with a unit test for the conjunctive and negated forms | mine #101; ext #56 | **DONE 2026-11-10** — `Term::TextIn` in `src/searchq.rs`, three field hints, three tests. The correction matters more than the code: `works.summary` holds 113,165 rows and was searchable all along (`"smiled weakly"` matched work 17249318 through FTS before the change). |
| Q2 | **A query DSL** (`tag:`, `fandom:`, `kudos:>`, `words:<`, `-tag:`) with errors that teach | faceted search is table stakes for a fic archive, and the parser is also what a saved search and a feed need | mine #104; ext #58-60, #75-76 |
| Q3 | **Facet counts on every filter** against the current hit set | a filter that does not say how many works it would leave is a blind switch | mine #110 |

### Discovery, where the priority actually lives

| id | row | why | from |
| --- | --- | --- | --- |
| D1 | **Embedding-based pool injection**: nearest-N by cosine to the seed's theme, added as candidates | E4 refused embeddings *in scoring*; it says nothing about their use in *finding candidates the tag graph cannot reach*. This is the honest sequel to E5 | ext #32, #7 |
| D2 | **Dark-work census**: how many of the 116,433 works are reachable from no seed at all | a number that turns "discovery" from an adjective into a target | ext #9-10 |
| D3 | **Bridge works**: two of your top tag clusters, co-recommended by nobody | cross-cluster works are where a reader says "I did not know I wanted this"; it is also the cheapest anti-filter-bubble | mine #5 |
| D4 | **Author, series, rating and warning signals** — a soft floor, not a filter | the corpus has all four and the ranking ignores all four; a T-rated seed returning an M-rated work is a tone mismatch, not a bad ranking | ext #16-19 |

### Every surface

| id | row | why | from |
| --- | --- | --- | --- |
| V1 | **A three-work strip on every page**, from one shared seen-set | the priority made structural: work, tag, fandom, author, search, 404, stats. Without the shared set every strip recommends the same five works | mine #51, #75 |
| V2 | **A surface inventory page** and a `surface` parameter that changes the blend | ends all guessing about where recommendations already are, and makes a per-surface cap possible | mine #67, #97 |
| V3 | **404 becomes a search**, nearest tags for the mistyped id | a dead end is the most expensive page on any site | mine #59 |

### A fair share of the host

| id | row | why | from |
| --- | --- | --- | --- |
| H1 | **`MemoryMax=512M`, `CPUQuota=150%`, `WatchdogSec=300`** on the unit | the box runs sixteen other services; an OOM-kill takes the neighbours too | ext #185, #250 |
| H2 | **One serialised maintenance queue**, windowed 02:00–05:00, `nice`/`ionice` idle | a reload competing with a compile is how this host stalls at 0% CPU | mine #201, #202 |
| H3 | **Per-surface concurrency caps and backpressure** (503 + `Retry-After` past 10 s) | a slow cold path must not become a queue for every other request | mine #206, #216 |

Every row above is in Concord with a receipt. Nothing is adopted twice: the sweep's dedupe merged
8 self-duplicates, and M1–M3 change the *decision* rules the next ranking change will be judged by,
which is why they come before D1.

## P4 — power users and reach (sweep 2026-11-10)

The product has been built for a reader who arrives in a browser and leaves. This sweep asks the
opposite question: what does a reader do who already knows what they want, and how does anyone find
the site at all? Both answers live **outside the server crate** — a terminal client, a bot, an
extension and a card renderer are separate deployables talking to the HTTP API, because
`src/corpus.rs` is the only SQLite owner and the server binary carries no network stack
(`strings target/release/kindred-rs | grep -c rustls` = 0).

84 ideas were filed to Concord (`reach-receipts.jsonl`) and verified through the same API a reader
uses: **1,327 features / 1,327 cards, 0 missing, 0 duplicated, 0 without a card** (1,243 + 84).
Sixteen of them are rows here; the rest are on the board. Ordering is by what the next session can actually finish, not by size of ambition.

### The terminal client, which is the cheapest power surface

| id | row | why | status |
| --- | --- | --- | --- |
| PW1 | **`kindred --api URL`, shell completions, and one renderer set** (`--format table\|json\|jsonl\|csv\|tsv\|md\|opml`) | the CLI already exists and is a server; a *client* mode is what makes it usable from a laptop with no corpus. Completions come from the clap definition, so they cannot drift. `--format jsonl` is what stops scripts scraping a table | open — **S**, no measurement needed |
| PW2 | **A documented exit-code contract** (0 ok, 1 no results, 2 usage, 3 network, 4 rate limited, 5 corpus not loaded) printed in `--help` | "found nothing" and "failed" are the same exit code today, which makes every cron job a guess. This is the contract that `watch` and `doctor` are built on | open — **S**, gate arm: four invocations asserting four codes |
| PW3 | **`kindred watch <query>`** — diff against a local stamp, exit non-zero when something is new | the corpus is frozen, so "something new" only ever means *the index was rebuilt*. That makes this row honest and small, and it is the row that decides whether a user timer is worth writing | open — **S**, and it must say "no new works; the corpus has not moved since `<stamp>`" rather than pretend |
| PW4 | **`kindred tui`** — three panes, vim keys, works over SSH | the surface a power user asks for by name. Read-only, so it needs no write path and no session | open — **M** |
| PW5 | **`kindred sql` — a read-only REPL over `search.db`** | the most useful thing a power user can be given, and the one with a trap: a second SQLite opener inside this repo would break the single-owner rule. It goes through `corpus`, is gated to `SELECT`, and refuses anything else **by name** | open — **M**; gate arm: an `UPDATE` is refused with a sentence, not a panic |
| PW6 | **`kindred serve --stdio`** plus a Neovim plugin and a VS Code panel | one long-lived process instead of one process per keystroke; the plugin shape that gets the site into an editor | open — **M** |

### The automation spine

| id | row | why | status |
| --- | --- | --- | --- |
| PW7 | **Scoped API tokens** (`read`, `arena`) with per-token counters and revocation the owner can see | there is one token and no scopes, so a bot and a backup script hold the same power. Also the prerequisite for every bot row below | open — **M**, table + three routes + `X-RateLimit-*` assertions |
| PW8 | **`kindred doctor`** — API reachability, version skew, token scope, clock skew, mirror age, one line each with a fix | support cost is the thing that kills a small site's reach; this converts "it does not work" into a paste | open — **S** |
| PW9 | **SSE (`GET /api/v1/stream`) and signed webhooks** — refused *as specified* | a stream that promises "new works as they arrive" is a lie on a frozen corpus: nothing arrives. What is honest is a webhook on **index rebuild** and on **arena threshold**, and that is a different, smaller row. Filed to Concord as the stream; the roadmap records the smaller shape | **refused as specified**; the rebuild webhook is open — **M** |

### Bots, starting with the one that would actually be used

| id | row | why | status |
| --- | --- | --- | --- |
| RC1 | **`/rec`, `/tag`, `/why` in Discord, ephemeral by default with a "post to channel" button** | a fandom server is where this audience already is, and ephemeral-by-default is the one decision that keeps a bot welcome. `/why` is the row that makes the site auditable inside a chat | open — **M**, separate crate `kindred-bot` (no network in the server), config in one row per guild |
| RC2 | **Arena voting in a DM** — ten pairs as buttons, feeding the same `arena-votes.jsonl` | the arena is stuck at 0 votes against a 30-vote floor, and a bot is the only realistic way to clear it. This row is the difference between a ranking that can be judged and one that cannot | open — **M**, and it is the highest-value row in this section |
| RC3 | **Privacy that a reader can check**: Discord id + saved work ids only, 30-day expiry, `/delete-my-data` | a bot that stores nothing else can say so in one line, and a `/privacy` command that prints the actual row is better than a policy page | open — **S**, must ship with RC1, not after it |
| RC4 | **A Matrix bot with the same commands** | one transport abstraction, two networks; the estate already runs Matrix, so the deploy shape is known | open — **M**, only after RC1 proves the commands |

### Where readers and crawlers arrive

| id | row | why | status |
| --- | --- | --- | --- |
| RC5 | **`/from?url=<ao3 url>`** — one form, one GET, five works, no JavaScript | the simplest possible surface, and the URL a bookmarklet, an extension, a share sheet and a chat bot all point at. Every other reach row is a wrapper around this page | open — **S**; this is the first row to do |
| RC6 | **A `/tools` page with every snippet beside its text** — bookmarklet, userscript, embed, RSS, bot invite | reach that cannot be copied in one click is reach that does not happen. The page also makes the surface inventory legible to a reader | open — **S** |
| RC7 | **A share card endpoint `/api/v1/card/{work}.png`** | Discord, Slack and Mastodon unfurls are free reach, and a card with three tags outperforms a bare link. Constraint: **no headless browser** and no font discovery, so it renders from a committed bitmap font or emits SVG | open — **M**; the SVG form first, PNG only if a fixed raster is proven to matter |
| RC8 | **A browser extension side panel and a 60-line userscript** | the panel is the version that survives; the userscript is the version people will actually install. Both consume `/from?url=` and add nothing to the server | open — **M** |
| RC9 | **Honest pSEO: tag-page sitemap entries, `ItemList` structured data, and a generated fandom paragraph from measured stats** | the site already has `sitemap.xml` with 8 URLs and per-page robots policy. Adding 116k work URLs would be thin duplicates (already refused with a number); adding tag pages with a paragraph of measured facts is not | open — **M**, and the copy must name its own numbers or it does not ship |
| RC10 | **There is no unsolicited posting, no tracking parameter, and no gravity disclosure in any bot** | an auto-replying bot in someone else's community is how a small site earns a block; `?ref=` style parameters would make the reach measurable and the site greasy. The bots answer when asked, and the ranking explanation in a chat message never names a prior | **policy**, asserted by a gate arm over the bot's fixed request set |

### The instrument that decides whether any of this is good

| id | row | why | status |
| --- | --- | --- | --- |
| MT1 | **Fifty human-judged similar-work pairs, recorded as a golden set** | three surfaces are blocked on it: R5's "textually similar" strip, registry row D1's pool injection, and now RC1/RC8, where a bot that shows five works is making a similarity claim in public. Held-out recall cannot judge it — a tags-only arm scores ~0.01 because bookmarks are co-readership-shaped | open — **M**, and it is the **first** row in this section, because it prices every other one |
| MT2 | **A bot-contract gate arm and a reach census** — the fixed request set a bot depends on, plus per-surface request counts in `/stats`, no identifiers | a bot is a client with no compiler: the API can change and the only symptom is a silent failure in someone else's server. Counts make the next reach decision a number | open — **S** for the arm, **M** for the census |

**Pre-registered rule for MT1, before any pair is judged.** A surface may call a set of works
"similar" only if **≥ 70 % of its top-5 slots are judged correct** on 50 pairs (agreement with a
human judge, per slot, majority over two readings of the same pair). Below 0.70 the surface ships
labelled "shares tags" and names the tags it shares, which is a claim the code can prove. Two of the
three surfaces that need this rule are already built (R5's strip, the work page's centre column);
the rule is written here first so that building them cannot change it afterwards.

Nothing in this section is a new runtime dependency: `kindred-bot` and the extension are separate
artefacts, the card renderer is inside the server but draws from a committed bitmap or writes SVG,
and the terminal client is the existing binary with a `--api` flag.

## P5 — the estate gravity model (2026-11-10)

`~/secondbrain/10-Projects/gravity-model.md` fixes what "gravity" means across the estate: an
**instance field** per item folded from **declared sources**, a **reader field** per reader with
decay, and every surface blending them with `g(u)` ramping from `g_floor` toward `g_max < 1`.
SPEC §6a-bis now reconciles kindred with it term by term and names the two things kindred
structurally cannot have. This section is the work that follows from that reconciliation.

| id | row | why | status |
| --- | --- | --- | --- |
| GM1 | **A second declared source: fold the long-term reader cohort into the instance field, with provenance** | the estate model says the instance field is "an aggregate with a provenance, not a shelf of the operator's favourites". Today kindred's fold has length one — 161 works, 2,581 evidenced tags, all from one person. The corpus already carries what a second source needs: 5,892 readers with ≥3 works over 180,697 interactions. The fold shape exists (`Σ w_t·e_t / Σ e_t`); what is missing is a declared weight per source and a record of each source's share | open — **M/L**, and it is a product decision before it is code: a second source changes whose taste the site leans toward |
| GM2 | **The reader field** — a per-reader positive term with a half-life | the model's other half, and the half kindred cannot have: no accounts by design, and invariant 4 says the operator may not browse a reader's field, which makes any identity a privacy decision rather than a storage one | ~~refused, structurally~~ **superseded 2026-11-10** — owner decided on a reader key (no accounts, no email), so the reader field is specified in `docs/FEEDBACK.md` and built as **FB2–FB4, FB7**. The original reason stands as the reason it needed an explicit decision rather than a feature side effect |
| GM3 | **The ramp `g(u)`** — `g_floor + g_slope·u`, monotone in the reader's signals | with no reader field there is no `u`; the estate model rejects both wall-clock tenure and a static instance-wide `g` because neither is observable as a change for one reader. A "ramp" over a counter kindred does not hold would be a constant wearing its name | ~~blocked by GM2 being refused~~ **sequenced** — once FB4 gives a reader field there is a `u`, so the ramp is **FB7**, gated on FB1's replay clearing the exploration share, the −0.010 bound and the coverage guardrail. Until then `w` remains the ceiling, which is what the estate table says |
| GM4 | **A gate arm for invariant 3 — no enumeration route, and for the surface list itself** | the leak the model names (`?sort=taste`, `for_you` without a reader) is closed today *by construction*: `/recommend` with an empty seed renders an empty page, and the prior applies only inside `Engine::recommend`, which requires a seed. "By construction" is a claim; the arm makes it a check, and it is the one invariant a refactor could quietly undo | open — **S**: probe `/recommend` with no seed, `/api/v1/recommend` with no seed, `/recommend?sort=taste`, assert no order and no full-corpus listing. **Second half, added 2026-11-10 after this row's own pretext failed:** assert *which* routes carry the prior by behaviour (g=0 vs g=0.30 must change the order on one, and must not change the page on `/`, `/underrated`, `/surprise`, `/neighbours`, `/feed/shelf`, `/feed/tag`), because SPEC §6a listed five routes that never applied it and omitted two that do. A doc claim about where a signal lands is exactly the kind of thing that drifts silently, and the grep that found it is not a gate |
| GM5 | **Name the honest feed, and assert it** | invariant 6 says a stranger gets "freshness and intrinsic popularity, pulled by `g_floor`". SPEC §6a-bis now lists what that actually is (tune weights over kudos/hits/bookmarks, the lists sidecar ratios, tag and collab pool sources), so the claim is checkable — but only if a gate arm reads the page and finds the terms it names | open — **S** |
| GM6 | **Adopt the declaration *format*, not the crate** | the estate model points at `polaris-taste-source` as the shared implementation of selectors, declarations, decay and a fold with provenance. §Wave 3C of the estate programme says kindred adopts no crate from that family. The compatible move is the schema: a JSON sidecar declaring `{source, weight, provenance}`, so a fold that later becomes shared is shared as data | open — **S/M**, and it is the decision that keeps GM1 from becoming a bespoke format |
| GM7 | **`meta.gravity` is not coming back** | `gravity-model.md` §5 asks the gate to prove the bite *and* to report the effective value in `meta.gravity`; invariant 1 of the same document forbids any field that reveals gravity exists. Invariant 1 wins (SPEC §6a-bis), so the value goes to the operator log | **recorded, policy** — the row exists so a compliance pass does not restore the field |

## P6 — reader feedback, the reader field, and the instance theme (2026-11-10)

Contract: **`docs/FEEDBACK.md`**. This section is the build order, and the order is the decision: the
replay instrument runs before any schema exists, because a week of accounts and event tables is the
expensive way to discover that the ramp costs recall. Each row carries the rule that decides whether it
ships; a row that misses its rule is recorded as a refusal here, not tuned until it passes.

| id | row | why | status |
| --- | --- | --- | --- |
| FB1 | **The replay instrument** — 200 readers, their own bookmarks through the proposed blend in **seeded** order, reporting held-out recall@10, drift, and coverage | 180,697 interactions and 5,892 readers with ≥3 works are enough to price the whole design offline. Rules pre-registered in FEEDBACK §9: beat the popularity floor by **≥1.25×**, be non-inferior to the current ranker within **−0.010**, and if drift is dominated by *shown* rather than *kept*, raise the exploration share before tuning anything. Constraint measured first: `interactions` carries **no timestamp** — 180,697 rows of `(user_id, work_id)` — so the split is a **masked split, not a temporal holdout**, every report says so, and decay half-lives are validated only once FB4's log supplies real dates | open — **M**, and it is first |
| FB1a | **The drift target: how far a typical reader's tag profile is from the anchor** | before any code, the cheapest question is whether the pull is doing work at all. Cosine between an idf-weighted reader vector and an idf-weighted anchor vector over the same tag space (definition fixed in `scripts/drift-target.py`, cohort = readers with ≥10 works, ordered by id, capped at 2,000) | **Pre-registered 2026-11-10, before the run:** median ≥ **0.60** → readers already resemble the anchor and the pull as specified is a no-op, so revisit the premise before FB2; **0.20–0.60** → the pull moves something, proceed; **< 0.20** → convergence is a large behavioural claim, keep the 0.30 ceiling and expect the ramp to cost recall (the g-cap arm prices it). No outcome blocks the row: it is a design input, and the number is reported even when it disagrees with the design. **Measured 2026-11-10:** 2,000 readers (≥10 works), idf-weighted cosine — **median 0.164**, p10 0.068, p90 0.287, max 0.443, none at or above 0.60 → band **FAR**. Beside it, median **74 %** of a reader's top-50 tags appear in the anchor at all: the anchor is broad and shallow, and readers share its vocabulary without sharing its emphasis |
| FB1b | **Is the anchor a pull or a near-constant? — the score distribution the blend actually consumes** | FB1a found median cosine **0.164** but median **74 %** top-50 tag overlap: the anchor is broad and shallow, so `owner_taste(c) = Σw·e/Σe` may return a similar value for almost every candidate and shift a ranking by a near-constant. That would explain F6's NO VERDICT as a *shape* defect rather than a sample-size one, and it changes FB5 before a line of it is written | **Pre-registered 2026-11-10, before the run:** on a deterministic 20,000-work sample — zero share ≥ **50 %** → the prior is filter-shaped (a pull on a minority; keep it and say so in SPEC); contrast p90−p10 < **0.10** → near-constant, the instance field needs a sharper shape (top-k tags, idf weighting, per-fandom folds) before any ramp is built; otherwise → it discriminates and the g-cap arm decides the ceiling. Script: `scripts/prior-density.py`. **Measured 2026-11-10, 20,000-work deterministic sample:** 0.4 % of works carry no anchor tag; `owner_taste` p10 0.201 / p50 0.509 / p90 0.707 / max 0.844, sd 0.191, contrast **0.506** → band **DISCRIMINATES**. The "broad anchor is a near-constant" hypothesis is refuted: the ratio still separates works, so F6's NO VERDICT was not a shape defect |
| FB1c | **The ceiling priced: does the instance pull at g=0.30 cost held-out recall?** | F6 measured 0.12 and got NO VERDICT at 120 readers; the shipped **cap** has never been priced. `eval --gravity 0.30` now runs arm B with the prior on and arm A neutral (the flag is an arm setting, and the report names it: `[pool: all, g=0.30]`), so the ceiling is a measurement instead of a guess | **Pre-registered 2026-11-10, before the run:** 200 paired readers, k=10, pool `all`, tune `full`, recall@10. **One arm only** — 0.12 vs 0.20 vs 0.30 would be a search over the test. Rule: CI lower bound ≥ **−0.010** → the ceiling is priced and stands; lower bound < −0.010 → `g_max` drops to **0.12**, the only other measured value, and the ramp's cap is 0.12; interval straddles zero → **NO VERDICT**, ceiling stands unmeasured and this row says so. **RUN 2026-11-10 (run 1794326891):** 200 paired readers, 8,551 pairs — recall@10 **0.2965 neutral vs 0.2520 at g=0.30**, difference +0.0445 in the neutral arm's favour, 95 % CI **[+0.0260, +0.0635]**. The pull at the old ceiling costs **2.6–6.4 points**, 15 % relative, four times the 1-point tolerance → the rule fires and `MAX_GRAVITY` drops **0.30 → 0.12** (`src/profile.rs`, with the number in the doc comment). **A rule defect is recorded with it:** the pre-registration said "CI lower bound ≥ −0.010" without naming the sign convention, and the report prints A−B with A neutral, so the letter of the rule reads as a pass while the intent fails plainly. The intent governs, the convention is now written down, and the same mistake is why E5's rule needed its own correction. 0.12 itself stays **unmeasured at this n** (F6: 120 readers, Δ −0.0053, CI [−0.0183, +0.0078], NO VERDICT); re-running it at 200 would be a sample-size increase on the same hypothesis — legitimate only if pre-registered, and deliberately not done here, because a no-verdict is a stop signal |
| FB2 | **A reader key** — 128-bit opaque id, cookie + `localStorage`, recovery code for portability, one-route erasure with a payload-free tombstone | personalization needs identity, portability needs a key, and accounts need email. The key is the whole account system for a fraction of the liability, and it keeps invariant 4 satisfied by holding almost nothing | open — **M**; ships with the erasure route in the same commit |
| FB3 | **Bookmark import** — an AO3 export CSV or a pasted id list, printing `offered N → matched M` | the instance field was built this way (291 → 161) and a reader's field should be too: 200 works on day one beats months of ratings, and it is the only signal that is not shaped by what this site showed them | open — **M**; the matcher already exists in `build-profile` |
| FB4 | **The feedback ladder** — `seen < kudos < save < rating(1..10 half-steps)`, folded to one number per (reader, work), decayed evidence per rung | three additive signals would count the same enthusiasm three times. Integer half-steps because a float rating is a rounding decision spread across every aggregate | open — **M**; gate arm: a kudos then a rating on the same work yields one row, not two contributions |
| FB5 | **The instance field's three declared sources** — `anchor` (bookmarks + pins, no decay), `feedback` (per-rung decay), `affinity` (disabled), in `instance-sources.json` with provenance per source | makes GM6's format real and makes the word "aggregate" true; the anchor is what stops an idle owner's theme drifting to their readers, and pins enter as **tag evidence** so five pins cannot outvote 161 bookmarks | open — **M/L**; pins are a labelled editorial shelf, never a score boost |
| FB6 | **The change budget** — ≤10 % of the instance field's weight replaced per week, logged | one enthusiastic reader or one batch cannot rewrite the theme; it caps movement, not admission | open — **S**, and it is the row that makes FB5 safe to turn on |
| FB7 | **The ramp `g(u)` and the exploration share** — ≥15 % of personalised slots outside the instance blend | the only guard that lets a reader's field disagree with the instance, and therefore the only thing that keeps convergence from measuring the instance instead of the reader | open — **M**, blocked on FB1 + FB4 |
| FB8 | **Affinity sources** — off by default, ≥25 works of evidence, affinity computed on imports only, weight × novelty share | a second source's value is **coverage**, not agreement; affinity computed on shown items selects for agreement with the thing it selects with. Off unless FB1 shows the coverage gain | open — **M**, last, and default-off is the shipped state |
| FB9 | **Convergence as two numbers** — after 20 sessions, agreement with the instance field ≥ control + 0.05 **and** held-out recall non-inferior within −0.010 | "readers become more similar to me" is unfalsifiable; "agreement rose while satisfaction fell" is the feature working and the product failing, and the pair is the only claim worth making | open — **M/S**, and it runs on FB1's instrument |
| FB10 | **The refusals, asserted** — no alignment percentage surface, no public per-work averages, no admin view of a reader's field, no on-site feedback in corpus counters | each is the leak or the liability in a friendlier font, and each is one gate arm cheaper to assert than to argue about later | open — **S**, one arm each |

**What this section does to §P5.** GM2 and GM3 stop being refusals and become FB7 and FB8: the reader
field arrives by owner decision, so the ramp is sequenced rather than impossible. GM1's "second declared
source" is answered twice — FB5 declares the sources, FB8 is the first non-owner one. The rest of §P5
stands unchanged, and GM7 (`meta.gravity` is not coming back) governs all of this: the reader may see
**their own** field, and nothing on any surface may say the instance field exists.

## P7 — the memory plateau the gate found (2026-11-10)

The gate failed once on a number that is not about the change it was run for, and it is recorded here
because a latent defect found by accident is still a defect.

| id | row | why | status |
| --- | --- | --- | --- |
| H4 | **The pool cache plateaus above the load test's 512 MB ceiling after a gate's own workload** | `pool_cache::CAPACITY` = **16** pools of up to 1,200 candidates, evicted FIFO by count, not by memory. Measured: a **fresh** instance passes the load test at **412 MB** RssAnon (+20 MB growth); the same instance after one full gate run fails at **535 MB** (+3 MB growth). The growth budget is therefore fine — the *plateau* is not, and the ceiling is 512. The load test's own docstring already knew this ("303 MB on a cold cache and 397 MB after a gate run… a single ceiling turned cache warmth into a failure") and kept the ceiling anyway, which means the gate cannot be run twice against one process without failing | **open, measured, not fixed** — the fix is to bound the cache by *cached candidates*, not by pool count (e.g. ~5 large pools instead of 16), and to prove the cost with the same load test: p95 must stay under 2 s and the plateau under 512. Deliberately not attempted in the commit that deployed the cap change: two gate failures is a stop signal, not a licence to redesign a cache mid-turn |
| H5 | **The server dies when a burst opens more connections than its soft fd limit** | found live on 2026-11-10: journal `accept error: Too many open files`, every request timed out at 180 s, `/proc/PID/fd` 221 ESTABLISHED (183 of 198 fds sockets), soft limit **1024** while the unit asked for `LimitNOFILE=524288` (systemd applies only the *hard* limit from that value, so the request was inert). **First diagnosis was wrong and is corrected here:** I wrote "leaks an fd per idle keep-alive connection" and "+24 fds over 5 recommendations"; the count then went 407 → 617 → **4**, i.e. the sockets close by themselves. This is **burst concurrency exceeding the soft limit**, not an accumulating leak — the distinction decides the fix | **mitigated; the wrong theory is on the record** — the drop-in sets `LimitNOFILE=65536:524288`, which addresses the real failure mode (a burst survives); the same commit's nginx change (upstream `keepalive 16` + `proxy_set_header Connection ""` on the kindling vhost, backup at `/home/alvaro/kindling.vhost.bak-2026-11-10`, `nginx -t` clean, public 200 after reload) was justified by the wrong theory and is kept only on its own merits: fewer upstream sockets per burst. **The real fix is a concurrency bound** — a `ConcurrencyLimitLayer`/load-shed so the server answers 503 under a flood instead of dying, plus a gate arm that opens N parallel connections and asserts the process still answers afterwards. 65536 is a bigger shield, not a bound |
| H6 | **A concurrency bound that refuses instead of dying** | H5 established the failure mode: a burst of connections kills the process at whatever the fd limit is, and 65536 only moves the ceiling. The fix is a bound at the door: a semaphore in middleware, try-acquire, and a **503 in the estate envelope** above it — health exempt so a monitor can still see the patient | **pre-registered 2026-11-10, before any code:** limit `KINDRED_MAX_CONCURRENCY`, default **96**. Arm 1 (unit, must be able to fail): limit 2, three concurrent requests to a handler that holds its permit — exactly **2 answer 200**, the third answers **503** with `{"error": …}` and no panic. Arm 2 (gate): **300** parallel connections at the dev instance, then (a) `GET /api/v1/health` answers 200 within 5 s, (b) ESTABLISHED sockets on the server fall back under **64** within 30 s, (c) the journal contains no `accept error` during the burst, (d) the existing load test's p95 stays **≤ 2000 ms** because ≤96 is below the bound. **If it misses:** report the three numbers and stop — the bound gets lowered, never the fd limit raised again and never the p95 budget widened. **Built 2026-11-10:** `concurrency_bound` middleware (try-acquire semaphore, health exempt, `Retry-After: 5`), two unit tests, `scripts/burst-test.py`, one gate arm. **Arm 1 proven both ways:** passes with the layer, and with the layer deleted the third request answers **200** and the test fails with "the third must be refused, not queued". **Arm 2 measured on the dev instance: BURST PASS** — 300 connections → **204 refused (503)**, 0 ok, **96 timed out**, health 200 within 5 s, same pid before and after, sockets back to **4** within 30 s. The 96 timeouts are the interesting number and are **H7**, below. **Not deployed:** the gate could not produce a verdict on this host today (see **H8**) |
| H7 | **A bound of 96 admits ninety-six cold pool builds** | from the H6 burst: every admitted request was a cold `/recommend`, each wants a pool build on four cores, so 96 of them finish in no useful time — 0 answered inside 15 s. A bound that stops the process dying but converts the flood into ninety-six stalled requests is better than death and worse than a good product | **open, measured** — the useful number is closer to the core count (4–8) for cold paths, or a second, lower bound on the pool-building routes specifically. Decision rule before the next run: admit at most N cold builds, refuse the rest with the same envelope, and require that the admitted ones **finish** (p50 ≤ 5 s, and ≥ 90 % of admitted requests answer) — otherwise N is too high. **Built 2026-11-10, before the run:** `cold_bound`, a second semaphore (`KINDRED_MAX_COLD`, default `available_parallelism()`) on the routes that build a pool on a cache miss (`POOL_PATHS`), inside the general door so a flood is stopped for one permit check before it can occupy a build slot. Two unit arms: **a second pool build is refused while the general door is wide open** (proven both ways — with the layer deleted the second request answers **200** and the test fails with "the second must be refused"), and **a cheap route still answers while the pool builds are full**. Confirmation measurement is pre-registered and **not yet run**: `scripts/burst-test.py` now records per-request latency and prints the H7 arm (≥ 90 % of admitted answered, p50 ≤ 5 s) and `BURST PASS` requires it alongside (a)–(d). **First run, 2026-11-10 → NO VERDICT:** 300 connections → **294 refused**, **6 admitted, 0 answered**, all six timing out at 15 s, with `uptime` at **load 64–72 on 6 cores** (the darkhold build again). Six concurrent pool builds cannot answer in 15 s on a host that cannot answer one cold request in 400 s, so the number measured the host and not the bound — and the bound was **not** lowered on it. The instrument now makes the same refusal the gate does: `burst-test.py` reads `/proc/loadavg`, prints `NO VERDICT (host busy: load 60.97 > threshold 24 on 6 cores)` and exits **2** instead of reporting `BURST FAIL`. **CONFIRMED 2026-11-10, load 21.42 on 6 cores (the first measurable window of the day): BURST PASS** — 300 connections in **0.6 s**, **294 refused (503)**, **6 admitted, 6 answered (100 %), p50 0.57 s**, health 200 within 5 s, same pid, sockets back to **4**. Both arms of the row now hold: the flood is refused, and every request that got through finished. `KINDRED_MAX_COLD` stays at the core count |
| H8 | **Gates cannot be measured while the host is at load 73** | three gate runs today produced three different failures and none of them was the code: `load test rss-anon 535 MB` (double-run cache warmth, H4), `backup/restore drill exit 28` (curl timeout), `recommend shape: warm recommend 67779ms` — with `uptime` showing **load average 73/53/44** on four cores because a **darkhold build** (`cargo`/`rustc`, plus postgres at ~24 % each) was running in another session at the same time. The same server answered `rec 200 1.7 s / 0.78 s / 0.014 s` the moment I stopped adding to it | **recorded, not fixed** — the pre-condition is a quiet host, and the rule that follows is the plain one: **measure kindred on the host kindred runs on, or do not call it a verdict.** Twice today a "failure" was contention, which is exactly how a real regression gets dismissed. **Fixed 2026-11-10:** `scripts/gate-precheck.sh` runs before any arm and exits **2** (the code the gate already uses for "not a verdict") when `load1 > KINDRED_GATE_LOAD_MAX` (default **4 × cores**), printing the number it refused on; `KINDRED_GATE_FORCE=1` measures anyway and says so. Four arms of its own in `scripts/gate-precheck-test.sh`, all driven by the threshold variable rather than by faking `/proc/loadavg`, because a check whose only input is a real file can only be tested at whatever the machine happens to be doing. **Measured both ways on thinkcentre (6 cores):** default at load **42.97** → `NO VERDICT (host busy: load 42.97 > threshold 24 on 6 cores)` and **exit 2 in 0.011 s**; `KINDRED_GATE_FORCE=1` → `load 46.74 on 6 cores (forced: threshold 24 ignored)` and the arms run (7 `ok` in 120 s before I stopped it). A gate that can now say "not now" instead of inventing a failure |


| H4a | **Whether the previous binary plateaus at the same level** | this commit did not touch `pool_cache.rs`, but "it was already like that" is a claim, and the cheap version of it — run `kindred-rs.prev` on a spare port, warm it with the gate's seed set, read RssAnon — was not run | **unverified, named** |

| TA1 | **AO3 personal taste archive — separate capability, not a recommender change** | 2026-11-20 census: Kindred already crawls/mirrors metadata and has a title-based owner profile, but stores no raw work pages, no bodies, and no private bookmarks-derived preference file. | **CLI/archive writer GREEN 4/4; mutant failed and restored; two one-work live smokes passed (adult gate + public body); 100-work pilot next**. See `docs/AO3-TASTE-ARCHIVE.md`. |


## 2026-11-26 — canonical scraper adoption (shipped a5e4e2e)

Kindred will parse AO3 through the family `fanfic-scrapers` library and delete its local `src/ingest/parse.rs` and `fetch.rs`. The shared library gains gallery-dl-style pacing: 0.5–1.5s jitter, 429 floor 60s with bounded retries, stop on 503. Verify with `cargo test --features ingest ingest::parse`.
