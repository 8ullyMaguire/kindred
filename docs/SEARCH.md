# Search

The search language, what it answers, and how it compares with the two things it has to
be at least as good as: archiveofourown.org's work search and this estate's own
suki.polarisocial.xyz.

Implemented in `src/searchq.rs` (language + SQL) and `src/search_db.rs` (the snapshot),
with a check for every claim in `scripts/gate.sh`.

## The language

```text
expr    := or
or      := and ( ('|' | 'OR') and )*
and     := not ( ('&' | 'AND')? not )*      -- juxtaposition is AND
not     := ('-' | '!' | 'NOT') not | primary
primary := '(' expr ')' | field '(' expr ')' | term
```

Precedence is `NOT` > `AND` > `OR`; parentheses override it. AO3's box accepts `|` and
`( … )` — its help file barely mentions it — so this language has them too.

```
coffee shop au fandom:"Harry Potter" words:>50000 -warning:"Major Character Death"
freeform:"slow burn" complete:false updated:2025 kudos:>=100
tag:"time travel fix-it" sort=kudos
```

| term | meaning |
| --- | --- |
| `coffee` | free text over title, authors and summary, ranked by bm25 |
| `"exact phrase"` | the same, as a phrase |
| `fandom:x`, `character:x`, `relationship:x`, `freeform:x`, `warning:x`, `category:x` | a tag of that type (quote values with spaces) |
| `tag:x` | a tag of any type |
| `rating:mature` (or `e`) | the work's rating column |
| `words:>50000`, `words:1000..5000`, `kudos:>=100`, `hits:`, `bookmarks:`, `chapters:` | numbers, all comparators, ranges |
| `complete:true` / `complete:false` | finished or in progress |
| `language:english` | case-insensitive exact |
| `author:somebody` | substring of the author list |
| `updated:2024`, `updated:2024-06`, `updated:>2024-06`, `updated:2020-01..2021-01` | calendar unit, bound or half-open range |
| `coffee*` | prefix: coffee, coffees, coffeehouse … |
| `fandom:(a \| b)` | a field group: every bare word inside is that field |
| `-<any term>` | the negation (also `!` and `NOT`) |
| `(a \| b) -warning:x` | grouping, with the negation applying to the group or inside it |

Rules worth stating because they are decisions:

- **A bare word is text, not a tag.** Suki makes a bare word a tag because a booru's
  vocabulary is tags all the way down; a fic reader typing "time travel" means the words.
  Tags are named. `tag:slow burn` is the tag `slow` plus the word `burn` — quote it. Inside
  a field group (`fandom:(a | b)`) the bare words *are* that field, because the reader has
  already said which vocabulary they mean.
- **OR costs relevance, and the cost is printed.** bm25 is a property of one FTS5
  expression over one row set. A conjunction puts every text term in that expression and
  ranks exactly. `fandom:x | "coffee"` has no single expression — the tag-matched rows have
  no bm25 score at all — so those queries are ordered by kudos and the page says
  `ranking: popularity` with the reason. Inventing a score would order the page by a
  number that means nothing; refusing the query would refuse one the data can answer.
- **Every filter is in the `WHERE`, before the `LIMIT`.** A filter applied to a page
  after it is built returns short pages forever and hides the rows it was asked to
  remove. Suki calls this SAF-4; the SQL is built in `searchq::to_sql` and its tests
  assert the clause.
- **A refused term is refused by name.** `crossover:true` says the mirror has no
  crossover flag and offers `fandom:a fandom:b` instead; `sort=comments` says there is no
  comment column. A silent approximation would return the whole corpus with a confident
  face.

## The snapshot

`kindred-rs build-search --corpus <mirror> [--out <path>]` writes
`~/.cache/kindred-rs/search.db` (override with `KINDRED_SEARCH_DB`).

It is a second file, not tables in the mirror, because `src/corpus.rs` owns the mirror
and opens it read-only; writing FTS tables there would mean a writable handle in the
server process, which the whole deployment exists to prevent. The file is replaced
whole (`search.db.tmp` → rename), so a reader holding the old inode answers from a
consistent snapshot and the next request opens the new one.

```text
works(id, title, authors, summary, rating, word_count, hits, kudos, bookmarks,
      chapters, complete, language, updated_days)
fts(title, authors, summary)    -- FTS5, external content, unicode61 remove_diacritics 2
tags(work_id, name NOCASE, kind)
meta(key, value)                -- schema, built_at, works, tags, mirror
```

Rebuild it after a harvest, and that is wired: `kindred-ingest.service` runs
`build-search` as its `ExecStartPost`, so a run that changed the mirror rebuilds the
snapshot in the same job (measured: 169 s for 116 433 works / 3 997 637 tag rows, 505 MB).
If the harvest fails — as it does today, AO3 answers `418` — the mirror did not change and
there is nothing to rebuild, so the post step does not run.

The server opens the snapshot **per request**, and `build-search` replaces it by rename.
A reader mid-query keeps the old inode and answers from a consistent snapshot; the next
request opens the new one. No reload, no version protocol, no request that can catch a
half-written file.

## Measured

Built 2026-11-07 against `ao3_metadata.db` (116 433 works, 3 997 637 tag rows).

| check | result |
| --- | --- |
| `cargo test --offline` | 43 lib tests, 0 failed (19 of them the language) |
| snapshot build | see the run below |
| `q=coffee` vs `q=coffee freeform:"slow burn"` | the filter narrows the set (gate) |
| `q=words:<1000` | every returned work is under 1000 words (gate) |
| `q=freeform:"slow burn" -freeform:"fluff"` | strictly fewer matches (gate) |
| `sort=kudos` | first three in descending kudos (gate) |
| `sort=comments` | HTTP 400 naming the missing column (gate) |
| `q=zzzqqxwv` | `total: 0`, page renders "No works match" (gate) |
| `(freeform:"slow burn" \| freeform:"fluff")` | 19 865, more than either branch (12 000 / 9 636) (gate) |
| `(A \| B) -B` vs `A -B` | identical totals — the group and the negation are the same set (gate) |
| `fandom:("harry potter" \| "naruto")` | 50, more than either fandom alone (gate) |
| `fandom:x \| coffee` | `ranking: popularity` plus the note (gate) |

### Latency, measured on the live snapshot (116 433 works)

| query | total | server `took_ms` |
| --- | --- | --- |
| `coffee` | 556 | 4 |
| `coffee freeform:"slow burn"` | 99 | 5 |
| `(freeform:"slow burn" \| freeform:"fluff") words:>50000` | 10 349 | 115 |
| `fandom:("harry potter" \| "naruto") -kudos:<100` | 27 | 214 |

The conjunctive path is the fast one (a single `MATCH` join); OR pays for the correlated
subquery per text leaf. That is the shape of the cost, not an accident: a query that asks
two questions in one gets two lookups.

## Parity with AO3 and suki

| capability | AO3 | suki | kindred |
| --- | --- | --- | --- |
| free text | yes (title/summary/author/tags, its own engine) | yes (FTS vector) | yes — FTS5 + bm25 over title/authors/summary |
| boolean structure | yes (`\|`, parentheses) | no | yes (`\|` / `OR`, `( … )`, `NOT`, precedence) |
| field groups | no | no | yes — `fandom:(a \| b)` |
| wildcards | no | no | yes — trailing `*` prefix queries |
| tag filters by type | yes (6 types) | yes (5 categories) | yes (6 types + `tag:` for any) |
| negation | yes (exclude filter) | yes (`-term`) | yes (every term kind, `-`, `!`, `NOT`) |
| numeric ranges | yes (words/kudos/hits/bookmarks/comments) | yes (`width:`, `fav:`, ranges) | yes (words/kudos/hits/bookmarks/chapters, comparators + ranges) |
| date windows | yes (updated, posted) | yes (`date:`, `age:`) | yes (`updated:` unit/bound/range) — no posted date in the mirror |
| completion | yes | n/a | yes (`complete:`) |
| language | yes | n/a | yes |
| author | yes | yes (artist) | yes — substring |
| sort | best/kudos/hits/bookmarks/comments/words/updated/posted | new/top/for-you/blend/arena/garden/cluster | relevance/kudos/hits/bookmarks/words/updated |
| paging | page numbers | cursor + clamped limit | offset + clamped limit (1..100) |
| facets / narrow-by-tag | sidebar counts | facets | facets on `/search` and `?facets=1` |
| per-field hints in the UI | form widgets | field whitelist beside the parser | field rail generated from `searchq::FIELDS` |
| comments count | yes | n/a | **no column in the mirror** — `sort=comments` refused by name |
| posted date | yes | n/a | **not harvested** — `sort=posted` refused by name |
| crossover flag | yes | n/a | **not stored** — `crossover:` refused, with the two-fandom alternative |

Kindred's superset over both, in the places a reader notices: tag-type filters AND free
text in one query, every term negatable, ranges and bounds in the same field syntax, and
a landing page that says what the query was understood as before showing results.

## What is not here

- No fuzzy matching or stemming: FTS5's `unicode61` tokeniser with diacritic folding,
  not `porter`. A search for `loving` does not find `love`; AO3's engine does stem. This
  is a real gap and is recorded as ROADMAP R1b rather than papered over.
- No synonym/alias resolution: the mirror's `tags` table is the canonical names it
  harvested, with no alias table, so `miku` and `hatsune miku` are two tags here (suki
  has `tag_alias`; kindred has nowhere to get one from while AO3 is closed).
