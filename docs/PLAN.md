# Kindred Rust port — PLAN

Written 2026-11-07, before P0 code. Every step ends in a command whose output is
the acceptance test. A step found wrong is fixed here in the same commit as the
code.

Repo: `~/code-local/rust/kindred` (work), build on thinkcentre.
Binary: `kindred-rs`. Web: `web/` (Svelte 5 + Vite, adapter-free static build).

---

## Step 0 — scaffold

Files:

```
Cargo.toml
src/main.rs
src/config.rs
src/error.rs
src/corpus.rs
src/index.rs
src/model.rs
src/tune.rs
src/mmr.rs
src/signals.rs
src/engine.rs
src/rerank.rs
src/api.rs
src/pages.rs
src/assets.rs
tests/fixture.rs
tests/api_test.rs
tests/engine_test.rs
tests/rerank_parity.rs
web/…
```

`Cargo.toml` (versions present in the thinkcentre cargo cache, so `--offline`
builds):

```toml
[package]
name = "kindred-rs"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "kindred-rs"
path = "src/main.rs"

[dependencies]
axum = { version = "0.8", features = ["macros"] }
tokio = { version = "1.53", features = ["full"] }
rusqlite = { version = "0.32", features = ["bundled"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tower-http = { version = "0.6", features = ["compression-gzip", "compression-br", "trace", "set-header"] }
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter", "json"] }
thiserror = "2"
anyhow = "1"
```

Verify: `cargo build --offline` → `Finished dev profile`.

## Step 1 — config

`Config::from_env()` reads `KINDRED_CORPUS`, `KINDRED_LISTEN`, `KINDRED_WEB_DIR`,
`KINDRED_MODE` (full|lite), `KINDRED_RATE_HOUR|DAY`, `KINDRED_MAX_RESULTS`,
`KINDRED_POOL_CAP`, `KINDRED_SECRET`, `KINDRED_DEBUG`. Validation rules:

- corpus path exists and contains a file;
- `1 <= max_results <= pool_cap <= 5000`;
- `rate_hour`, `rate_day` positive integers;
- `mode` is `full` or `lite`;
- `secret` non-empty and not `dev-only-change-me` unless `debug`.

`--preflight` prints the resolved config, opens the corpus read-only, runs one
recommend, and exits 0/1.

Verify: `KINDRED_MAX_RESULTS=900 KINDRED_POOL_CAP=100 ./target/debug/kindred-rs --preflight`
→ exit 1, message naming both values.

## Step 2 — corpus

`Corpus` owns `Vec<Mutex<Connection>>` (4 connections), opened
`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX` with `PRAGMA query_only=ON`,
`PRAGMA busy_timeout=5000`. No other module constructs a `Connection`.

Queries (all prepared per call):

- `work(id)` → `works` row + `work_tags JOIN tags` + `work_authors`.
- `works_by_tag(tag, limit, offset)` ordered by kudos desc, id asc.
- `works_by_ids(ids)`.
- `search(q, limit, offset)` → `title LIKE ?1 OR authors LIKE ?1 OR summary LIKE ?1`
  ordered by kudos desc.
- `tag(id)`, `tag_by_name(name)`, `tags_prefix(q, limit)`.
- `seed_tags(id)` rarest-first via index df.
- `pool_by_tags(tag_ids, limit)` → `GROUP BY work_id ORDER BY COUNT(*) DESC`.
- `pool_by_conbkmkrs(seed, limit)` → two joins on `user_work_interactions`.
- `candidate_rows(ids)` → work rows for scoring.
- `tags_for_works(ids)` → `(work_id, tag_id)` pairs.
- `cooccur(tag_ids, limit)` → `(tag_b, count)`.
- `max_updated()`, `counts()`.

Verify: `cargo test corpus_reads_fixture` → green.

## Step 3 — index (startup artifacts) + readiness

`Index` loads once at startup on a blocking thread:

- `df: Vec<u32>` indexed by tag id (one `GROUP BY tag_id` scan of `work_tags`);
- `total_works`, `total_tags`, `total_interactions`;
- `mirror_version` = `{max(last_updated)}@{total_works}`;
- `fandoms`: stream `tags`, keep names with df ≥ 200 that pass
  `fandom::is_fandom(name)`, sorted by count desc (cap 500).

`AppState.ready: AtomicBool` flips after `Index::load` returns. `/api/v1/health`
is 503 until then.

Verify on the host: start, immediately `curl -s -o /dev/null -w '%{http_code}' /api/v1/health`
→ `503`; after readiness → `200` with `index_loaded:true`.

## Step 4 — engine

`Engine::recommend(seed, Req)` as SPEC §6. Signals live in `signals.rs`; each
returns `Option<f64>`; `None` → skip + push to `degraded`. `tune.rs` holds
`Tune { name, weights: BTreeMap<&'static str, f64> }` with `full()`, `lite()`,
`validate_sum()`.

MMR in `mmr.rs`: `apply(items, k, lambda, jaccard)`; scores normalised by the
top score first (the measured bug fix).

Verify: `cargo test engine_` → seed excluded, evidence non-empty, degraded honest.

## Step 5 — rerank spec + interpreters

`rerank.spec.json`:

```json
{
  "version": 1,
  "fields": ["tag_overlap","neighbourhood","collab","popularity","quality","recency","length_fit"],
  "caps": { "popularity": 0.35 },
  "defaults": { "tag_overlap": 0.30, "neighbourhood": 0.22, "collab": 0.16,
                "popularity": 0.10, "quality": 0.08, "recency": 0.07, "length_fit": 0.07 },
  "tie_break": ["score","kudos","id"]
}
```

Rust (`rerank.rs`) and TS (`web/src/lib/rerank.ts`) both: score = Σ w·min(cap,f),
order by score desc then kudos desc then id asc. `tests/rerank_parity.rs`
generates pools in Rust, writes them as JSON fixtures; a `web` test (vitest or a
node script) reads the same fixtures and compares. CI runs both.

Verify: `cargo test rerank_` green, `node web/scripts/parity.mjs` → `parity ok: N pools`.

## Step 6 — HTTP surface

`api.rs` router under `/api/v1`; `pages.rs` page router; `assets.rs` serves
`web/dist` with a 1-year immutable cache for hashed files, no-cache for
`index.html`. Middleware: request id, `X-Kindred-Mirror-Version`, CSP,
`X-Content-Type-Options`, `Referrer-Policy`, compression.

Page routes build the same JSON the API returns, inject it as
`<script>window.__BOOT__ = {...}</script>` into `index.html`, and return HTML.

Verify: `curl -s localhost:8030/api/v1/health | jq .ok` → true; `curl -sI localhost:8030/api/v1/stats | grep -i x-kindred`.

## Step 7 — Svelte front end

Vite + Svelte 5. Files: `web/src/main.ts`, `App.svelte`, `lib/router.ts`,
`lib/api.ts`, `lib/format.ts`, `lib/rerank.ts`, `lib/filters.ts`,
`components/{Header,Footer,WorkBlurb,TagList,Stats,FilterSidebar,TunePanel,Evidence,ShowMore,Empty}.svelte`,
`routes/{Home,WorkRoute,TagRoute,SearchRoute,ResultsRoute,FandomsRoute,AboutRoute,NotFound}.svelte`,
`styles/kindred.css` derived from AO3 `site/2.0` (white, `#2a2a2a`, Georgia
headings, `#900` links, `1px solid #ddd` blurbs, `ul.tags.commas`).

Verify: `pnpm -C web build` → `web/dist/index.html` exists; `grep -c 'work blurb' web/dist/assets/*.js` ≥ 1.

## Step 8 — deploy beside production

```
rsync -a --exclude node_modules --exclude target ~/code-local/rust/kindred/ \
  thinkcentre:/home/alvaro/kindred-rs-build/
ssh thinkcentre 'cd ~/kindred-rs-build && TMPDIR=/home/alvaro/build-tmp \
  cargo build --release --offline'
ssh thinkcentre 'sudo install -m755 ~/kindred-rs-build/target/release/kindred-rs /usr/local/bin/kindred-rs.new \
  && sudo mv /usr/local/bin/kindred-rs.new /usr/local/bin/kindred-rs'
```

Unit `kindred-rs.service` (User=alvaro, 127.0.0.1:8030, `--web-dir`), nginx
`kindling-rs` on 8031 → 8030. Production 8009/8019 untouched.

Verify: `ssh thinkcentre 'curl -s http://127.0.0.1:8031/api/v1/stats | jq .totals'`,
`curl -s http://127.0.0.1:8019/healthz` still 200, `systemctl is-active kindred kindred-rs`.

## Step 9 — gate script

`scripts/gate.sh` runs: health matrix, 6 API endpoints, 8 page routes with the
AO3 class assertions, one recommend through the real corpus with seed exclusion,
`meta.degraded` printed, and a memory check. Exit non-zero on any failure, and
print `SKIPPED` (not pass) when the service is unreachable.

Verify: run it against 8031 → `GATE OK (n checks)`.
