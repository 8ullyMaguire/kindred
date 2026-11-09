# What Kindred is, and everything it does

Kindred is a self-hosted, offline reader's companion for Archive of Our Own: a single Rust/Axum static binary that serves a 1.9 GB metadata mirror of 116,433 works and 3.95 million tag rows from SQLite, answering every page — recommendation, search, catalogue, feed and statistic — from that local mirror with no network call in any request path, no JavaScript framework on the server side, no database server and no Python or Node in production.

## The semantic axis

Every work also has a 384-dimension vector of its own title, summary and tags, computed offline by
`kindred-embed` (a 22.7 M-parameter MiniLM through candle, behind the `embed-model` feature) and
read by the server as a `.bin` table — the server links no model, and `strings kindred-rs | grep -ci
candle` is 0. A request leans on it with `&embed=<0..0.3>`; the ranking blends
`score' = (1−w)·score + w·cos(seed theme, work)` after gravity and before the floors, and MMR
diversifies on the same cosine when both works have a vector. Every answer reports `meta.embed`
(`applied`, `weight`, `hits`, `of`, or the reason it did not lean), `health.embed` reports coverage,
and the page says the lean in words with a link that removes it.

## Pages (server-rendered HTML)

- `/` — landing page, twelve hand-reasoned picks round-robin across four shelves (hidden gem, loved, longfic, fandom leaders), each with the number that put it there.
- `/works/{id}` — a work's own page: its AO3 metadata, its tags, its summary, and a recommendation list around it (degrades to the work alone with a named notice when the pool times out).
- `/recommend?seed=…` — recommendations for one work, with the algorithm, the gravity pull, the soft floors that bit and any degraded signals named. `&floor=tag:weight` ranks a tag down (never hides it), `&floors=off` strips the instance's floors, `&gravity=0` shows the neutral ranking, `&embed=0.2` leans on the text-embedding axis (and `&embed=0` removes it).
- `/search` — the full boolean query language over titles, authors, summaries and tags (field prefixes, ranges, `|`/`OR`, `&`/`AND`, `-`/`NOT`, parentheses, trailing-`*` prefixes), with sorting, facets and pagination.
- `/tags/{id}` — a tag's page: its works, its co-occurrence neighbours, its support.
- `/fandoms` — every fandom in the mirror with its work count.
- `/media` — AO3's media taxonomy as a browsable index.
- `/media/{media}/fandoms` — the fandoms inside one media, with AO3 work totals from the harvest catalogue.
- `/leaderboard` — the arena's Glicko leaderboard over stored comparisons.
- `/arena/vote` — two works side by side; a form POST records the preference as one row in
  `~/.cache/kindred-rs/arena-votes.jsonl`, and the page reports how many votes the arena has
  against the 30 it needs. Deliberately writes a file, never the read-only state DB.
- `/rank/{id}` — how one work's arena rating (mu, phi) moved across periods.
- `/underrated` — high kudos per thousand hits among works above a hit floor.
- `/neighbours?tag=…` — what a tag keeps company with (lift, NPMI, G²), and with `mode=repel` what it avoids; for a fandom it adds the fandom-level verdict over the freeform vocabulary.
- `/themes` — tag families: tags the recommender treats as one idea, grouped by co-occurrence rather than by hand.
- `/themes/{id}` — one tag family and its members.
- `/surprise` — a random work the reader can constrain by `max_words`, `min_words`, `rating`, `complete`, `not_fandom` and `hide` (30-work session history, forgettable in one click).
- `/today` — one work per day, identical for every visitor, seeded by hash of mirror version and date.
- `/room?fandom=…` — the median work of a fandom: median words, kudos and hits, plus the work nearest them; unknown fandoms are refused by name.
- `/opposing?seed=…&min_shared=3` — works read by the same people but built from different tags, ranked by shared readers then by fewest tags in common.
- `/mix?like=…&unlike=…` — more like this, less like that, ranked by the difference of the work's rank in two recommendation pools.
- `/path` and `/path/{id}` — a reading path: start at one work and follow the strongest recommendation step by step.
- `/author?name=…` — one author's shelf from the mirror.
- `/authors/similar?...` — authors whose readers overlap, as JSON on both the HTML and API paths.
- `/mirror` — mirror status: version, work and tag counts, reload history, ingest bookkeeping.
- `/stats` — the mirror in numbers as hand-written server-side SVG histograms (zero JavaScript).
- `/eval` — the last held-out evaluation: recall@k, nDCG, coverage, readers, held-out count.
- `/disagree` — where two algorithms disagree on the same seed, side by side.
- `/about` — what the site is, what it mirrors, and what it refuses to claim.
- `/feed/shelf/{name}.xml` — RSS for each computed shelf, built from the precomputed sidecar.
- `/feed/seed?seed=…&algo=…&n=…` — RSS for a seed work's recommendations under a named profile.
- `/feed/tags/{file}` — RSS over tag-based lists, each item pointing at its canonical tag page.
- `/feed.opml` — OPML of every feed the site actually answers, with absolute URLs.
- `/sitemap.xml` — the ten paths the findability policy declares indexable, with `lastmod` naming the mirror.
- `/robots.txt` — per-path crawl policy: index what the site computes, noindex what it mirrors.
- `/healthz` — liveness for the reverse proxy.
- `/assets/{*path}` — the prebuilt SPA bundle and stylesheet (the SPA hydrates; every page above is server-rendered first).

## JSON API (`/api/v1`)

- `/recommend` — ranked works for a seed: algorithm profile, weights, per-item score and components, evidence, degraded signals, `budget_ms` and `over_budget`.
- `/search` — the same query language as `/search`, answering JSON with ranking mode and note.
- `/works` — bulk work lookup by id list.
- `/works/{id}` — one work's full record and tags.
- `/tags` and `/tags/{id}` — tag search and one tag's record with support.
- `/tags/suggest` — autocomplete over canonical tag names, so a filter can be typed correctly.
- `/fandoms` — fandoms with counts.
- `/authors/similar` — authors whose readers overlap.
- `/rerank` — re-rank a supplied candidate list under a named weight profile.
- `/rerank/spec` — the declarative weight-vector spec (v2) the whole ranking is defined by.
- `/arena/leaderboard` and `/arena/rank/{id}` — the stored arena ratings.
- `/stats` — corpus and index totals as JSON.
- `/mirror/status` — mirror identity, reload state and ingest bookkeeping.
- `/health` — `ok` (index loaded) and `warm` (pool exists) reported separately, plus search state, self-test, limiter budgets, per-algorithm ceilings and the kill list.

## Withdrawn on purpose (answer 410 with a reason, never a stub)

- `/arena`, `/choose`, `/my-ranking`, `/profile`, `/profiles`, `/skipped`, `/block`, `/new`, `/related`, `/algo`, `/crawl` and `/api/v1/taste` — the writer and identity surfaces the Go implementation had; they would need a decision about who owns ratings before they can mean anything again.

## Offline subcommands (build artefacts, never request-path work)

- `build-search` — builds the 505 MB FTS5 + tags snapshot every search surface answers from (169 s).
- `build-lists` — builds the four landing shelves with their sentences from the snapshot (18 s).
- `build-fandom-edges` — builds the fandom-level verdicts over the freeform vocabulary (1.5 s).
- `build-sitemap` — writes the sitemap from the index cache, naming the mirror it describes (0.67 s).
- `eval` — held-out evaluation with paired bootstrap and a NO-VERDICT rule below a measured floor.
- `arena-parity` — replays recorded arena comparisons against a copy of the state DB and refuses to continue if the ratings do not reproduce.
- `promote` — promotes a model or weighting only when a confidence interval says so.
- `version` — prints the build identity the binaries and headers carry.

## Writer (separate binary, `--features ingest`)

- `kindred-ingest` — the only process that opens the mirror read-write: fetches AO3 metadata, records every refusal with its reason, applies what it accepted, and rebuilds the search snapshot in `ExecStartPost`.
- `kindred-ingest.timer` — nightly at 04:30 ± 30 min with `--refresh-incomplete 200`; today AO3 answers scripted clients 418, so it records refusals and applies nothing.

## Operations and proofs

- `scripts/gate.sh` — the gate over every route, contract and policy above (156 checks on the dev instance, 157 on the public hostname); a feature with no check here is not done.
- `scripts/a11y.sh` — WCAG 2.1 AA audit: lang, one h1, main landmark, skip link, labelled controls, alt text, discernible links, `:focus-visible`, and palette contrast computed from the served CSS.
- `scripts/limit-drill.sh` — proves the rate limiter on a throwaway instance: free misses, charged hits, 429 with `Retry-After`, shared bucket.
- `scripts/load-test.py` — load and RSS test: ceiling 512 MB, growth under 120 MB during the run, and every response attributed to the mirror version that answered it.
- `scripts/version-mix-drill.sh` — proves the load test reports a mirror that MOVED mid-run rather than blending two versions.
- `scripts/backup-drill.sh` — restores a state-DB copy into a throwaway instance and fails if the two instances serve different mirrors.
- `scripts/prove_witems.py` — proves the work-page claims (W1–W5) from the server-rendered payload rather than from the API.
- `scripts/browser_check.sh` and `scripts/deploy.sh` — browser smoke check and the install-and-restart deploy path.

## Configuration (environment)

- `KINDRED_GRAVITY`, `KINDRED_GRAVITY_CAP` — how hard every surface pulls toward the owner's taste (default 0.12, cap 0.30).
- `KINDRED_ALGO_KILL` — disables named algorithm profiles; a typo is a startup error, not a silent no-op.
- `KINDRED_PAGE_RATE_HOUR`, `KINDRED_PAGE_RATE_DAY` — the HTML page budget (1200/h, 20000/day).
- `KINDRED_RELOAD_POLL_SECS`, `KINDRED_RELOAD_STABLE_SECS`, `KINDRED_RELOAD_MIN_GAP_SECS` — how the running server notices the mirror moved.
- `KINDRED_SEARCH_DB`, `KINDRED_LISTS`, `KINDRED_FANDOM_EDGES`, `KINDRED_WEB_DIR` — where the sidecars and the SPA bundle live.
- **Soft floors** — a tag the instance or the reader ranks away rather than bans: `KINDRED_FLOORS="gore=0.15,non-con=0.2"` (or `--floor`, or `&floor=` per request). Multiplicative, capped at 0.50 per floor and 0.60 together, reported in every answer's `meta.floors`, and removable with `&floors=off`. Data, not a rebuild.
