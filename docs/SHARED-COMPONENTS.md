# Shared components across darkhold, ficnexus, ascend and kindred

Owner direction, 2026-11-07: *"share components between darkhold, ficnexus, ascend and
kindred for shared functionality to reduce duplicate code and effort."*

This file is the inventory: what is genuinely the same thing in four products, where it
lives today, and what is deliberately **not** shared. It follows the estate programme
(`~/secondbrain/10-Projects/polaris-estate-programme.md`) and its two decisions:
**ADR 0002 one stack** — Rust/Axum services, SvelteKit adapter-static frontends — and
**ADR 0001 component vs platform**, which is the boundary that says a shared *library*
is fine and shared *state* is not.

## The rule that decides every row

A component is shared when **both products would otherwise write the same code and
would have to agree anyway**. It is not shared when the two implementations only look
alike: a ranking function that agrees on the formula but not on the inputs is two
functions, and a "shared" module that grows a `product: Product` parameter is a
framework, which is the thing ADR 0001 refuses.

Three hard boundaries:

1. **No shared database, no shared schema.** Each product owns its stores (darkhold and
   ficnexus on PostgreSQL, kindred on its mirror + state SQLite, ascend on its own).
   Sharing a row is how a component becomes a platform.
2. **No shared process.** One bug in `suki` must not take down `darkhold`; the same
   applies to these four. Shared crates are linked in, not called over the wire.
3. **Kindred's dependency budget is part of the shared-crate design.** The mission's
   constraint is "no new runtime dependency — cargo + a static binary only", so any
   crate kindred links must itself be `serde`/`axum`-shaped and must not pull in a
   server, a Python or Node runtime, or a second database driver. A shared crate that
   forces `sqlx` + `tokio-postgres` into kindred is not available to kindred; it is
   available to the other three.

## The inventory

| # | component | exists today | donor | consumers | shape it should ship as |
| --- | --- | --- | --- | --- | --- |
| 1 | Error envelope + cursor paging | `polaris-core` 0.2.0 (`/api/**` error shape every list uses) | already shared | kindred's `/api/v1` errors are hand-rolled in `src/error.rs` | adopt `polaris-core` in kindred; no new crate |
| 2 | Ranking metrics: nDCG@k, recall@k, precision, MAP, overlap, parity report | `polaris-eval` (moved verbatim from `darkhold/crates/taste`) | already shared | kindred's `src/eval.rs` re-implements recall@k (readers, held-out, paired bootstrap) | kindred calls `polaris-eval` for the metric; **the paired bootstrap CI is the missing half** — add it to `polaris-eval` so all four share one NO-VERDICT rule |
| 3 | Association statistics: lift, NPMI, G², Dirichlet shrinkage, under-powered rule | kindred `src/assoc_stats.rs` + `tests/assoc_stats_test.rs` (6 tests) | **kindred** | darkhold's tag-affinity surfaces, ascend's related-tags, ficnexus's "more like this archive" | `polaris-assoc` — pure functions over counts, no DB handle, so each product feeds it its own |
| 4 | Diversity rerank (MMR) + declarative weight profiles | kindred `src/mmr.rs`, `src/tune.rs` (`ALGORITHMS`, 8 profiles, `&w.` overrides) | **kindred** | darkhold's discovery ranking, ascend | `polaris-rank` — score-vector in, order out; profiles as data (JSON), mirrored in each frontend for parity |
| 5 | Paired bootstrap with a decision rule ("NO VERDICT" instead of a fake winner) | kindred `src/eval.rs` | **kindred** | every A/B in the estate, including darkhold's parity harness | folded into `polaris-eval` (see #2) |
| 6 | Glicko-2 / rating maths | kindred `src/glicko.rs` (278 lines, pinned to Glickman's worked example) | **kindred** | darkhold's vote store, ascend's arena | `polaris-rating` — periods in, ratings out |
| 7 | In-process token-bucket limiter (+ `Retry-After`) | kindred `src/limiter` usage, ficnexus `src/limiter` (11 hits) | ficnexus | all four | `polaris-limits` |
| 8 | Conditional requests: weak ETag, 304, security headers | kindred `src/api.rs` (body hash for pages, structural for JSON) | **kindred** | all four | `polaris-http` — axum middleware, no state |
| 9 | AO3/OTW markup extraction (`li.work.blurb`, `h4.heading`, `ul.tags.commas`, `dl.stats`) | ficnexus `crates/scrapers/src/sites/ao3.rs` — crate `fanfic-scrapers` 0.10.0, **AGPL-3.0-or-later**, deps `reqwest`+`primp`+`tokio`+`scraper` | **ficnexus** (and `kindling`, see below) | whoever ends up harvesting, per ROADMAP I1 | **read the licence before linking**: AGPL is fine for a self-hosted estate that publishes its own source, and it is a decision to record rather than discover. The dependency weight is also real: `reqwest` + `primp` in a binary whose selling point is "one static binary and no network in the request path" — legal, but it must stay in the ingest verb, never in the server |
| 10 | Work card / blurb rendering, tag lists, clamped text, dialog, combobox | darkhold `frontend/src/lib/components/` (`ClampedText`, `Combobox`, `Dialog`, `ContinueReadingBanner`, …) | **darkhold** | kindred's Svelte app, ascend's frontend | `@polaris/ui` (Svelte package) — components only, per-site palettes stay |
| 11 | Estate chrome (topbar/nav injection) | `estate-chrome.conf`, rendered from `estate.toml` | already shared at nginx | all sites | unchanged — and note the measured cost in kindred: `sub_filter` makes HTML uncacheable, recorded in ROADMAP R11 |

## The harvester is the gap this inventory did not expect

Measured on the host: the mirror is written by **kindling** — Python/Flask, gunicorn,
unit `kindling.service`, `127.0.0.1:8082`, holding `ao3_metadata.db` open read-write
(1.9 GB, mtime today). kindred reads the same file read-only. So the estate already has
a harvester, in the tier ADR 0002 calls `convert`, and nothing schedules it
(`crontab -l` has no entry; `api.py` itself notes "the cron is a mirror endpoint nobody
checks").

That makes the sharing question sharper than "write one parser":

| option | what it costs | what it buys |
| --- | --- | --- |
| keep kindling as the writer, share nothing new | one more Python service to maintain; kindred reloads from its output | zero new ingest code; the port keeps its dependency budget intact |
| kindred takes over harvesting using `fanfic-scrapers` | AGPL + `reqwest` linked into the port; kindling's harvester is retired | one fewer runtime, one writer, one freshness story |
| a third shared harvester crate all four use | a new service nobody asked for | only worth it if a third product needs AO3 metadata, and today none does |

The recommendation is the second row *if and only if* I1 is decided that way; the third
row is the one this estate has repeatedly regretted. What must not happen is the fourth
option: kindling keeps writing while a port-side ingest also writes "just for new
works".

## Not shared, on purpose

| thing | why |
| --- | --- |
| Databases, schemas, migrations | ADR 0001: component, not platform. kindred reads a mirror it does not own; darkhold and ficnexus own PostgreSQL schemas that are already different |
| The corpus harvester itself | darkhold/fiçnexus scrape for *content*; kindred's ingest wants *metadata* at a different cadence and with a different failure budget. Share the parser (#9), not the scheduler |
| Auth / identity | `polaris-id` and `polaris-oidc-client` exist and are shared where it matters; kindred has no accounts by design (P3, out of scope) |
| Palettes, tokens per site | ADR 0002, point 2: one framework is not one look |
| The arena / vote store | kindred refuses writes (W6); darkhold has a real vote store. Sharing the *rating maths* (#6) is right; sharing the store would import a writer into a reader |

## The order to do it in

Sharing is cheapest where the donor is already a pure function and the consumer is
already written:

1. **#9 the AO3 parser** — the live mirror needs it, and a second parser is the worst
   duplication available: two readings of one archive that disagree on one selector
   produce two different corpora.
2. **#1 `polaris-core`** — kindred's error envelope is already the same shape; adopting
   the crate is a delete, not a build.
3. **#2/#5 ranking metrics + the decision rule** — `polaris-eval` exists; kindred's
   `eval.rs` should call it and contribute the paired bootstrap back.
4. **#3/#4/#6 assoc, rank, rating** — three pure-function crates out of kindred, each
   with its existing tests moved verbatim (the way `polaris-eval` was moved from
   darkhold: code unchanged, only its home).
5. **#7/#8 limiter and HTTP** — smallest, most mechanical, and both are already
   duplicated twice.
6. **#10 `@polaris/ui`** — the frontend is where the eventual `svelte-check`/build
   surface is largest, so it goes last and starts with two components, not twelve.

## What "done" means here

Not "the crate exists". Done is: the donor's tests move with the code and still pass in
the new home; the consumer deletes its copy in the same commit, so there is never a
moment with two implementations; and each consumer has a gate check that fails if it
starts carrying its own copy again (a `grep -r` for the function name outside the
crate is enough, and a grep that has been seen to fire).

## 2026-11-10 — the reversal: kindred is the donor, not the consumer

This document was written as a wish list of things kindred might adopt. The estate programme has since
measured the direction of travel and it runs the other way: **kindred is the only site in the estate with
a candidate generator, a signal contract where absence is named, soft floors, and an eval harness with a
decision rule** — and five of six estate surfaces are not on any index at all.

The extraction is planned, not started, and it lives in two places:

- **`~/secondbrain/10-Projects/polaris-estate-programme.md` §Wave 3C** — queue row 17
  (`polaris-candidates`), the donor table (what is portable, in lines, and why), the four artefacts
  (`DISCOVERY-CONTRACT.md`, the crate, `discovery-index v1`, `polaris-eval`), the fit ranking across
  darkhold / suki / stash-box / orbital, and the refusals.
- **`docs/ROADMAP.md` §"kindred as the estate's discovery donor"** — kindred's rows K1–K8, with K1
  (pool recall) blocking everything.

Two things this changes here. First, the inventory above is not the priority: the highest-value shared
artefact in kindred is not a crate kindred adopts, it is the **pool + floors + MMR + eval** kindred
already runs. Second, the estate's `polaris-gravity` is a *different noun* from kindred's prior — a
reader's dial, visible and settable, against an admin's taste that ships silent. Kindred declares
`gravity_dial = "off"` (K8) so no future adopter wires one into the other by name-matching.

**Added 2026-11-10 — the estate model changes what can be shared, not what is adopted.** `~/secondbrain/10-Projects/gravity-model.md`
makes `polaris-taste-source` the estate's implementation of declared sources, decay and a fold with
provenance. Kindred keeps its refusal of that crate (§Wave 3C: donor, not consumer) but adopts its
**declaration format** as data — a `{source, weight, provenance}` sidecar (roadmap GM6) — so a fold
that later becomes shared is shared as a noun and an interface rather than as a dependency. In the
other direction, kindred's instance field currently has **one declared source** (the operator's own
161 works), which is a fold of length one; SPEC §6a-bis says so plainly instead of calling it an
aggregate, and GM1 is the row that would make the word true.

## What the extraction actually did — 2026-11-10

The plan above is now half-executed, and the half that stopped is the more interesting one.

**Built and adopted.** `polaris-candidates` 0.1 sits at `~/code/polaris-candidates` (31 tests) and kindred
calls it for the pool union, both capped convex blends and MMR; adoption was accepted by deletion, with
`eval --parity` proving byte-identical top-10 across 40 seeds between the pre-adoption tree and HEAD.
`polaris-eval::paired` (7 tests) owns the paired bootstrap and its NO-VERDICT rules, with kindred's
`eval::bootstrap_ci` delegating and `tests/eval_parity_test.rs` as the proof.

**Stopped, on a number.** Pool recall over 200 readers and 9,331 held-out pairs: **0.4772** reachable,
of which **83% is the collaborative source** and only **6.3%** is tags (`only` 0.01%). Collaborative
reach is partly a restatement of the metric, so the honest figure for content-based discovery is 6%.
Publishing `compose` as a recommended recipe now would hand every adopter a union whose content arm
barely reaches anything. The crate stays a library of correct pieces; the recipe waits for a diagnosis.

**Consequence for this document's own premise.** "Share the nouns and interfaces" is right, and the two
nouns that are ready to travel are the *sidecar pattern* (`docs/DISCOVERY-INDEX.md`) and the *paired
eval*. Both carry no AO3 assumptions. `compose`, `floor` and `Profile` do carry them, thinly, and a site
that adopts them today inherits kindred's 6% without inheriting the measurement that says so.

