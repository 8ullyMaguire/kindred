# Lemmy post

## Title

Kindred: an offline AO3 recommender that answers every page from a single 1.9 GB SQLite mirror

## Body

I built a reader's companion for AO3 that runs as one static Rust binary against a local copy of the metadata — 116,433 works and 3.95 million tag rows — with no database server, no Node, no Python and no network call in any request path. Every page you see is server-rendered HTML; the JavaScript bundle only hydrates it.

**What it does**

- **Recommendations with their reasons** — eight ranking profiles, each defined as a declarative weight vector rather than a code path, and each answer carrying its score components, its evidence, any degraded signals named (never zeroed) and the latency ceiling it was measured against.
- **A real search language** — field prefixes, ranges, `|`/`OR`, `&`/`AND`, `-`/`NOT`, parentheses, prefix wildcards; the same language drives the search box, the filters and the "surprise me" constraints.
- **Surfaces nobody else has** — works the same readers read but the tags say are different (`/opposing`); "more like this, less like that" as the difference of two recommendation pools (`/mix`); the median work of a fandom (`/room`); one deterministic work per day, identical for everyone (`/today`); a reading path that follows the strongest edge step by step.
- **Feeds and a sitemap** — RSS over the computed shelves, an OPML listing only feeds that actually answer, and a sitemap that names the mirror it describes.
- **Statistics without JavaScript** — `/stats` is a set of hand-written SVG histograms whose bars must sum to declared totals, because a chart that cannot be checked is decoration.
- **Honest operator surfaces** — mirror status, reload history, ingest bookkeeping, per-algorithm budgets and a kill switch whose typo is a startup error rather than a silent no-op.

**What it does not do**

AO3 currently answers scripted clients with `418 I'm a teapot`, so the corpus is frozen and the nightly ingest records refusals instead of applying them. The arena holds 16 judged comparisons against a floor of 30, so no ranking has been *proven* better than another — the evaluation is honest about that and prints NO VERDICT below its floor. The taste gravity that pulls every surface toward its owner's preferences is switched off until there is enough evidence to justify it. Fandom-level verdicts exist but cover 29 of 2,716 fandoms, because only 3,706 works in this mirror carry a fandom tag; the page says so rather than pretending.

Live at https://kindred.polarisocial.xyz — it will be slow on the first request after a restart, because the recommendation pool is built from scratch and that costs about forty seconds on this hardware.
