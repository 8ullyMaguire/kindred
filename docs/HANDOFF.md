# Handoff — kindred Rust/Axum port

2026-11-20: AO3 personal taste archive CLI/archive writer GREEN (4/4), mutant failed and restored, one-work live smoke passed; 100-work pilot rate-limited twice; 43/100 archived; pilot blocked by AO3 rate limiting after four attempts; 48/100 archived; 429 response dropped before backoff; cap raised to 20 minutes; retry after cooldown. See `docs/AO3-TASTE-ARCHIVE.md`.

2026-11-07 (evening). `docs/ROADMAP.md` holds the P1 parity table, the cutover
record, and the archive criterion.

## 2026-11-09: gravity is real, and the pool is not yet fast

The owner prior (SPEC §6a) was written, gated on evidence, and never implemented, because the
profile held 35 tags from 3 works with every `evidence = 0`. Both halves are now done.

**The profile, from the owner's own reading list.** `build-profile --from read.txt --from
posted.md` reads a calibre export (218 rated works) and the public "people who enjoyed X also
enjoyed Y" posts, matches titles into the mirror, and writes a sidecar. Measured: **161 works
matched from 291 offered, 2,581 tags all with non-zero evidence**, 3.0 s.

**The prior.** `owner_taste(c) = Σ w·e / Σ e` over the candidate's tags; zero-evidence tags
cannot vote; a convex blend `(1−g)·base + g·taste` so `Σw = 1` survives. `KINDRED_GRAVITY`
(default 0.12) is validated at startup — 0.5 is an ERROR naming the cap — and `&gravity=` is
per-request with a 400 outside the cap. Every ranked answer carries `meta.gravity`, and the
HTML prints the sentence with a link to `?gravity=0`.

Measured: g=0.12 and g=0 produce **different top-10 lists** on seed 30788489, and the gate
asserts that difference specifically, because "gravity applied" with an identical ordering is
the failure mode the row existed to prevent.

**The pool is still slow, and now the numbers say where.** `src/taggraph.rs` moved candidate
generation from `work_tags` on the 1.9 GB mirror to the search snapshot's `tags_name` index:
cold pool **217 s → 125 s**. The remaining 125 s is measured, not guessed: `neighbours()` reads
`cooccurrence_edges` once per seed tag (2.2 s each, 56,322 edges for one tag) and `collab_pool`
is a 17 s interactions join. The next step is to serve both from the in-memory association
matrix the `/neighbours` page already loads.

### P2, second half: the neighbour graph

`kindred-rs build-tag-graph --top 64 --min-df N` folds 7.75M `cooccurrence_edges` rows into a
per-tag top-N sidecar (`~/.cache/kindred-rs/tag-graph.bin`, a 2.1 MB header+list binary). The
engine consults it per seed tag and falls back to the mirror for any tag the file does not
carry, merging both, so a partial graph costs time rather than changing the answer.

The first cut used `--min-df 100` and covered 4,270 tags. That was the wrong end of the
distribution: the engine expands neighbours from the seed's *rarest* tags, which are exactly the
ones below df 100. The build cost 419 s and the cold pool was 236 s — the graph was loading and
never being asked. Rebuilt with `--min-df 10`.

Also fixed and measured in this pass: `Corpus::tags_for_works` now sorts the ids before the
IN-list. 1,200 pool ids in score order cost **102 s** (every probe a fresh page from a 1.9 GB
file), the same ids ascending cost **6.7 s**. That change alone is most of the difference.

**Two bugs found by running it:** the calibre parser matched 73 of 218 lines (the padding after
the rating column pushed the title split to index 0), and `build-profile` called
`version_string()`, whose `MAX/COUNT(*)` over 1.9 GB is the 40-minute scan the boot fingerprint
was written to avoid.

**Gate state at this point, honestly.** Three full runs, three different numbers, and the reason
is measured rather than mysterious:

| run | result | what it was |
| --- | --- | --- |
| after gravity landed | **160 passed, 1 failed, 2 skipped** | the one failure was the F2 arm calling `--port` where the binary has `--listen`; it passes standalone after the fix |
| after that fix | 92 passed, **73 failed**, 2 skipped | mass 503s — see below |
| after the P2 pass (HEAD cd31417) | **160 passed, 1 failed, 2 skipped** | R21: three tag feeds timed out cold on the public hostname; all three answer 200 in <0.5 s on retry |
| after the snapshot pool (HEAD 8c1ec39) | **161 passed, 0 failed, 2 skipped** | cold `/recommend` 217 s → 11.3 s, so no arm times out any more |
| HEAD d565b36 | local 161 passed, 0 failed, 2 skipped · public 162 passed, 0 failed, 2 skipped | tests 107 (default) / 115 (ingest) · a11y 65 · rustls 0 |
| HEAD b6feb58 | local 166 passed, 0 failed, 2 skipped | +2 F6 A/B arms, +3 vote arms |
| **final, HEAD 33f2b51** | **local 166 passed, 0 failed, 2 skipped · public 167 passed, 0 failed, 2 skipped** | tests 107 (default) / 115 (ingest) · a11y 65 passed · `strings … | grep -c rustls` = 0 |

Two performance regressions were found and fixed after the vote surface landed, both measured:
`/feed/tags/{id}.xml` took 60 s+ and timed out (a mirror join plus `ORDER BY kudos`), now 1–10 s
from the snapshot; and the tag graph opened a fresh SQLite handle per call (five per pool
build), now pooled. Cold `/works/{id}` measured 5.7 s and 34.7 s on different runs — the spread
is host I/O, not code: three other builds were running on this box.
| mid-run sample | R24, A9, load test failing | A9 and R24 **pass when warm** (both re-checked by hand); the load test was a real bug, now fixed (`bad` grew a fourth field in I8 and the report unpacked three) |

The 73 failures are the host saturating, not a behaviour regression: every seed the gate touches
now costs a **125 s cold pool**, and the gate touches dozens of seeds, so requests queue past
their deadlines and answer 503. That is the same class of failure the work-page check has
recorded since d1fb403 — the assertion is right and the host cannot serve it in time. The
measured fix is the remaining P2 work: `neighbours()` (2.2 s per seed tag, 56,322 edges for one
tag) and `collab_pool` (a 17 s interactions join) are the two calls that make a cold pool 125 s
instead of ~5.

## 2026-11-08, last: the archived product was still running three timers

Before closing the session I checked the host rather than the notes, and the notes were wrong.

`systemctl list-unit-files | grep kindred` on thinkcentre showed the archived Go product's
units still **enabled** and two of them **active**:

| unit | what it was doing every ~15 min |
| --- | --- |
| `kindred-autocrawl.timer` | ran `/usr/local/bin/kindred autocrawl` as user `kindre`, i.e. the old writer, against `/home/alvaro/kindling-data/ao3_metadata.db` — failing with `unable to open database file (14)` because `kindre` cannot read that path. One permission change away from being a **second writer** on the mirror, which is the single thing the archive was supposed to prevent |
| `kindred-tmp-guard.timer` | ran `/usr/local/sbin/kindred-tmp-guard`, which deletes other users' abandoned files in the shared `/tmp` — "Finished successfully" every 15 minutes, on a /tmp that other projects use |
| `kindred-arena-batch.timer` | `curl -X POST 127.0.0.1:8019/api/v1/arena/batch` — the port the Go server used and that no longer exists; failed every time |

None of them was producing anything; all three were still scheduled, and the crawler one was
scheduled against the mirror. Disabled with `systemctl disable --now` (the unit files are kept,
so re-enabling is one command and the history is not erased). Verified after: `list-timers`
shows no scheduled run for any of them, system-wide kindred timers = 0, and the only timer left
is the user unit `kindred-ingest.timer` (next run 2026-11-09 04:40). `kindred-rs` stayed active
throughout.

The lesson is the same one this project keeps teaching: "the unit was removed" is a claim about
one unit, not about the product. Check `list-unit-files` and `list-timers`, not the file you
edited.

## 2026-11-09 (early): the discovery half of item 6 — A9, A10, A7

The last three doable rows of GOAL-2026-11-08 are shipped, each with a gate arm, in three
commits: `4acb52f` (A9 + A10) and `778ffdb` (A7).

**A9 — `/opposing?seed=…&min_shared=3`.** Co-readers from `corpus.collab_pool`, tag sets from
`tags_for_works`, ranked by shared readers then by FEWEST tags in common. Measured on seed
30788489: 10 works share 3+ readers; the leader has 6 shared readers and 6 tags in common, and
49962682 has 3 readers and 1 tag. Deviation from the row as written: it asked for "the
tag-neighbour set per work, which needs the pool cache warmed per seed"; a cold pool build is
40 s here, so the page intersects tag sets directly instead — two indexed reads, sharper answer.

**A10 — `/mix?like=…&unlike=…&pool=120`.** Two pools, two rank maps, one difference:
`(pool−rank_like)/pool − (pool−rank_unlike)/pool`, absent = 0 for that half. Warm 1.3 s, cold
31.5 s for 2×120.

**A7 — `build-fandom-edges` + the verdict section on `/neighbours`.** tf-idf over the freeform
vocabulary, 1.5 s, sidecar at `~/.cache/kindred-rs/fandom-edges.json`. HP↔Star Wars 0.55,
BTS↔Fantastic Beasts 0.59, Batman↔Captain America 0.49. Coverage is measured and printed:
**3,706 of 116,433 works carry a fandom tag**, so **29 of 2,716 fandoms** get a verdict.

**The two defects worth remembering** (both would have shipped silently):
- A10's first formula scored the unlike rank directly, so a work ranked #1 in BOTH pools led a
  page about wanting less of the second seed. The gate now recomputes the ordering from the two
  ranks printed on the page, so the SIGN is under test, not just the presence of cards.
- A7 queried `kind = 'fandom'`/`'freeform'` when the snapshot stores `'fandoms'`/`'freeforms'`.
  The build reported "0 fandoms over 0 head freeforms" in 0.6 s — an empty result is what a
  filter that matches nothing looks like, and nothing in the code objected.

Measured at this checkpoint: gate **156 passed, 0 failed, 2 skipped** local and **157 passed, 0
failed, 2 skipped** on the public hostname; tests **93 passed, 0 failed** without the ingest
feature and **101 passed, 0 failed** with it (91/99 before the two new unit tests).

**A test build that did not compile, unnoticed for two commits.** Adding `Config::fandom_edges`
broke the three integration tests that construct `Config` literally. `cargo test --lib` passed
(53), and the deployed binary built and ran, so nothing in the normal loop complained — the
integration tests simply did not compile, and `cargo test` printed no "test result" lines at
all. The counts above are from the full suite after fixing the three initializers. Lesson for
the next handoff: `--lib` is not the suite, and a sum of zero "test result" lines is a build
failure wearing a quiet face.

**One transport lesson, again.** The first public run of these arms reported
"2 failed" — A9 and A10 — with `urllib.error.HTTPError: HTTP Error 403: Forbidden`: Cloudflare
refuses python's default User-Agent while it accepts curl's. The product was fine; the CHECK
was reading through a door the CDN closes. Both arms now fetch with curl and assert on the
saved bytes, so the assertion can no longer be confused with the transport.

## 2026-11-08, night: measurement rows closed, and three honest refusals

**Shipped since the last section.** R21 and R22 (one commit — they share
`src/pages_extra.rs` and `scripts/gate.sh`), I8, and B12. The gate is at **149 passed, 0
failed, 2 skipped** on `http://127.0.0.1:8030` and **144 passed, 0 failed, 2 skipped** on
`https://kindred.polarisocial.xyz` (the public run predates B12's four checks). Tests **91 passed, 0 failed** without the ingest feature and **99 passed, 0 failed** with it
(88/96 before, plus three for the kill switch).

**I8, measured rather than argued.** The load test now records `X-Kindred-Mirror-Version` on
every response and prints `mirror: 2026-06-26@116433 answered 120/120`; more than one version
prints "the mirror MOVED during this run" and says the percentiles describe the mix. The
two-version path is proven by `scripts/version-mix-drill.sh`, which makes a stub flip the
header mid-run: `mix drill ok: vA=5 vB=3, movement reported, LOAD PASS, exit 0`. Chosen over
swapping the real mirror, because a reload on this host costs a measured **683 s**.

**B12, measured first.** p50s of six warm page requests per profile: overlap 51 ms, deep-cut
91, apart 92, together 102, canon 106, shelf 126, fresh 126, serendipity 133. A 2.6x spread, so
the ceiling is a real quantity. `tune::ALGO_BUDGET_MS` is ~3x each p50; health publishes it;
every `?algo=` answer carries `budget_ms` and `over_budget`; `KINDRED_ALGO_KILL` disables a
profile by name; an unknown profile answers 400 with the eight names; a typo in the kill list
is a startup error.

**Refused, each on a measurement.**

| row | the measurement |
| --- | --- |
| C2, C3 (`polaris-core`, `polaris-eval`) | `ls ~/.cargo/registry/cache/*/ | grep -ci polaris` → **0**; no local checkout (`ls -d ~/code-local/rust/polaris* ~/code/rust/polaris*` → **0**); `curl -s -o /dev/null -w '%{http_code}' https://crates.io/api/v1/crates/polaris-core` → **403**. `cargo build --offline` cannot resolve a crate that is neither cached nor reachable |
| C7 (`polaris-limits`, `polaris-http`) | Extraction is an ESTATE change, not a kindred one: doing it here makes a fourth copy of the limiter instead of removing one. The code is ready to move (both pieces are free of kindred types) |
| axe-core in the gate | axe IS vendored (`~/code-local/estate/ui/vendor/axe.min.js`, **553,290 bytes**) and Chrome for Testing 156.0.8078.4 is on the host, but there is **no driver**: `node_modules` with playwright/puppeteer exists on neither host, and driving Chrome needs a CDP WebSocket client this repo does not have. What is missing is a driver, not the tool — and the SPEC §UI refusal stands as written until there is one |

**Still open, and not refused** (they are doable; they are simply not done): A9 (opposing works
from the 12,922 co-reader pairs), A10 (more-like-this / less-like-that as a rank difference of
two pools — `mode=repel` gives the tag-level half), A7 (rolling freeform edges up to a fandom
verdict over 2,716 fandoms).

## 2026-11-08, later still: subscribable shelves and a page of pictures (R21, R22)

**What shipped.**

- **`/feed/shelf/{name}.xml`** over the sidecar's four shelves (`hidden-gem`, `loved`,
  `longfic`, `fandom`), and **`/feed.opml`** naming exactly the feeds that exist: the four
  shelves, the ten head tags by document frequency (ids from the index, spellings from the
  corpus), with absolute `xmlUrl`/`htmlUrl`. Built from `~/.cache/kindred-rs/lists.json`,
  never from a sort over the 1.9 GB mirror — the shelf feeds are the one thing on this site
  worth subscribing to, and a poller must not be able to make the site expensive. An unknown
  shelf answers 400 and lists the shelves this mirror actually has, read from the sidecar.
- **`/stats` as a page**: totals from the index and the corpus counts, plus two hand-written
  SVG histograms (word-count buckets, kudos buckets) from the search snapshot. Zero
  JavaScript. The JSON did not move away from anybody — it stays at `/api/v1/stats`; the
  human URL that used to answer JSON now answers HTML.

**The gate checks, and the two bugs they found in themselves.**

- `R21: /feed.opml lists 14 feeds, all answering 200 with items (539 items)` — and the first
  version of that check FAILED while printing `bad=0`, because a bash `case` pattern with no
  trailing `*` cannot match a string with a trailing space. The arm was wrong, not the feed.
- `R22` scoped its bar-counting to the whole document, so two charts of 116,433 each reported
  "232,866 != 116,433". Fixed by slicing each `<svg>` before counting.

Both are the same lesson in two languages: a check must be run against a case it can wrongly
fail on, or it is decoration.

**Measured.**

```
/feed.opml                    14 feeds, 539 items, every feed 200
/feed/shelf/nope.xml          400, "this mirror's shelves are fandom, hidden-gem, longfic, loved"
/stats                        data-total-works=116433; words data-sum=116433; kudos data-sum=116433
                              each chart's bars sum to its declared sum (bad=0)
```

**A decision worth naming.** `/stats` was the one indexable-looking URL answering JSON. The
policy from SPEC §6d ("index what this site computes") only works if the indexed URL is the
human page, so the JSON kept its API address and the page took the human one. `/stats` is now
the tenth `INDEXABLE_PATHS` entry and appears in the sitemap.

## 2026-11-08, later: the daily pick and the room (R23, R24)

**What shipped.** Two computed surfaces, both answered from data that already exists and
neither of them needing an account:

- **`/today`** — one work, the same for every visitor, chosen by
  `FNV(mirror_version|YYYY-MM-DD)` and then walked forward up to 64 steps until a work with
  50+ kudos is found. Deterministic by construction, so it is cacheable (`Cache-Control:
  public, max-age=1800`) and shareable; the date and the mirror version are printed in the
  page's own HTML (`data-today`) because they are the page's whole claim. It is the ninth
  `INDEXABLE_PATHS` entry.
- **`/room?fandom=X`** — the median work of a fandom: three medians (words, kudos, hits)
  from the search snapshot via `LIMIT 1 OFFSET count/2`, plus the work nearest them. On
  Naruto: **50 works, 16,065 words / 157 kudos / 10,523 hits**, answered in 2 ms. Unknown
  fandom is refused by name, not with zeros.

**Why the pick is a hash and not a random number.** A random pick cannot be asserted: the
gate would have to accept "some work appeared". `FNV(mirror|date)` is a pure function of two
things the page already prints, so the check is `fetch, fetch, same id` — which is exactly
what a reader shares when they post the link.

**Why "read the room" is medians and not an average.** The mirror's distributions are
long-tailed in every column; one 900k-word epic moves an average by tens of thousands of
words and describes nobody. The median is the "average page" a reader actually lands on, and
the third piece — the work nearest the medians — is the one you can click.

**The draft that was parked.** Both handlers existed in `stash@{0}` from the checkpoint
before this one, unwired. This pass wired them, made the notes server-rendered (`data-room`,
`data-today`) so a reader without JavaScript sees the same sentence the gate asserts, and
fixed the escaping assumptions in the gate regexes — the apostrophe in "Today&#39;s" and the
`&quot;Naruto&quot;` in the note are HTML entities, so a one-character wildcard does not
match them.

**Measured.**

```
curl -s http://127.0.0.1:8030/today   -> work_27360562 twice, "2026-11-08", "2026-06-26@116433"
curl -sD- -o/dev/null .../today       -> cache-control: public, max-age=1800
curl -s .../room?fandom=Naruto        -> 50 works, median 16065 words / 157 kudos / 10523 hits (2 ms)
curl -s .../room?fandom=NoSuchFandomZZZ -> "No work in this mirror is tagged ..."
```

## 2026-11-08: a session the reader can steer, and an audit that can fail

**What shipped in this session.** Three items from the mission list, each with the gate
check that proves it, and each one started from a defect the previous surface contained.

1. **R8 — the limiter covers the HTML, not only the API** (`ffeecf4`). `/recommend` and
   `/works/{id}` charge a separate `page:` budget (1200/h, 20000/d,
   `KINDRED_PAGE_RATE_HOUR`/`_DAY`). `scripts/limit-drill.sh` proves the mechanism on a
   throwaway instance at budget 3: a 404 does not spend the budget, three pages answer 200,
   the fourth answers **429 with `Retry-After`** in HTML rather than JSON, and `/recommend`
   shares the same bucket.
2. **R3 — constraints the data honours, and a history the reader can forget** (`c7a2509`).
   `/surprise` compiles `max_words`, `min_words`, `rating`, `complete`, `not_fandom` into
   the SAME query language the search box speaks and answers them from the search snapshot;
   `hide=` carries the browser's own list of works already opened. `web/src/lib/session.js`
   keeps the last 30 in `localStorage`; "Forget my history" is one `removeItem` with no
   request, so it is true the moment it returns. Measured: `?max_words=5000` returned a
   4,807-word work; `?hide=<id>` did not return that id.
3. **R19 — WCAG 2.1 AA, the machine-decidable half, in the gate** (`622e84b`).
   `scripts/a11y.sh` asserts seven pages (language, one `h1`, a `main` landmark, a working
   skip link, labelled controls, `alt` text, links with discernible text, a shipped
   `:focus-visible` rule) plus palette contrast computed from the CSS the server serves.
   Measured **51 passed, 0 failed**, worst contrast 5.33:1 light / 5.09:1 dark.

**The two defects the audit found, which reading would not have.** `--ink-faint: #777`
measured **4.48:1** on white — under AA's 4.5 by two hundredths — and is now `#6b6b6b` at
5.33:1. The surprise form's four controls had no label association in the server-rendered
copy; both copies now carry `id`/`for` pairs.

**Refused on purpose.** axe-core as the instrument: the gate must run with no network and no
`node_modules` on this host, axe is not vendored, and an install at gate time is exactly what
a gate may not depend on. Focus order, traps, live regions and anything needing a rendered
pixel are named in SPEC §UI as NOT checked. A Chrome for Testing binary does exist at
`~/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome` (156.0.8078.4), so a
browser-driven run is a next step that needs only a vendored axe.

**A bug I introduced and fixed in the same session.** `scripts/a11y.sh` first read the page
inside `python3 - <<'PY'`, so the heredoc became the program and `sys.stdin.read()` was
always empty — every page failed `lang`, including the ones that have it. Pages now go to a
temp file. This is the same trap that broke the sitemap check earlier; it is written into
`gate-and-probe-design` and now into the script itself.

**Measured at this checkpoint.**

```
cargo test --offline --features ingest   96 passed, 0 failed
cargo test --offline                     88 passed, 0 failed
scripts/a11y.sh http://127.0.0.1:8030    51 passed, 0 failed
gate http://127.0.0.1:8030               133 passed, 0 failed, 2 skipped
gate https://kindred.polarisocial.xyz    134 passed, 0 failed, 2 skipped
strings /usr/local/bin/kindred-rs | grep -c rustls    0
sha256 target/release/kindred-rs == /usr/local/bin/kindred-rs   db84d103…e5816
```

**State of the deployment.** `kindred-rs` system unit active on 8030, installed binary
identical (sha256) to `~/kindred-rs-build/target/release/kindred-rs`, web root
`/home/alvaro/kindred-rs-web` carrying the bundle built in this session. The mirror reloaded
once during the session and the rebuild took **683 s** (`mirror_reload.last_ms 683390`) —
the old index answered throughout, which is I4 working, but it is also why a reload is not
a thing to trigger by hand on this host.

**Parked, deliberately.** `today_page` (R23, deterministic pick from date + mirror version)
and `room_page` (R24, the median work of a fandom) are drafted in `git stash` as
`R23/R24 draft: today_page + room_page in src/pages_extra.rs, unwired` — the handlers are
written, no routes are registered, and **nothing has been built or measured**, which is
exactly why they are not committed. `git stash show -p stash@{0}` recovers them.

**What is left from the mission list, in the order it should go.**

| row | state |
| --- | --- |
| R21 feeds for computed lists + OPML | open — `/feed/tags` and `/feed/seed` exist; a feed over the `lists.json` shelves is the work |
| R22 `/stats` as server-side SVG | open — cheap credibility, no JavaScript needed |
| R23 daily pick | drafted in the stash, unwired |
| R24 "read the room" | drafted in the stash, unwired |
| I8 version naming under load | open — `mirror_reload` and `X-Kindred-Mirror-Version` exist; the load test and the backup drill still describe one snapshot |
| B12 per-algorithm budget | open — needs each of the eight algorithms measured under the same warm conditions first |
| A9/A10, A7 fandoms | open — A9's co-reader numbers exist (12,922 pairs ≥3 shared readers, max 16); A7 needs a pairwise pass over 2,716 fandoms |
| C2/C3/C7 estate sharing | open — see `docs/SHARED-COMPONENTS.md`; C2 would delete `src/error.rs` |
| F1–F6 owner gravity | blocked on F5, measured: 35 tags from 3 works, all `evidence = 0` |

**Refusals that still stand and must not be "fixed".** W6 (writer routes answer 410; a
`--reset` re-rate changes 15 displayed ratings and is a product decision), the `work_authors`
join (0 rows — `works.authors LIKE` scans 1.5 GB), gravity (inactive until ≥100 evidenced
tags from ≥20 works), and the arena (16 judged comparisons against a floor of 30 — no
promotion verdict is possible; say NO VERDICT).

## 2026-11-07, later: search speaks a language, and it has OR

**What shipped.** `src/searchq.rs` — a total parser for a boolean query grammar (precedence
`NOT` > `AND` > `OR`, juxtaposition is AND, `|`/`OR`, `&`/`AND`, `-`/`!`/`NOT`, parentheses,
field groups, trailing-`*` prefixes) that compiles itself to SQL. `src/search_db.rs` — the
snapshot it queries: its own 505 MB SQLite file, never `ATTACH`ed to the mirror, holding
`works`, `tags` and an FTS5 index, built by `kindred-rs build-search` in 169 s. The search
handler builds cards from one bulk read instead of 50 round trips; the page renders the
field rail and the `understood` reading of the query server-side, so the no-JS path gets
them too.

**The correction that shaped it.** The first draft refused OR, on the argument that AO3 has
none. AO3 does have `|` and parentheses — the user said so, and it is true. So the language
has them, with the one honest consequence documented rather than hidden: bm25 is a property
of a single `MATCH` expression, so when text sits inside an OR the query cannot be ranked by
relevance. Those pages are ordered by kudos and the payload says
`"ranking":"popularity"` with a `ranking_note`, printed above the results.

**Measured.**

```
cargo test --offline                 81 passed, 0 failed
gate http://127.0.0.1:8030           121 passed, 0 failed, 2 skipped
gate https://kindred.polarisocial.xyz 121 passed, 1 failed, 2 skipped   <- load-test RSS
```

The one failure was real and is fixed: the first deployment measured **RSS 486 MB against a
400 MB budget** after the load test, because every concurrent search request opened the
505 MB snapshot with SQLite's default page cache. With `cache_size = -4096`, `mmap_size = 0`,
`query_only = 1` and the health check caching the snapshot's `meta` for a minute, the same
load test measures **254 MB, p50 6 ms, p95 115 ms, 120×200, 0×429**. Latency of the
language itself: `coffee` 556 hits in 4 ms, `coffee freeform:"slow burn"` 99 in 5 ms,
`(slow burn | fluff) words:>50000` 10 349 in 115 ms, `fandom:("harry potter" | "naruto")
-kudos:<100` 27 in 214 ms.

**Wired, not just tested.** `kindred-ingest.service` now runs `build-search` as its
`ExecStartPost`, so the snapshot is rebuilt by the job that changed the mirror; the server
opens the snapshot per request and `build-search` replaces it by rename, so no reload
protocol was needed. 14 gate checks assert the language against the live corpus — including
that an OR widens the set, that `(A | B) -B` equals `A -B`, and that OR-with-text reports
`ranking: popularity`.

**Deliberate refusals.** `sort=comments` and `sort=posted` name the missing column instead
of quietly returning kudos order. `crossover:` names the missing flag and points at the
fandom group that expresses the same question. No stemming: the snapshot's tokeniser is
`unicode61`, and adding `porter` would fold `loving` into `love` at the cost of exact
phrases — a measurable trade nobody has asked for yet.

## 2026-11-07, late: the ingest is kindred's

kindling is **archived** (`/personal/documents/code/_archive/kindling-2026-11-07/`,
`RESTORE.md` included), its user unit stopped and disabled, and its `8012` nginx vhost
(`gravity-prod2`) removed. **Nothing else moved:** `gravity.polarisocial.xyz` is served by
the `gravity` vhost on `8007` → `127.0.0.1:8015` and still answers 200 (checked after the
removal), and grep finds no other config naming `8012`.

The mirror now has exactly one writer, and it is this repo:

| piece | proof |
| --- | --- |
| `kindred-ingest` (separate binary, `--features ingest`) | `strings kindred-rs \| grep -c rustls` → **0** |
| parser against the AO3 grammar | `cargo test --features ingest` → **58 passed, 0 failed** |
| the nightly refresh records refusals | `--refresh-incomplete 3` → `418 I'm a teapot` ×3, `0 applied`, mirror mtime unchanged |
| the server notices a changed mirror | copy of the DB, one `UPDATE`, `reloads=1`, `last_ms 999`, page title changed, no restart |
| the gate knows all of it | `107 passed, 0 failed, 2 skipped` on `127.0.0.1:8030` |

Two bugs were found by that proof and are fixed in the same commit: the watcher must hold
**one** connection for `PRAGMA data_version` to mean anything, and the index cache
fingerprint had to include `max(last_updated)` or a refresh-only harvest was invisible.

Still open from the live-mirror programme: **I8** (the load test and the backup drill do
not yet name the mirror version each response came from).

## State: cut over AND archived

`https://kindred.polarisocial.xyz` is served by the Rust port. Cloudflare points
at nginx **8009**, which now sends **every** route to `127.0.0.1:8030`.

The Go implementation is retired: `~/code-local/go/kindred` →
`~/code-local/archive/kindred-go-2026-11-07/` (302 MB, `.git` intact, HEAD
`b2cbdb2`, `RESTORE.md` beside it), `kindred.service` stopped and disabled, the
nginx carve-out that proxied writer routes to `127.0.0.1:8019` deleted. The state
DB at `/var/lib/kindred/kindred.db` was not touched.

Writer routes now answer **410** from the port with an explanation:
`/arena /algo /my-ranking /skipped /choose /related /new /block /profiles
/profile /crawl` and the matching POST endpoints. Nine of those were working
pages the day they stopped; that cost is recorded in ROADMAP under "Archive —
executed", with the three-command rollback.

## Evidence taken today

| Check | Result |
|---|---|
| `cargo test --offline` | 26 passed (0 failed) |
| `web/scripts/parity.mjs` | 50 pools, spec v1 |
| `gate.sh http://127.0.0.1:8031` | 55 passed, 0 failed, 1 skipped |
| `gate.sh http://127.0.0.1:8009` (before the archive, split live) | 55 passed, 0 failed, 1 skipped |
| `gate.sh https://kindred.polarisocial.xyz` (after the archive) | 59 passed, 0 failed, 2 skipped |
| `browser_check.sh` on 8031 and 8009 | `blurbs=20 aria-live=1 tune-panel=1 ssr-marker=0` |

The one skip in every run is "memory not measured here" — measured on 2026-11-07
in the morning, recorded in ROADMAP's measured table, not re-run.

## What the P1 work added (17 routes + 3 JSON)

`src/pages_extra.rs` (the whole P1 surface, same `render()`/`boot` shape as
`pages.rs`) plus:

- `src/state_db.rs` — read-only `StateDb` over `/var/lib/kindred/kindred.db`
  (arena ratings/history, eval runs/slices, tag families, embed runs, build log).
- `src/catalog.rs` — `harvest-catalog.json` for AO3's media → fandoms taxonomy.
- `src/corpus.rs` — `works_by_author` through `work_authors` (a point lookup;
  the Go `LIKE '%name%'` scan took 120 s cold), `count_works_by_author`,
  `similar_authors`, `tag_support`, `tag_ids_by_names` (bulk, one IN query).
- `web/src/routes/ListPage.svelte` — the generic renderer for boot-shaped pages.
- `server-rendered block lists` — `blocks_ssr()` so a blocks-only page is not
  blank without JS (the /media links only existed after hydration before this).
- 12 refusals with a stated reason (410), not bare 404s.

## Measured cost of the new pages (warm, on thinkcentre)

| page | time |
|---|---|
| /author | 0.01 s |
| /leaderboard | 0.4 s |
| /eval, /themes, /media, /mirror | <0.03 s |
| /neighbours | 2.1 s (PMI needs both tags' counts) |
| /underrated | 0.4 s (50 cards, 494 KB HTML) |
| /path (5 steps) | 6.6 s — one recommend per step, by design |
| /feed/seed | 0.34 s |

Cold (page cache evicted) each of the recommend-backed ones multiplies by
~20–50×: that is the P2 tag-graph item, not a page bug.

## Found during cutover, not caused by it

Go's `/arena` has answered **500** since at least 2026-11-05:
`arena candidates: unable to open database file (14)` — `kindre` cannot open the
mirror. The read half is now served here (`/leaderboard`, `/rank/{id}`,
`/api/v1/arena/leaderboard`, `/api/v1/arena/rank/{id}`).

## Next steps, in value order

0. **Nothing is broken by the archive except the nine writer pages** — they 410 by
   design now. If any of them is wanted back before the migration, `RESTORE.md`
   is three commands.
1. **Vote-store migration** — port `/arena`'s judge path with a parity test on
   the TrueSkill numbers, then delete the 8009 carve-out. That unblocks the
   archive.
2. **Tag graph / embedder (P2)** — removes the 40–60 s cold recommend.
3. **`kindre` as the runtime user** — the unit runs as `alvaro` because `kindre`
   cannot traverse `/mnt/disk-important` (750, alvaro). Needs a group or ACL.
4. One week of no-5xx before the archive criterion is met.

## Standing prompt for /goal (unchanged in shape)

```
Finish the kindred Rust port's remaining parity in ~/code-local/rust/kindred.

Work only from docs/ROADMAP.md's P1 table. Each refused route is refused for one
reason: it writes reader state, and the port is read-only. The migration is the
deliverable: port /arena's judge path (pair selection, TrueSkill update, session)
over /var/lib/kindred/kindred.db so a second implementation cannot corrupt
ratings, with a parity test that replays recorded arena_comparisons and asserts
the resulting mu/phi match the Go numbers within 1e-6. Then /algo, /my-ranking
and /api/v1/taste. Every route gets a gate check in scripts/gate.sh before it is
called done; a route with no check is not done.

When the P1 table has no refused rows left and the gate is green against the
public hostname: delete the 8019 carve-out from
deploy/nginx-kindling-public-8009.conf, stop and disable kindred.service, move
~/code-local/go/kindred to ~/code-local/archive/kindred-go-2026-11-07/, and
record it in ROADMAP.md. Do not archive before the carve-out is empty — a 502 on
/arena is worse than a second repo on disk.
```

## 2026-11-07 — W1–W7 session (algorithms, evaluation, and one honest refusal)

State: **cut over, archived, and now measured**. Twelve commits on top of the archive.

| W | what shipped | the number that proves it |
| --- | --- | --- |
| W1 | opposition only within a tag kind; every repel row states its kind; `verdict_of` has six unit tests | gate asserts `same kind (freeforms)` and `Different kind of tag`; BTS-vs-Batman is now "a different shelf" |
| W2 | NPMI, G², Dirichlet-shrunk lift, `under-powered` when expected < 5 | slow burn × slow romance keeps `lift 5.69× · NPMI 0.33`; a 1-together pair reads `0.02× → shrunken 0.84×` |
| W3 | eight named algorithms, `?algo=`, `&w.` overrides, pool cache, spec v2 | first algorithm 403 ms, every later one **3–4 ms**; `parity ok: 50 pools, 48 algorithm cases, spec version 2` |
| W4 | `/disagree`, and `kindred promote` refusing on a sample | 5 readers → `difference -0.0400  95% CI [-0.1200, +0.0000]`, exit 1 |
| W5 | `kindred eval --dump-users`, paired bootstrap, runs as files, `/eval` lists them | interval printed, NO VERDICT below 30 readers, `/eval` shows `run-… · canon vs full` |
| W6 | Glicko-2 ported and pinned to Glickman's example — **writes refused** | parity `max |dmu| 85.007178 · max |dphi| 49.138744`, and one comparison cannot reach `phi 222.57` (floor 247.19) |
| W7 | backup drill, load test, pool property tests | drill hashes match; load `p50 8 ms / p95 324 ms / p99 438 ms`, 200×200; 40 random profiles keep the pool contract |

Next highest-value row: **W6's `--reset` re-rate** (see DECISIONS.md) — it is the only
path to the nine writer pages that does not require emulating a bug, and it needs a
product decision because it changes 15 displayed ratings.

## 2026-11-07 (later) — R10–R18 closed or corrected

| item | outcome | the proving number |
| --- | --- | --- |
| R10 | already shipped, my "absent" was wrong | `GET /api/v1/mirror/status` → `"age_days"`; gate asserts it |
| R11 | **built** — weak ETag inside the compression layer, 304 on revalidation | `W/"ee8d5b17fe27430d"` → `304/0` on `/recommend`; `/about` and `/` too |
| R11b | **built** — `page_meta()` strips `took_ms`/`pool_cached` from the SSR boot | two requests for one URL were 358,729 bytes each and differed in exactly one field; after the strip the validator is stable |
| R12 | already shipped | `x-kindred-mirror-version` present on health and pages |
| R13 | already shipped — but site-wide, which conflicts with R2 | `web/index.html` line 7 |
| R14 | already shipped | `downloadCsv()` in `Results.svelte` |
| R15 | **built** — movement since the last weight change | badge in the shipped bundle; gate asserts the string |
| R16 | **built** — coverage sentence from `meta.pool` | `considered N candidate works — X sharing a seed tag, …` |
| R17 | already shipped | `Retry-After: 5` on every 503 |
| R18 | **built** — health reports the warm-up's own result | `self_test {seed, items, took_ms: 17594, ok: true}` |

Gate after: **104 passed, 0 failed, 2 skipped** on both `http://127.0.0.1:8031` and
`https://kindred.polarisocial.xyz`.
`cargo test --offline` 50 passed; `node scripts/parity.mjs` → `50 pools, 48 algorithm
cases, spec version 2`.

The lesson that cost an hour is in DECISIONS.md: **a zero grep is not an absence** —
`grep "Retry-After"` misses `header::RETRY_AFTER`, `grep "noindex" src/` misses
`web/index.html`, and a route named `mirror/status` is not the `mirror/age` the
brainstorm asked for.

### Two more bugs, both mine, both in the tooling

- The gate's new R11 branch used `echo "$pub" | grep -q …` under `set -o pipefail`.
  `grep -q` exits at the first match, `echo` takes SIGPIPE, the pipeline returns 141, and
  a **successful** match reads as failure — it reported "neither a validator nor the
  estate chrome" on a page carrying both. Fixed by writing to a temp file.
- The load test counted `429` as a failure. `/api/v1/recommend` allows 120/hour and my
  repeated gate runs exhausted it, so the "load failure" was the rate limiter working.
  429s are now reported and excluded; other non-2xx still fail the run. Measured after
  the fix: `p50 4 ms, p95 204 ms, p99 292 ms, max 351 ms, 106×200, 14×429, 0 other
  non-2xx, RSS 223 MB` → LOAD PASS.

## Next — the mirror is live (SPEC §6c, ROADMAP I1–I8)

**The measurement that reframed it**, taken 2026-11-07 before any code was written:

```
ls -lh ~/kindling-data/ao3_metadata.db      → 1.9G, mtime Nov 7 12:45 (today)
sudo lsof ~/kindling-data/ao3_metadata.db   → python 2357984 3ur (kindling, read-write)
                                               kindred-rs 2374580 3rr (read-only)
crontab -l | grep -i kindl                  → (nothing)
```

The corpus has always been live — `kindling` (Python/Flask, `kindling.service`, :8082)
writes it. `kindred-rs` was the frozen half: `Index::load` once at startup, `Corpus` pool
opened once per process, nothing that notices a new row. So the work, in order:

1. **I2 reload** — rebuild the `Index` *and* reopen the `Corpus` pool (a POSIX rename does
   not move an open descriptor), swap both behind one `Arc`. This is worth more than any
   harvesting code.
2. **I3 stable version** — trigger on a version (`max(updated_at)` + count) that repeats
   across two reads, so a mid-harvest WAL is never read as a state.
3. **I4 budget** — log `reload_ms`; a reload builds 48 MB of index + 10 MB of head on a
   host that swaps, so it is rate-limited and never blocks a request.
4. **I5 freshness** — `stale: true` + `age_days` in `/api/v1/mirror/status`; the field
   exists, the condition does not.
5. **I6 the actual harvest gap** — nothing schedules kindling; `api.py` says it itself
   ("the cron is a mirror endpoint nobody checks"). May be one scheduler line.

I1 (who owns the write) and the shared-component extraction (docs/SHARED-COMPONENTS.md)
are owner decisions and are written up rather than started.

## 2026-11-08, early: readiness, the boot scan, and a gate that measured the host

The item was findability (R2 + R13). It is done — per-page robots, canonical, OG/Twitter,
a sitemap, CORS — but the afternoon went into three things the work exposed.

**1. `X-Kindred-Mirror-Version` was silently absent.** The version string is the mirror's
newest work date, and AO3 spells that `26 Jun 2026`. A space is not a legal header value,
so `HeaderValue::from_str` failed and the insert was skipped with no log line. The gate
said `FAIL no x-kindred-mirror-version` and looked like a middleware problem. Versions are
ISO now (`2026-06-26@116433`), the failure logs instead of vanishing, and a cached index is
re-spelled on load rather than rebuilt for a string.

**2. A restart could leave the site 503 for fifteen minutes.** Two causes, both measured:

- `health` reported `ok:false` until a recommendation had been *built*, so "the corpus is
  loaded and answerable" read as "down". Now `ok` = index loaded, `warm` = a pool exists.
- `Index::load` validated its cache by scanning `works` for `COUNT(*)`, `MAX(id)` and
  `MAX(last_updated)`. On a busy host that scan did not finish in 40 minutes. It is now a
  `stat` stamp (`dev:ino:size:mtime:ctime` of the mirror and its WAL): the index loads in
  the same second, and the log says so (`fingerprint scan skipped`).

**3. The gate was measuring the host, not the site.** Three fixes, each one a false
failure removed rather than a check weakened:

- `python3 - "$BASE" <<'PY'` reads the *script* from stdin, so the `sys.stdin.read()` that
  was supposed to receive the sitemap always got nothing — the reason `sitemap.xml failed
  (parse-failed no element found: line 1, column 0)` appeared gate after gate. The document
  goes in a temp file now.
- The R8 drill counted six assertions from one un-warmed work page: a cold pool build on
  this host is minutes. It warms once with a 600 s timeout, then asserts the budget.
- The R2 work-page checks picked a fresh work id from search (cold) instead of the page the
  rest of the script already fetched (warm), and the header probe had no retry, so a single
  socket miss reported three missing headers.

A fresh eval run is also opt-in now (`KINDRED_GATE_EVAL=1`): it loads the whole index in a
second process, took >10 minutes here, and is a measurement rather than a regression check.
The gate still asserts that the recorded run is listed.

```
$ curl -s -D - -o /dev/null http://127.0.0.1:8030/api/v1/health | grep -i mirror-version
x-kindred-mirror-version: 2026-06-26@116433
$ ./target/release/kindred-rs build-sitemap --out /home/alvaro/kindred-rs-web/sitemap.xml
sitemap: 8 urls under https://kindred.polarisocial.xyz, written to ...   (0.67 s, was 4 m 29 s)
$ fsck of the sitemap: urls=8 bad=0 fail=0
```

Still open from this session: the cold work-page render. `30788489` answers in
milliseconds once its pool is cached and has been measured at over 240 s cold on a loaded
disk; the precomputed tag graph (P2) is the fix, and this host is why it matters.

## 2026-11-09 — whole-site sweep

Every route was crawled (`scripts/crawl-all.py`, dynamic ids from the snapshot and the state DB)
and the pages checked in a browser, not only with curl. Two classes of defect do not show up in a
status code:

  * 200 with nothing under the heading. `/themes/255` printed "60 tags" over zero member rows;
    family 24 prints 3560 and has 2. The heading is now what the page can show.
  * 200 that becomes "This page does not exist" after the SPA mounts. `/stats`, `/today`, `/room`,
    `/mix`, `/opposing` and `/disagree` were missing from the SPA's hand-kept prefix list, so the
    server's page was replaced a second later. The router now trusts the server's payload.

Routes fixed in this sweep, with the measurement that made each one necessary:

  /themes/{id}      claims its stored size over rows it may not have -> states what it has
  /tags/{id}        60 s (95 s+ under load), 1,046,361 B -> snapshot + 8 tags per card, 302,917 B
  /stats            162.9 s first request -> 6.6 ms warm, boot-warmed, never blocks a reader
  /themes/{id}      unknown id answered 200 -> 404
  /arena            410 -> the arena page, linking /arena/vote

Timings on this host are contaminated: while the sweep ran, `darkhold` and `suki` builds held the
box at load 7-35 on four cores. Correctness verdicts above hold; the seconds move by an order of
magnitude between runs.

## 2026-11-09 — soft floors (ROADMAP P2/S2)

`suki` M152 borrow: a tag ranked down by weight, never hidden.

  `KINDRED_FLOORS="gore=0.15,non-con=0.2"` · `--floor gore=0.15` · `&floor=Marvel:0.45` ·
  `&floors=off`. Multiplicative on the final score, capped 0.50 each and 0.60 together,
  reported in `meta.floors`, and rendered on the page in both the SSR and the SPA.

Why not a `soft_floor` table (suki's shape): kindred.db is opened read-only by the server — the
invariant every read rests on, and the reason arena votes go to a file. Floors are config data.

Measured, seed 30788489, n=10: `&floor=Marvel:0.45` changes the order, 17 of 1,200 candidates
carry the tag, the response still returns 10 works; `&floors=off` reproduces the unfixtured order
byte-identically; 0.9 is a 400 naming the cap; an unmatched name reports `applied:false` and says
to check the spelling. Tests 113 passed. Gate: four FLOOR arms. A11Y 79 passed.

Found on the way, in a browser and not in curl: the gravity note and the new floor note were
server-rendered only. The SPA re-rendered the list and dropped both, so the lean was invisible to
every reader with JavaScript. `Results.svelte` and `Work.svelte` now render them with their
toggles.
