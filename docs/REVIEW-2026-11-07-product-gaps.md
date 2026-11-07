# Review response — 2026-11-07 product review

A critical review of the spec was pasted in full. This is the disposition of every
claim in it, one line each, with the evidence that decided it: **accepted** (the
critique is right and something should change), **already done** (the critique
describes a gap that is closed, with the number that closes it), or **rejected**
(the critique is wrong about what the system does, or the fix is worse than the
problem).

The review was written from the spec, not from the running system, and that shows in
one direction repeatedly: several "missing" items exist and are measured. It also
shows in the other direction: the two sharpest problems it found are real and were
not recorded anywhere.

## Accepted — worth doing, now in the roadmap

| # | claim | why it holds | roadmap row |
| --- | --- | --- | --- |
| 1 | **Search is underspecified and probably bad** | True, and worse than the review knew: `Index::search` (src/index.rs:318) lowercases the query and does a substring match on **title and authors only**, walking `by_kudos`. No summary, no tags, no ranking beyond kudos order, no filters — while SPEC.md line 63 promised "title/author/summary, filters". The spec described a feature that was never built. | **R1** |
| 2 | **No Open Graph / Twitter cards, no canonical, no sitemap** | True. `pages::render` (src/pages.rs:350) rewrites `<title>` and nothing else; there is no `og:`/`twitter:`/`rel=canonical`/`sitemap.xml` anywhere in `src/`. For a site whose growth channel is a Discord or Tumblr link, a bare URL is the highest-cost omission per line of code. | **R2** |
| 3 | **No CORS on the API** | True — no `Access-Control-Allow-Origin` in the source. Fan developers are the cheapest distribution this product has. | **R2** |
| 4 | **No session taste; nothing to bring a visitor back** | True. There is no cookie, no localStorage of viewed works, no "new since you were last here". `?algo=` and `?tune=` make a *recommendation* shareable, which is the good half of this, but a visitor with no seed has nothing. | **R3** |
| 5 | **No constraint-driven "surprise me"** | True: `/surprise` exists but takes no constraints (words, rating, completion, unseen fandom). This is the antidote to popularity bias and it is one query away. | **R3** |
| 6 | **No pre-computed "interesting" lists** | True and cheap. The engine already ranks 116k works in-process; hidden gems (kudos/hits ratio at low hits), polarising works (engagement variance), and long-fic-of-the-month are build-time computations. | **R4** |
| 7 | **Gravity is inert at launch and the spec hides it in P0** | True, and the spec is the thing that should change. `profiles` holds 1 row, 3 works, 35 tags, every `evidence = 0`; `owner_taste(c) = Σw·e/Σe` is therefore 0 for every candidate. **Amended**: SPEC §6a now forces `g = 0` until the profile has ≥ 100 tags from ≥ 20 works, and says so on the page rather than shipping a coefficient that multiplies zero. | **F5 (amended)** |
| 8 | **No metrics or alerting** | Partly true. Structured JSON logs to stdout exist (every line has `timestamp`/`level`/`fields`/`target`), `/api/v1/health` reports `works`, `tags`, `state_db` mode. What is missing is anything that is *aggregated*: no request latency, no error rate, no pool-size distribution, no alert. | **R5** |
| 9 | **The front end is unspecified** | True of SPEC.md: "Svelte hydrates an HTML shell with inlined boot JSON" and nothing about what the boot JSON contains, no bundle budget, no accessibility statement. The *system* is better than the spec here — see "already done" below — but the spec should state the contract it relies on. | **R6** |

## Already done — the review's numbers are stale

| # | claim | the measurement |
| --- | --- | --- |
| 10 | "No caching strategy" | Three layers, all measured. The tag co-occurrence matrix is a 10 MB binary sidecar loaded inline (first `/neighbours` after a restart serves real lifts, no "computing" notice). The index is a 48 MB cache (`index-v1.json`), restart 16–22 s under load. The **pool cache** (`src/pool_cache.rs`, 16 entries FIFO, keyed on seed+cap+corpus) makes a second algorithm on the same seed cost **3–4 ms** against **403 ms** for the first. Recommendations are deliberately *not* cached: ranking is arithmetic, the pool is the expensive part. |
| 11 | "No rate limiting, 429 never says when it fires" | It fires: `state.limiter.check(&key)` in `recommend_inner` (src/api.rs:408), a fixed-window per-client-key limiter, `KINDRED_RATE_HOUR` 120 / `KINDRED_RATE_DAY` 1200, and it records only after an answer is produced so a 404 seed does not eat budget. **But the review's instinct was right where it matters**: it covers `/api/v1/recommend` only. The HTML `/recommend` and `/works/{id}` build the same pools and are unprotected. | 
| 12 | "No observability" | JSON logs to stdout with structured fields on every start/lifecycle event, plus `/api/v1/health` reporting `{ok, state_db, works, tags}`. See #8 for what is genuinely missing. |
| 13 | "SPA that breaks without JS" | Rejected as stated. Every page is server-rendered into `<div id="ssr">` and the gate asserts content over plain `curl` (no JS): the browser check reports `blurbs=20 … ssr-marker=0`, i.e. cards are present in the HTML before hydration and the SPA replaces them. |
| 14 | "Rerank parity tests are not user-facing, cut them" | Rejected. They gate the *browser* re-rank, which is the feature that lets a reader change algorithm without a round trip: `parity ok: 50 pools, 48 algorithm cases, spec version 2`. Cutting them would remove the only check that the same weights mean the same order in two languages. |
| 15 | "Cut `/about`, cut `POST /rerank`, fold `/fandoms` into home" | Rejected for now. `/about` is where the honesty contract is legible (what is not here, why nine pages answer 410); `POST /api/v1/rerank` is 20 lines and parity-gated; `/fandoms` is the only browse surface for 24,330 catalogue fandoms. None of these costs a reader anything. |

## Where the review is right about the product and the spec disagrees

The review's sharpest sentence is not in its list: *"the spec optimizes for the
operator's experience of building and running the system, not for a visitor's
experience of using it."* That is fair. Every success criterion in SPEC §7 is
measurable by the operator (gate passes, tests, latency percentiles); none is
measurable by a visitor (did a first-time visitor get a useful recommendation
without knowing what a seed is?).

Accepted as a framing change, not a feature: **R7** adds one visitor-path criterion
to §7 — a cold visitor with no seed reaches a work they open, from the home page, in
one click, and the page must say why it was recommended in a sentence. Both halves
are already implemented (`/` renders today's picks; `blocks_ssr` includes evidence);
what is missing is that nothing measures it from the visitor's side.

## Not accepted

* **"Owner gravity is 40% of the spec and should move to P1."** The section is 66 of
  185 lines (36%), so the number is roughly right — but it is not a feature
  description, it is the *constraint* that makes every other ranking honest: which
  surfaces may carry the prior, which must force `g = 0`, and what every response has
  to disclose. Cutting it would leave the gravity mechanism undescribed, which is how
  an invisible prior ships.
* **"The spec should answer 'why would I come here instead of AO3'."** It does, in
  §1 (AO3 is an archive optimised for retrieval, not discovery) — but the review is
  right that the answer lives in the problem statement and not in a goal. See **R7**.
* **"Defaults: gravity 0 until 100 tags / 20 works."** Accepted into the spec, but
  noted as a *ceiling* rather than a fix: today's profile is 35 tags from 3 works with
  zero evidence, so no threshold above zero changes what ships. The real work is
  F5 (rebuild the profile from bookmarks), and the threshold only stops the coefficient
  from looking meaningful before then.
