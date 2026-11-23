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

- ~~No ingest, crawl, harvest, or any write to the corpus.~~ **Reversed as a
  direction on 2026-11-07 (§6c): the mirror becomes live.** What survives from
  this bullet is the part that mattered: **the web tier stays read-only** and no
  request path may reach the network. Ingest is a separate process with its own
  database handle; it never adds a listener, a thread in the request path, or a
  wait into a page load.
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
  may not migrate it. **The content is no longer fixed** — §6c makes the mirror
  live, and the distinction is the whole compatibility rule: rows arrive and
  change, tables and columns do not. A harvester that wants a new column adds it
  additively in its own release, and the port keeps reading the columns it knows.
- Deploy host: thinkcentre. Bundle to `/home/alvaro/kindred-rs-web`, binary to
  `/usr/local/bin/kindred-rs`, listen `127.0.0.1:8030`, nginx `8031`.
  The production route (`kindred.polarisocial.xyz` → 8009 → 8019) is untouched
  until P1 exits.
- TMPDIR on the build host must be under `/` (the 4 GB `/tmp` tmpfs is too small
  for a release build).
- All times UTC. Dates in the mirror are AO3 display format (`07 Nov 2026`).
- **One owner per store.** `src/corpus.rs` is the only opener of the corpus, and the corpus is
  read-only from this binary. Reader feedback introduces the first *mutable* store
  (`docs/FEEDBACK.md` §10): it lives in its own directory, is owned by exactly one module, and the two
  stores never read each other. This is an amendment, not an exception — "corpus.rs is the only SQLite
  owner" survives because the feedback log is not the corpus.

## 5. Interfaces

### Pages (HTML, `text/html`)

| path | content |
|---|---|
| `/` | search + seed form, corpus facts, example seeds |
| `/search?q=&page=&sort=` | **shipped:** FTS5 over title/authors/summary with bm25, six tag types with comparators and ranges, calendar windows, `-`/`!`/`NOT` negation, `\|`/`OR`, parentheses, field groups (`fandom:(a \| b)`) and trailing-`*` prefixes; the language and the SQL it becomes are `src/searchq.rs`, the snapshot is `src/search_db.rs` (505 MB, built by `kindred-rs build-search`, rebuilt as the ingest's post step). `sort=` accepts relevance/kudos/hits/bookmarks/words/updated. **Refused, named:** `sort=comments` (no column), `sort=posted` (no date), `crossover:` (no flag — write a fandom group), stemming (no porter tokeniser in the snapshot). Parity table and measurements in `docs/SEARCH.md` |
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

## 6a. The owner prior — applied silently, announceable on request

The site has one operator and a stated editorial position: discovery surfaces lean toward that
operator's taste. **How much is configurable and, since 2026-11-09, whether it is *announced* is a
separate, startup-only decision whose default is silence** (owner: "nothing should expose admin taste
or let users know about it, only docs").

A prior that is *legible* by default is a rigged recommendation presented as an objective one — that
was the 2026-11-08 position and it was wrong for this product. A prior that cannot be announced at all
is a prior nobody can audit. So both are supported, and the default is the quiet one.

**Who.** The owner is the AO3 handle `Leather_Release_9057` (13 works in the mirror). The taste
profile is the single row in the state DB's `profiles` table (`name = leather_release_9057`), with its
tag weights in `profile_tags_v2`.

**What.** A signal named `owner_taste`, scored per candidate as the evidence-weighted mean of the
owner profile's tag weights over the candidate's tags:

```
owner_taste(c) = Σ_{t ∈ tags(c)} w_t · e_t  /  Σ_{t ∈ tags(c)} e_t
```

where `w_t` is the profile weight and `e_t` its evidence (works behind that tag). A tag with no
evidence contributes weight 0, so a 1-work tag cannot outvote a 20-work tag. Candidates sharing no
profile tag score 0 rather than being dropped — the prior is a pull, not a filter.

**How much.** `g ∈ [0, 0.12]` is the coefficient in the active weight spec (`spec' = spec with
owner_taste = g`), configured by `KINDRED_GRAVITY` (default `0.12`) and per surface
(`KINDRED_GRAVITY_WORKS`, `KINDRED_GRAVITY_HOME`, …). There is **no request parameter**: `&gravity=`
is ignored and not echoed (it was removed in `b48da64`), because a request-scoped switch would let a
reader turn disclosure on and off and subtract the two answers.

- **Capped at 0.12**, enforced in config parsing. The cap was 0.30 until 2026-11-10, when it was
  measured: `eval --gravity 0.30` over 200 paired readers cost **4.45 points of recall@10** (0.2965
  neutral vs 0.2520 leaned, 95 % CI [+0.0260, +0.0635]) — four times the 1-point tolerance the
  pre-registered rule allowed. A cap that measurably breaks the ranker is a setting, not a cap
  (ROADMAP FB1c). 0.12 is the only value whose measurement does not exclude a small cost, and even
  that one returned NO VERDICT at 120 readers.
- `g = 0` is a supported, tested configuration: the site must work as a neutral recommender.

**Where it applies — measured, not asserted.** The prior is passed at **seven call sites**, and this
list is now the output of `grep -rn with_gravity src/` rather than a memory of what was intended
(2026-11-10):

| route | handler |
|---|---|
| `/recommend` | `pages::recommend_page` |
| `/works/{id}` | `pages::work_page` |
| `/api/v1/recommend` | `api::recommend_inner` |
| `/disagree` | `pages_extra::disagree_page` |
| `/mix` | `pages_extra::mix_page` |
| `/path` | `pages_extra::path_page` |
| `/feed/seed/{id}` | `pages_extra::feed_seed` |

**Where it does not, and the earlier version of this paragraph was wrong about it.** It claimed the
home feed, `/underrated`, `/surprise`, `/neighbours` and `/feed/*`. Measured: **none of them rank
through the engine.** `/` renders the precomputed shelves sidecar and the index counters, `/feed/shelf`
and `/feed/tag` serve lists, and `/underrated`/`/surprise`/`/neighbours` answer from the search
snapshot and the tag graph. That is a stronger fact than the claim it replaces — a reader's first page
carries no prior at all — and it is the reason invariant 6 is satisfied structurally rather than by a
coefficient. It was also omitted from the list: `/disagree` and `/mix`.

**Where it must NOT apply.** `/eval`, `/rank/{id}`, `/leaderboard`, `/mirror`, `/api/v1/arena/*`, and the
arena's candidate pairing. These measure or report; a prior inside them makes the site grade its own
homework. They force `g = 0` even when the environment sets one.

**Silence — the shipped default.** Nothing on a ranked surface names the prior: no `meta` field, no page
sentence, no URL knob, no `components` or `evidence` entry, no health field. What remains is:

- one `tracing::debug!` line per ranking, readable by the operator in the journal;
- `docs/` (this section), which is the only place the mechanism is described;
- the eval surface, which reports whether the prior was applied *to its own measurement* — it is a
  measurement surface, not a ranked answer.

Three guards make that a property rather than a promise:

| guard | what it proves |
|---|---|
| `scripts/gate.sh` G0 arms (5) | a ranked answer names none of *gravity*, *owner*, *taste*; `&gravity=` is ignored; the cap above 0.12 is a startup error |
| `tests/engine_test.rs::the_prior_moves_the_order` | the order differs at `g=0` and `g=0.30` **and** the serialised answer contains none of those three words — the prior is real and unnamed in one test |
| `meta.degraded` naming | when the profile is missing or below the evidence gate, the ranking runs neutral and the *degradation* is named (absence of a signal is never a silent zero) |

**The prior is gated on evidence, not on a coefficient.** `g` is forced to 0 until the profile has
**≥ 100 tags carrying non-zero evidence from ≥ 20 works**. Without that gate `owner_taste(c) = Σw·e/Σe`
is 0/0 for every candidate and the feature ships as a coefficient that multiplies nothing. The gate was
the precondition and it is met: `build-profile` derives the profile from the owner's own reading list
(a calibre export of 218 rated works plus the public "people who enjoyed X also enjoyed Y" posts),
matched into the mirror by title — **161 works matched from 291 offered, 2,581 tags, all with non-zero
evidence**, in a sidecar (`~/.cache/kindred-rs/owner-profile.json`) rebuilt offline. The request path
only reads it; the build prints `offered` beside `works` so the match rate is checkable rather than
implied.

**Announcement — opt-in, summary only, startup only.** `KINDRED_ANNOUNCE_PRIOR=1` is the only way to
make the prior visible. It is a boot-time decision, logged (`prior: silent` / `prior: announced`), and
when on it adds exactly:

```json
"prior": { "applied": true, "share": 0.12, "cap": 0.30 }
```

plus one sentence on the HTML surfaces ("ranked partly by the operator's taste"). It must never carry
the profile name, the tag list, a per-work contribution, or a per-work score — two requests differing by
one candidate would recover the profile's weights by subtraction, and that is the policy itself. A
summary is a fact about the ranking; a contribution is the profile.

**Status.** Silence is shipped and gated (`b48da64`, 2026-11-09). Announcement is **specified and not
built**: it is not a roadmap row because nobody has asked for it on a surface, and it must not be built
half-way. When it is built, both modes get a test and a gate arm in the same commit — a flag with one
tested branch is a flag that ships broken.

**Interaction with reader feedback (later).** The owner prior is for anonymous readers. A reader with
their own profile gets their own preference instead; the two never multiply. One profile shapes a
ranking, never two. The estate's `polaris-gravity` is the *reader's* dial and is a different noun: it
narrows the reader's own value and is designed to be visible and settable. Kindred declares
`gravity_dial = "off"` in its capabilities and its route refuses by name in code, because a
reader-facing dial wired into an admin prior re-exposes exactly what was removed.

## 6a-bis. The estate model (`gravity-model.md`) — adopted, diverged, refused

`~/secondbrain/10-Projects/gravity-model.md` (2026-11-10) is the authoritative definition of what
"gravity" means across the estate: **two fields, one blend**. An *instance field* per item, which is
the weighted fold of the **declared sources** the operator chose; a *reader field* per reader, which
is that reader's own learned taste with decay; and on every surface

```
rank_S(item, r) = (1 − g_S(u_r)) · local_S(item, r)  +  g_S(u_r) · instance(item)
g_S(u_r) = min(g_max_S, g_floor_S + g_slope_S · u_r)
```

That document wins where this one disagrees. So this section states, term by term, what kindred
already is, what it is not, and why. **The reader field and the ramp are no longer refused: they are
specified in `docs/FEEDBACK.md` (2026-11-10) and gated on a replay measurement that must run first.**
What follows is the state of this section before that decision, with the reversal marked. — because "we follow the estate model" written without the
differences is exactly the kind of claim that reads as compliance and behaves as drift.

**Aligned, and gated (no change needed).**

| model | kindred | proof |
|---|---|---|
| Invariant 1 — never disclosed | shipped 2026-11-09 (`b48da64`) and the reason this port reversed its earlier position | 5 G0 gate arms + `the_prior_moves_the_order` (different order at g=0 and g=0.30 **and** no "gravity"/"owner"/"taste" in the serialised answer) |
| Invariant 3 — no enumeration | there is no seed-less ranking route to walk: the prior is applied only inside `Engine::recommend`, which requires a seed | measured 2026-11-10 on the live service: `/recommend` (no seed) renders the note "Paste an AO3 work URL or a work id to start" with `items: []`; `/api/v1/recommend` (no seed) answers `400 BAD_REQUEST seed= is required`; `/recommend?sort=taste` is ignored and renders the same empty page. No `sort=taste`, no `for_you` without a seed. Gate arm pending (GM4) |
| Invariant 5 — ceiling keeps disagreement | `g ≤ 0.30`, a startup error above it | `KINDRED_GRAVITY=0.5 kindred-rs serve` exits naming the cap |
| Invariant 6 — a stranger gets the honest feed | an anonymous reader's first page carries **no prior at all** — `/` renders precomputed shelves and index counters, so there is nothing to lean. The prior appears only where a seed exists, at the configured constant (default 0.12), which is also the ceiling today because there is no ramp | measured from the seven call sites below, not asserted. Note the vocabulary: kindred has no `g_floor`/`g_slope`/`g_max` in code (`grep -rn 'g_floor\|g_slope' src/` = 0 hits); the estate's three numbers belong to a ramped blend that this product does not have |
| §5 — "a gravity that does nothing" is the failure to test for | two settings, two served orders, on a fixture | the test above; the *value* is recorded in the operator log instead of `meta.gravity` (see below) |

**One divergence this spec deliberately keeps, recorded so it is not read as an oversight.**

*The instance field has one declared source, not a fold.* The model says the instance field is "a
weighted fold of the feedback of the people the operator chose… not a shelf of the operator's
favourites". Kindred has exactly one declared source — the operator's own 161 matched works and
2,581 evidenced tags — so its fold is of length one. That is a fold, not a favourites shelf: the
profile is `Σ w_t·e_t / Σ e_t` over evidence, it is rebuilt offline with a printed match rate
(`offered 291 → works 161`), and no item carries a hand-set score. But a fold of one source cannot
satisfy the *spirit* of "an aggregate with a provenance", and the corpus does carry the material for
a second source (5,892 readers with ≥3 works, 180,697 interactions). **Adopting a second declared
source is roadmap row GM1**, and until it ships this section says "one declared source" rather than
"an aggregate".

**Refused — with the reason, because the reason is structural, not an omission.**

*The reader field — **REVERSED 2026-11-10 by owner decision**, see `docs/FEEDBACK.md`.* The paragraph
below is kept because the reason it gives is still the reason the decision had to be explicit: an
identity is a privacy decision, so it cannot arrive as a side effect of a recommendation feature. The
owner has made that decision: an **opaque reader key** (no email, no password, recovery code for
portability, one-route erasure) rather than accounts, which keeps invariant 4 satisfied by holding
almost nothing. What follows is the original refusal, preserved as history.

*The reader field (original refusal).* Kindred has no accounts by design (SPEC §3: "no accounts, no login, no OAuth").
A reader field needs a stable identity to accumulate against, and the estate model's invariant 4 —
"the reader field belongs to its reader; the operator may not browse it" — makes that identity a
*privacy decision*, not a storage one: the only identity kindred could mint is an opaque visitor
cookie, and the first useful thing anyone would do with it is look at a reader's field. So the
reader field is **refused for this product**, not deferred. What kindred has instead is session
taste in the browser (`web/src/lib/session.js`, last 30 opened works, cleared in one click, never
sent anywhere) — a positive term the reader owns and the operator cannot see, which is invariant 4
satisfied by never holding the data.

*The ramp `g(u)` — sequenced, not refused.* With no reader field there is no `u` — the estate model is
explicit that wall-clock tenure "measures nothing" and that a static instance-wide `g` is rejected
because it is unobservable as a change for any single reader. Kindred's `w` is therefore the **ceiling**
today, exactly as the estate table says. Once a reader field exists (`docs/FEEDBACK.md`), the ramp
becomes buildable and its own row: the exploration share, the held-out non-inferiority bound and the
coverage guardrail are all pre-registered there, and the ramp ships only if the replay clears them.
Shipping a ramp over a counter kindred does not have would be a constant wearing the ramp's name — the
same defect the model names in §5.

**One conflict inside the estate document, resolved here.** `gravity-model.md` §5 says the gate for
"a gravity that does nothing" is "two settings producing two different served orders on a fixture,
and `meta.gravity` reporting the effective value". Invariant 1 in the same document forbids any
field that reveals gravity exists. Both cannot hold. **Invariant 1 wins** — kindred removed
`meta.gravity` in `b48da64` and the effective value goes to a `tracing::debug!` line the operator
reads in the journal. Recorded here so that a future compliance pass does not "restore" the field
in the name of the model and re-open the leak that was closed.

**What a stranger's page is actually made of** (invariant 6, made checkable). The pool is tag
co-occurrence over the corpus, collaborative co-bookmarking, and tag-graph neighbours; the intrinsic
terms are the tune weights (`tune::SIGNALS`, `Σw = 1`) over kudos, hits and bookmarks, plus the
lists sidecar's ratios (kudos-per-hit) for the landing shelves. Naming them here is what turns
"honest feed" from a claim into a list a reviewer can check — roadmap row GM5 makes it a gate arm.

## 6b. Caching, limits and logs — what exists, and what measures it

Written because a spec that is silent about these is not neutral: it reads as "not
decided", and a reviewer reasonably concluded "not implemented". Every number below
is measured, and the measurement is the roadmap row it lives in.

**Cached, in this order of size:**

| layer | what | cost | how it is measured |
| --- | --- | --- | --- |
| tag co-occurrence | head matrix, 2,232 tags ≥ 200 works, 1,312,494 non-zero pairs, 10 MB binary sidecar | built once in ~198 s, loaded inline in ms | A12/A13; first `/neighbours` after a restart serves real lifts |
| index | 116,433 works + 650,003 tags, 48 MB JSON cache | restart 16–22 s loaded, 1.6 s idle | the archive record |
| candidate pool | raw **unweighted** signal values per `(seed, cap, corpus)`, 16 entries FIFO | first algorithm 403 ms, every later one **3–4 ms** | B10 |

Rankings are deliberately **not** cached: the pool is the expensive part, ranking is
arithmetic, and caching a ranking would make two algorithms incomparable on
identical candidates.

**Limited.** A fixed-window per-client-key limiter (`KINDRED_RATE_HOUR` 120,
`KINDRED_RATE_DAY` 1200, 429 with `Retry-After`) guards `/api/v1/recommend` and
records only after an answer is produced.

**Bounded at the door.** A per-client limit says nothing about how many clients arrive at once, and on
2026-11-10 a burst took the service down: `accept error: Too many open files` against a soft limit of
1024, after which every request timed out — the process kept accepting nothing instead of refusing
anything (ROADMAP H5). A semaphore of `KINDRED_MAX_CONCURRENCY` (default **96**) now wraps the router
outermost, with **try-acquire, not queueing**: over the bound the answer is `503` in the estate
envelope with `Retry-After: 5`, which is the honest answer when the work is CPU on four cores.
`/api/v1/health` is exempt — a monitor has to be able to see the patient while the ward is full — and
the permit is released when the response finishes, so one burst cannot close the door for the next. **Known gap, in the roadmap:** the HTML
`/recommend` and `/works/{id}` build the same pools and are not limited (R8).

**Logged.** Structured JSON to stdout — `timestamp`, `level`, `fields`, `target` — on
every lifecycle event (catalogue loaded, index loaded, recommendation path warmed,
state DB open mode). `/api/v1/health` reports `{ok, state_db, works, tags}`. There are
no aggregated metrics and no alerting (R5).

**Served without JavaScript.** Every page is rendered server-side into
`<div id="ssr">` inside the `#app` mount point and the SPA replaces it on hydration;
the gate asserts page content over plain `curl`, and the browser check reports
`blurbs=20` with `ssr-marker=0`.

## 6c. The mirror is live

**Measured before this section was written (2026-11-07, thinkcentre):**

```
ls -lh ~/kindling-data/ao3_metadata.db          → 1.9G, mtime Nov 7 12:45 (today)
ls -lh ~/kindling-data/ao3_metadata.db-wal      → 0 bytes (checkpointed 12:45)
sudo lsof ~/kindling-data/ao3_metadata.db       → python 2357984 alvaro 3ur  (read+write)
                                                  python 2368449, 2368451     (2 gunicorn workers)
                                                  kindred-rs 2374580 3rr      (read-only)
cmdline                                         → gunicorn kindling:create_app() 127.0.0.1:8082
cwd                                             → /personal/documents/code/python/ao3/kindling
crontab -l | grep -i kindl                      → (nothing)
```

So the premise this document was written on — *"the mirror is a fixed snapshot, and
nothing writes it"* — was never true of the file. It was true of the **port**. The
mirror has a writer: **kindling**, a Python/Flask app with a gunicorn master and two
workers, running as the user unit `kindling.service`. `kindred-rs` has always read a
database that another process updates; what it has never done is *notice*.

Three consequences, and they are the whole of this section:

1. **Exactly one writer, and it is not the port.** The mission's rule for
   `kindred.db` ("never run two writers, not even briefly") applies to the mirror for
   the same reason: two writers of one SQLite file is a way to lose data, not a way to
   double throughput. kindling writes; `kindred-rs` reads. Any port-side ingest is a
   *takeover* — kindling stops, kindred starts — never an addition. That is an owner
   decision (ROADMAP I1), not an implementation detail.
2. **Freshness is the port's job, because it is the port's gap.** The mirror moved
   today; the served index did not, because `Index::load` runs once at startup and the
   `Corpus` pool is opened once per process. A harvest that no reader can see is
   indistinguishable from no harvest at all. Reload (I2) is therefore the first row of
   the live-mirror programme, and it is worth more than any new harvesting code.
3. **A POSIX rename does not move an open descriptor.** The `Corpus` holds a pool of
   read-only connections (measured: `SQLITE_OPEN_READ_ONLY`, `query_only=ON`,
   `busy_timeout=5000` — **not** `immutable=1`, so a live writer beside it is already
   legal). If a future swap renames a new file over the mirror, those connections keep
   reading the old inode: the version string would move and the content would not. The
   reload must replace the `Corpus` and the `Index` together, behind one `Arc`.

**The design the port commits to.**

- **Read what is there, at the moment it is there.** No ingest code in the request
  path; no network call from a page load. The reader's wait is bounded by the reload,
  not by archiveofourown.org.
- **A reload is atomic from a request's point of view.** Build the next `Index` while
  serving the current one; swap the `Arc` when it is complete; a request either sees
  the whole old corpus or the whole new one. `meta.mirror` names which.
- **Freshness is an output, not a hope.** `/api/v1/mirror/status` reports
  `max_updated` and `age_days` (it already does); every page's meta carries the mirror
  version; and a mirror older than a stated interval is a *named* condition
  (`stale: true` with the age), never silence and never a zero.
- **A write in flight is not a new version.** kindling's WAL means a reader can see a
  half-applied harvest. The mirror version is `max(updated_at)` plus a work count, and
  the reload triggers on a *stable* version (same value on two reads N seconds apart),
  not on the first change it notices.
- **AO3 being down is the normal case.** It is down as this is written. What the port
  must do is stay correct and honest while the number stops moving — which is what the
  age field and the `stale` condition are for.

**Freshness bound, 2026-11-23 (delegated best judgement).** The "stated interval" above is now stated: a mirror whose
`max_updated` is more than **7 days** old is `stale: true` with the age published on every page and in
`/api/v1/mirror/status`; a stable new mirror version is reloaded within **15 minutes** of detection. These are
honesty thresholds, not an uptime promise — AO3 being down is normal, and a stale mirror stays readable with the flag
set. Acceptance for the follow-up work: a test seeds a 6-day-old and an 8-day-old mirror and asserts only the latter
is stale, and a test proves the reload happens within the bound after two stable reads. This note decides the bound;
it does not claim the implementation already meets it.

### 6d. Findability: which pages are ours, and which are AO3's

R13 said "pages are noindex" and R2 said "Open Graph, sitemap, index the site". They
contradicted each other, and neither was a policy — one was a safety blanket over 116 433
pages that are thin duplicates of archiveofourown.org, the other a growth plan.

**The rule, in one sentence: index what this site knows that AO3 does not; keep the
mirrored text out of the index.**

| surface | robots | why |
| --- | --- | --- |
| `/` | `index,follow` | the landing page is a computed reading of 116 433 works — a top-12 nobody else has |
| `/about` | `index,follow` | the only page that explains what this is |
| `/fandoms`, `/media` | `index,follow` | the catalogue and its counts are ours |
| `/leaderboard`, `/underrated`, `/surprise` | `index,follow` | computed lists; the ordering is the content |
| `/mirror` | `index,follow` | corpus facts, as a page. `/stats` is the same data as JSON and is **not** in the sitemap — a JSON endpoint in a sitemap is an invitation to index a fixture |
| `/search` | `noindex,follow` | a query URL is not a page; index the results and every permutation of every tag ships |
| `/tags/{id}` | `noindex,follow` | the work list is AO3's text, reordered |
| `/works/{id}` | `noindex,follow` | a mirror of an AO3 page plus a recommendation rail |
| `/recommend`, `/eval`, `/disagree` | `noindex,nofollow` | tool pages |

**The `/works/{id}` exception, and why it is currently refused.** The plan allows indexing a
curated subset of work pages *if the page carries something AO3 does not* — the
recommendation sentence, co-reader counts. Today it does not: `reason` on a recommendation
names the shared tags, which AO3 shows too, and co-reader counts are only two digits wide on
a corpus with 6 262 readers / 180 697 interactions. Indexing on that basis would be
publishing 116 433 duplicates for a promise the page cannot keep. **Refused with the number,
not stubbed:** revisit when a work page can print "12 of this work's 40 readers also read…"
with `MIN_READERS` satisfied, which is the same floor `src/eval.rs` already refuses to
publish below.

**What ships.** Per-page `<meta name="robots">` (the site-wide `noindex` in
`web/index.html` is gone — a blanket tag is how R13 and R2 stayed contradictory for a
month), `<link rel="canonical">`, Open Graph and Twitter card tags on every page with the
work's title/fandom/word count where there is a work, a `sitemap.xml` listing exactly the
indexable set (generated by `kindred-rs build-sitemap`, never from the request path), and
CORS on `/api/v1` so the corpus can be read from another origin by a tool that says who it
is.

## 6c.1 What shipped (2026-11-07)

Owner direction: *"I don't care about kindling, archive it; takeover the ingest in
kindred."* I1 is therefore decided — **kindred owns the write** — and the rest of this
section is no longer a design, it is a deployment.

| piece | where | note |
| --- | --- | --- |
| the writer | `src/bin/kindred_ingest.rs`, `src/ingest/{parse,store,fetch,state}.rs` | behind `--features ingest`; `docs/INGEST.md` |
| the archive | `/personal/documents/code/_archive/kindling-2026-11-07/` | `kindling.service` stopped **and disabled**; `8012` vhost removed; `RESTORE.md` explains why re-enabling it beside the ingest is wrong |
| the watcher | `src/reload.rs` | `PRAGMA data_version`, one connection, stable window, budgeted rebuild, `Arc` swap |
| the schedule | `kindred-ingest.timer` | 04:30 ±30 min, `--refresh-incomplete 200` |
| the report | `/api/v1/health` → `mirror_reload {reloads, last_ms, running}` | the gate asserts the field |

**Three things were measured that changed the design**, and each is worth the sentence:

1. **`PRAGMA data_version` must be read on one connection held open.** The first version
   of the watcher opened a connection per poll and never fired. Measured: after a
   committed write, three fresh read-only connections in a row each returned
   `data_version = 2`. The pragma reports changes *observed by that connection*; a new
   connection has nothing to compare against. The watcher now holds its connection for
   the life of the process, which is the only shape that can see anything.
2. **The index cache fingerprint had to grow.** It was `(size, work count, max id)`.
   A refresh of an existing work — the nightly job's whole output — moves none of them,
   so the reload rebuilt the index and then handed back the **cached** one. Measured on
   a copy: the DB said `RELOAD PROOF TITLE` and the page said the old title. `Index`
   now carries `corpus_updated = max(last_updated)`, and the watcher rebuilds with
   `Index::load_uncached`, because it already knows the file moved and the cache is
   exactly the thing that failed to notice.
3. **The reload is cheap when the file is in page cache, expensive when it is not.**
   Measured: `reload_ms 999` for a 116 433-work corpus with the file warm; a cold start
   on the same host takes minutes. The budget (`KINDRED_RELOAD_MIN_GAP_SECS=300`) exists
   for the cold number, not the warm one.

The end-to-end proof, on a **copy** of the mirror so a test could not touch the corpus:

```
$ sqlite3 /tmp/reload-mirror.db "UPDATE works SET title='RELOAD PROOF THREE',
      last_updated='2026-11-07T21:40:00+00:00' WHERE id=30788489;"
wrote at 21:19:40
reloads=1 after ~10s
last_ms: 999 running: False
after: <title>RELOAD PROOF THREE — Kindred</title>
log:   "mirror reloaded","works":116433,"reload_ms":999
```

No restart, no second writer, no renamed file.

**What the archive says today.** `kindred-ingest --refresh-incomplete 3` selected three
works and got `418 I'm a teapot` from all three; nothing was written
(`ao3_metadata.db` mtime unchanged at 12:45) and `ingest.db` holds the three refusals
with their reasons. That is the honest state of "scraping over time" while AO3 is
closed to scripted clients, and it is why the parser is proven against captured fixtures
(8 tests) rather than against the live site.

**What this costs, stated.** A reload builds a 48 MB index plus a 10 MB head matrix;
on this host that is tens of seconds of CPU, so it is scheduled and rate-limited, not
per-request. The ETag validator is keyed on the mirror version, so every page cache
invalidates once per harvest instead of never — correct, and it means the reload and
the cache are the same event. The backup drill must name which version it restored,
because "the same bytes" now has a second axis.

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
6. `KINDRED_GRAVITY=0` and `KINDRED_GRAVITY=0.3` both serve, neither names the prior anywhere
   (§6a, silence), and the order differs between them — asserted by
   `tests/engine_test.rs::the_prior_moves_the_order` plus the five G0 gate arms, because a
   requirement to name the value would now be a requirement to break silence.
7. The archived Go route is not part of the production path; the port owns 8009.
8. **A visitor with no seed** reaches a work they open from `/` in one click, and the
   landing page says *in a sentence* why each work is there. **Met, and asserted.** `/`
   carries 12 works, each with a `<p class="why">` sentence that names its own number:
   `Hidden gem: 41 kudos on 189,402 hits`, `Longfic: 412,880 words, complete`,
   `Most-kudosed in Naruto: 91,204 kudos`. The sentences come from the shelves
   `kindred-rs build-lists` precomputes (ROADMAP R4) and are read from a JSON sidecar at
   boot; when the sidecar is absent the page falls back to the index order and still
   writes a reason from the counters the index holds (`182,258 kudos, 6,985 bookmarks`),
   so the criterion cannot regress to "no sentence" without a red gate.
   Three gate checks, counted not eyeballed: `class="work blurb group"` ≥ 12,
   `class="why"` == the work count, and every reason matching `[0-9][0-9,]* (kudos|hits|
   words)`. A reason with no number is an adjective, and an adjective is what this
   criterion was written to forbid.

### Accessibility (WCAG 2.1 AA)

Checked mechanically by `scripts/a11y.sh` (wired into the gate): language, one `h1`, a
`main` landmark, a working skip link, labelled form controls, `alt` text, links with
discernible text, a shipped `:focus-visible` rule, and palette contrast computed from the
CSS the server actually serves (worst: 5.33:1 light, 5.09:1 dark).

NOT checked mechanically, and therefore not claimed: focus order, keyboard traps, live
regions, reflow at 400% zoom, and anything that depends on rendering. axe-core is not used
because the gate runs with no network and no `node_modules` on this host; a browser-driven
run would need a vendored axe and a headless Chrome, which is the next step.

Known deviation, kept on purpose: blurbs use `h4.heading` under an `h2`, skipping `h3`.
That is AO3's own markup (`li.work.blurb h4.heading`), and the grammar is a stated
constraint — changing it would break the mirrored markup contract to satisfy a heading
order that a screen reader announces correctly anyway.

## 8. Rejected alternatives

See `BRAINSTORM-2026-11-07-rust-port.md` §7 in
`~/secondbrain/10-Projects/kindred/`. Summary: Python (footprint), SvelteKit SSR
(Node runtime), parquet mirror (no pipeline), Redis limiter (one host), big-bang
cutover (loses baseline).
