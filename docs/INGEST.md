# Ingest — `kindred-ingest`

The writer. Replaced the archived Python harvester (`kindling`) on 2026-11-07.

```
kindred-ingest --db /home/alvaro/kindling-data/ao3_metadata.db --status
kindred-ingest --db … --refresh-incomplete 200 --delay 3
kindred-ingest --db … --tag "slow burn" --pages 3
kindred-ingest --db … --ids 30788489,10057010 --dry-run
```

Exit codes are the contract the timer depends on — measured:

```
missing --db path      → 1   "mirror not found: …"
no --tag/--ids         → 2   usage
fetch refused (418)    → 1   "0 works applied, 1 failed"
```

`0` everything fetched was applied · `1` something failed, including a missing mirror
(and `--status` says what) · `2` refused to start on its arguments.

## It is a separate binary, on purpose

`src/ingest/` and `src/bin/kindred_ingest.rs` are behind `--features ingest`. The server
binary therefore does not link an HTTP client or an HTML parser at all — not even an
unused one:

```
$ strings target/release/kindred-rs | grep -c "kindred-ingest/0.1"     → 0
$ strings target/release/kindred-rs | grep -ci rustls                  → 0
$ strings target/release/kindred-ingest | grep -c "kindred-ingest/0.1" → 1
```

A two-binary release is smaller than the risk of "we'd never call it from a request
path" being a promise rather than a property of the build.

## One writer, and it is this

The mirror is `ao3_metadata.db` (1.9 GB, WAL). Exactly one process may hold it open for
writing. `kindred-rs` opens it `SQLITE_OPEN_READ_ONLY` + `query_only=ON` +
`busy_timeout=5000`, and notices changes with `PRAGMA data_version` (see
`docs/SPEC.md` §6c). Two writers is how a corpus gets corrupted; `RESTORE.md` in the
archive says the same thing from the other side.

## What a run does

1. Picks its targets: `--refresh-incomplete N` (works with `complete = 0`, newest
   `update_date` first), `--ids`, or a `--tag` listing walk.
2. Fetches one page at a time, `--delay` seconds apart, `--retries` attempts per URL.
   A **429 / 503 / 418 stops the run** rather than retrying through the refusal.
3. Parses against the AO3 grammar the project committed to — `li.work.blurb`,
   `h4.heading`, `ul.tags.commas`, `blockquote.userstuff.summary`, `dl.stats` for a
   listing; `h2.title`, `h3.byline`, `dd.<type>.tags`, `dl.stats` for a work page.
4. Upserts in one transaction per work: the work row and **its whole tag set**
   (delete-then-insert, so a removed tag really goes).
5. Records the run in `ingest.db` — including the refusals.

## The rules that keep the corpus honest

- **A zero is not an update.** A parsed `0` never overwrites a stored non-zero. AO3
  sometimes renders a blurb without a stats block; writing `kudos: 0` over `42` would
  quietly deflate every popularity signal. The guard names each field it kept, and the
  run prints it.
- **A selector that stops matching produces no row.** `parse_listing` returns `None` for
  a blurb with no title, no id or no tags; `parse_work` returns `None` without a title or
  tags. A page that yields nothing fails the run instead of recording an empty harvest —
  markup drift must look like drift, not like an empty fandom.
- **A failed run must not look like an empty one.** Every failure is a row in `runs`
  with its reason. This matters today: AO3 answers
  `418 I'm a teapot` to non-browser clients, and a run that reported "0 works" without
  saying why would be indistinguishable from a tag with no works.

## The schedule

`kindred-ingest.timer` (user unit, enabled 2026-11-07):

```
OnCalendar=*-*-* 04:30:00
RandomizedDelaySec=1800
Persistent=true
```

200 incomplete works × (3 s delay + fetch) ≈ 15–25 minutes, `Nice=15`,
`IOSchedulingClass=idle`, `TimeoutStartSec=3h`. Its `ExecStartPost` then runs
`kindred-rs build-search` (~2.8 minutes), because search reads a snapshot of the mirror and
a harvest that search never sees is half a harvest. The step only runs if the ingest
succeeded: a refused harvest changed nothing to rebuild. The reload it triggers is the server's
business, not the timer's: the server sees `data_version` move and rebuilds.

## Measured, 2026-11-07

The archive is **blocked** for scripted clients. Three works selected, three failed, none
written, and the state DB has the reason:

```
$ kindred-ingest --db … --refresh-incomplete 3 --delay 1 --retries 0
refresh-incomplete: 3 work(s) selected
kindred-ingest: work 30895076: … failed after 1 attempts: 418 I'm a teapot
kindred-ingest: work 33604732: … failed after 1 attempts: 418 I'm a teapot
kindred-ingest: work 33831910: … failed after 1 attempts: 418 I'm a teapot
done: 0 works applied, 3 failed            (exit 1)

$ ls -l --time-style=+%H:%M ao3_metadata.db
1947590656 12:45          # untouched
$ sqlite3 ingest.db "select count(*), max(finished) from runs;"
3|2026-11-07T20:24:50.607750710+00:00
```

That is the correct behaviour for the archive's current state, and it is the reason the
parser is tested against captured fixtures (8 tests in `src/ingest/`) rather than only
against the live site: the ingest must be provably correct on the day the site answers
again.

## Limits, stated rather than implied

- No crawl of users, series, collections or author pages. `--tag` walks one listing.
- No deletion handling beyond recording a 404 (row I7).
- No HTML entity decoding beyond what `scraper` does; `summary` is stored as inner HTML,
  which is what every existing row carries.
- The parse is not rate-limit aware beyond the fixed delay — it does not read
  `Retry-After`.

## Sidecars the server reads (never builds)

| file | built by | what it is |
| --- | --- | --- |
| `~/.cache/kindred-rs/search.db` | `build-search` | the FTS5 + tags snapshot every search surface answers from |
| `~/.cache/kindred-rs/lists.json` | `build-lists` | the four landing shelves, each pick with its sentence |
| `~/.cache/kindred-rs/fandom-edges.json` | `build-fandom-edges` (1.5 s) | fandom-level verdicts over the freeform vocabulary: highest and lowest non-zero cosine per fandom |

`kindred-ingest.service` runs `build-search` in `ExecStartPost`; run `build-lists` and
`build-fandom-edges` after it whenever the mirror has moved, or the pages keep answering from
the previous snapshot and say so (the sidecars carry the mirror version they were built from).

