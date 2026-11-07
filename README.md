# kindred-rs

A read-only reading companion over a local snapshot of the Archive of Our Own:
one static Rust binary (Axum) serving HTML + JSON, and a Svelte front end whose
visual grammar is AO3's own. This is the Rust port of `kindred` (Go); the Go
tree stays live until `docs/ROADMAP.md`'s parity table is complete.

## What it does

Paste an AO3 work URL or id. Kindred builds a candidate pool from the seed's
rarest tags, its tag neighbourhood and the works of readers who bookmarked it,
scores each candidate on seven weighted signals, diversifies with MMR, and
returns a list you can re-rank in the browser. Every item can show its own
evidence, and every result links back to AO3.

Nothing on the request path reaches the network. The corpus is opened
`SQLITE_OPEN_READ_ONLY` with `PRAGMA query_only`, and `src/corpus.rs` is the only
module that owns a connection.

## Quick start

```sh
# front end
cd web && pnpm install && pnpm build && cd ..

# server (corpus path is deployment-specific)
cargo run --release -- serve \
  --corpus /home/alvaro/kindling-data/ao3_metadata.db \
  --web-dir web/dist \
  --listen 127.0.0.1:8030

# or check the deployment inputs without starting a server
cargo run --release -- --preflight --corpus … --web-dir web/dist
```

The first request may be slow while the index loads (a full `works` scan, the
per-tag document-frequency table and the fandom list). During that window
`/api/v1/health` answers **503** with `Retry-After`; after it, `index_loaded:true`.

## API (v1)

| path | notes |
|---|---|
| `GET /api/v1/health` | 503 until the index is loaded |
| `GET /api/v1/stats` | totals, mirror, tune weights, stated limitations |
| `GET /api/v1/mirror/status` | version, newest work, size |
| `GET /api/v1/works/{id}` | work + grouped tags |
| `GET /api/v1/works?ids=1,2` | compact works (max 100) |
| `GET /api/v1/tags/{id}` | tag, support, works, related tags |
| `GET /api/v1/tags?q=` | prefix search (400 on empty) |
| `GET /api/v1/fandoms?limit=` | shape-derived fandom index |
| `GET /api/v1/search?q=` | titles + authors |
| `GET /api/v1/recommend?seed=&n=&tune=` | scored items with evidence |
| `POST /api/v1/recommend` | same, for long seed lists |
| `POST /api/v1/rerank` | stateless; `{pool, weights?, spec?}` |
| `GET /api/v1/rerank/spec` | the declarative re-rank spec |

Errors are `{"error":{"code":"INVALID_SEED","message":"…"}}`.

## Tunes

`full` (default), `lite` (Pi profile: no collab/quality/recency/length) and
`quality`. Weights live in `src/tune.rs` and in `rerank.spec.json`; both must sum
to 1.0, and a stored tune's scale IS the scale (a validator refuses 2.6).

## Signals

`tag_overlap` (idf-weighted Jaccard), `neighbourhood` (PMI votes, saturated),
`collab` (shared bookmarkers), `popularity`, `quality` (kudos per 1k words),
`recency` (parsed AO3 display dates, never string-compared), `length_fit`.
A signal that cannot run returns `None` and is named in `meta.degraded`; it is
never scored as zero. `embedding` and `als` are named there because the port does
not implement them.

## Gates

```sh
cargo test                      # 25 tests across lib + 4 integration targets
cd web && pnpm build && node scripts/parity.mjs   # spec parity, 50 pools
scripts/gate.sh http://127.0.0.1:8031             # live behaviour + AO3 markup
scripts/deploy.sh                                  # build on the host, install, gate
```

`gate.sh` exits **2** when it cannot reach the service: unreachable is not the
same as drifted, and a check that never fails is not a check.

## Layout

```
src/corpus.rs   the only SQLite owner (read-only)
src/index.rs    startup artefacts: works, df, tag names, fandoms, mirror version
src/engine.rs   pool assembly, scoring, MMR, cards
src/signals.rs  pure signal functions, each returning Option<f64>
src/tune.rs     weights, presets, validation
src/rerank.rs   spec interpreter (Rust side)
src/api.rs      /api/v1 router, middleware, rate limit
src/pages.rs    HTML shell + server-rendered first paint + SSR blurbs
web/            Svelte 5 + Vite; rerank.ts equivalent lives in src/lib/rerank.js
docs/           SPEC, PLAN, ROADMAP
```

## Documentation

- `docs/SPEC.md` — goals, non-goals, interfaces, success criteria.
- `docs/PLAN.md` — the build plan, step by step, with the command that accepts each.
- `docs/ROADMAP.md` — P0 status, P1 parity table, blockers, archive criterion.
- `~/secondbrain/10-Projects/kindred/BRAINSTORM-2026-11-07-rust-port.md` — the
  design review this port answers, with the rejected alternatives.

## Licence

MIT for this code. Work metadata belongs to its authors and the Organization for
Transformative Works; Kindred is not affiliated with AO3.
