# discovery-index v1 — the sidecar format, as a document

kindred already carries four precomputed artefacts. Each was built to solve one cold path, and
each solved it the same way, which is the reason this is written down once instead of four
times: **anything a request would otherwise derive about a frozen corpus is built offline,
stamped with the corpus it describes, loaded at boot, and served by lookup.**

The format is a document rather than a crate because the *builders* are per site — suki's
corpus, stash-box's corpus and kindred's have nothing in common but the shape of the problem.

## The four artefacts in kindred, and what each replaces

| file | size | shape | replaces at request time |
|---|---|---|---|
| `index-v1.json` | 49 MB | JSON | one scan of the 1.9 GB mirror at boot |
| `search.db` | 583 MB | SQLite (own file, never ATTACHed) | tag pool, neighbour pool, collab, summaries, FTS |
| `tag-graph.bin` | 12 MB | binary, this format | `cooccurrence_edges` (7.75 M rows, 2.2 s per tag cold) |
| `embeddings.bin` | 193 MB | binary, this format | cosine between work vectors (no model at runtime) |

Measured effect of the pattern in one line each: boot scan skipped by a stamp (a `COUNT(*)` over
the mirror did not finish in 40 minutes on a loaded disk); `/recommend` cold 217 s → 11.3 s;
the tag-graph half of a cold pool 125 s → seconds; a semantic axis at 0.5 ms/pool with no model
linked into the server.

## The binary layout

```
offset 0    magic     8 bytes, ASCII, site-aware but stable   e.g. "KEMBED01", "KTAGGRPH"
offset 8    version   u32 LE                                   refused when the reader is older
offset 12   dims      u32 LE                                   entries per row (vectors) or 0
offset 16   stamp     len u32 LE + utf8 bytes                   "<max(updated)>@<count>"
offset …    rows      fixed-width per entry, site-defined
```

Rules, each one learned by getting it wrong:

1. **The magic is per artefact, not per format.** `KEMBED01` and `KTAGGRPH` do not share a
   header struct in code, and that is deliberate: the headers *are* different (dims vs edges),
   and a shared reader would grow a mode flag — the `product:` parameter in disguise.
2. **A wrong version is a refusal with both numbers.** `embeddings version 2, this build reads
   1` is a log line an operator can act on; a silently-ignored file is a mystery feature.
3. **Normalise and finiteness-check on load, and name the offending row.** A file from another
   build must not skew a ranking quietly.
4. **Stale is a named warning, never a silent disable.** The stamp is
   `<max(updated)>@<count>` from the corpus; a mismatch logs at boot and is published in
   `/api/v1/health`. A sidecar that turns itself off invisibly converts one stale file into a
   feature that vanished, and the operator then has two problems.
5. **Zero is a valid length and an invalid id.** A reader must accept an empty artefact (a host
   that never built one behaves exactly as it did before the feature existed) and must refuse
   an id outside the table rather than reading the neighbouring row.

## What a stamp has to contain

`max(updated)@count`, not a file hash and not an mtime.

- A corpus **mtime moves when a read-only connection opens a WAL database**, so an
  mtime-keyed cache rebuilds for nothing — measured, and it was the bug that made a cache
  pointless.
- A hash of the corpus is a multi-minute read at boot, which is the cold path the sidecar
  exists to avoid.
- `(max(updated), count)` moves on both an append and an update, and it costs one indexed
  query that the mirror answers instantly.

## Builders are per site; readers are ~80 lines

The contract for a builder, in the order that matters:

1. **Refuse to write a partial artefact.** A sharded build writes shards and merges; a merge
   deduplicates by id before writing the header (without that, two overlapping shards produced
   500 rows for 300 works, and the header disagreed with the body).
2. **Print throughput per phase**, because a build that takes minutes without output reads as a
   hang (`works 8.8/s`, `tags 41/s` — those are the numbers on the reference host).
3. **Write atomically**: temp file then `rename`. A reader may be running.
4. **Stamp with the corpus it read**, not with the corpus it intended to read.

## When NOT to invent an artefact

An artefact is a claim that the data is frozen or that staleness is survivable. Three cases
where kindred decided against one:

- **Arena votes** — appended to a file, one writer, no precomputation.
- **Reader-visible state** (marks, floors per request) — request-shaped, not corpus-shaped.
- **Anything whose cost is one indexed query** — the sidecar would add a rebuild step to the
  deploy and save nothing.

## Adoption by another site

- **suki**: the tag-graph and vector shapes map directly (tag ids, image ids), and its images
  are frozen, so the stamp rule is safe.
- **stash-box / stashforge**: same shape, different entity, and "similar" means something else
  — the artefact is still worth it (their similarity queries are joins), but their golden set
  has to exist before the numbers mean anything.
- **Do not** share a snapshot file between sites. The format is shared; the file is a claim
  about one corpus.

## What is not in this format, on purpose

No schema evolution, no compression, no partial reads, no memory mapping requirement. Each was
considered and each can be added by a version bump when a measurement asks for it: `mmap` of the
193 MB vector file is the next candidate, and it changes the loader, not the layout.
