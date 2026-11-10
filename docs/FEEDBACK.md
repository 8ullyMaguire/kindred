# Feedback, the reader field, and the instance theme

**Status:** decided 2026-11-10 (owner), spec-grade, **nothing built**. This document is the contract
that a build plan works from. Where it disagrees with `docs/SPEC.md` §6a/§6a-bis, this document is
newer and wins — §6a-bis carries a pointer and a recorded reversal.

It implements `~/secondbrain/10-Projects/gravity-model.md` in kindred: an **instance field** (what
this instance is for), a **reader field** (what this reader likes), and a blend of the two on every
ranking surface, with the reader's share of their own field shrinking as they use the site.

---

## 1. What this changes about the product

Kindred is stateless today: the only per-reader thing is `localStorage` (the last 30 opened works) and
the arena's votes. This adds the first **per-reader store**, which is a bigger change than the ranking
arithmetic — it brings identity, retention, decay, erasure and an admin surface that must not exist.

Three consequences are decided here rather than discovered later:

1. **A reader key, not accounts.** Personalization does not need accounts; portability needs a key.
2. **Import before feedback.** The instance field was built from an export (291 works offered → 161
   matched), not from a rating UI. Readers get the same door.
3. **The instance field gets an anchor and a layer.** Everything else decays into a recency echo.

## 2. Identity: an opaque reader key

| decision | value |
|---|---|
| what | 128-bit random, base32, `rk_…`. No email, no password, no display name |
| where | first-party cookie + `localStorage`, both cleared by one button |
| portability | the reader can copy a **recovery code** (the same key) to another browser; that is the whole account system |
| erasure | one route deletes every row for the key and writes a tombstone with no payload. No soft delete |
| what is stored | the key, the reader's feedback events, the reader's imported bookmark ids, a created/last-seen timestamp |
| what is never stored | email, IP, user agent, referrer, free text, other readers' data |
| operator visibility | the operator may not read a reader's field. There is no admin page for it, and none is planned |

Accounts are **refused for now** with a reason, not deferred vaguely: password reset needs email, email
needs a deliverability story and a PII obligation, and none of that buys a single recommendation. If
accounts ever arrive they attach *to* the key (upgrade), they do not replace it — so no schema here
assumes the key is permanent.

## 3. Feedback: one ladder, not three signals

A reader can say four things about a work, and they are rungs of one ladder rather than three
independent numbers to add together:

```
seen  <  kudos  <  save (favourite)  <  rating (0.5–5.0 in half steps)
```

- **Store the event** (`reader, work, rung, half_steps?, at`) and **fold the field to one number per
  (reader, work)**: the highest rung reached, with the rating value when that is the rung. Summing
  `kudos + save + 4.5` counts the same enthusiasm three times and makes the weights unfalsifiable.
- **Ratings are integers in half-steps (1..10)**, never floats. `4.5` is `9`. A float rating is a
  rounding decision distributed across every downstream aggregate.
- **Decay is applied to evidence, not only to weight.** `contribution = rung_weight × 0.5^(age/half_life)`.
  Decaying the weight alone lets one old five-star keep full authority through `Σw·e/Σe`.
- **On-site feedback never touches corpus popularity.** The mirror is frozen at 116,433 works with AO3's
  own kudos. A reader's kudos here is a fact about the reader. Writing it into the corpus would make the
  mirror stop being the source of truth and give `kudos:>` in the search DSL two meanings.
- **Weights are declared, per rung, in one table** (starting values; the replay prices them, §9):
  `seen 0.2 · kudos 1.0 · save 2.0 · rating 1.5 × (half_steps/10)`.

**Feedback is not only for what we showed.** A reader can rate or save any work they can find, and the
first-class door is an **import** (§4). If the only feedback path is the recommendation surface, the
reader field can only ever confirm what the ranker already believed — a field built from its own
impressions.

## 4. Import before feedback

Accept an AO3 bookmark export (CSV) or a pasted list of work URLs/ids. The build prints
`offered N → matched M`, exactly as `build-profile` does for the owner, and names the ids that did not
match rather than dropping them silently.

Measured precedent, same corpus, same matcher: **291 offered → 161 matched** for the owner profile.
That is both the reason to do it (a 200-work field in one upload) and the reason to print the rate (a
44 % miss rate is a fact about the matcher, not about the reader).

Documents that are imported are the reader's own; they are stored as ids plus the export's date, and
they count as `save` rung at their date. Nothing about the import is published.

## 5. The instance field: an anchor, a layer, and declared sources

The estate model wants the instance field to be "an aggregate with a provenance, not a shelf of the
operator's favourites". Today kindred's fold has length one. It becomes three sources, declared in one
sidecar at `~/.cache/kindred-rs/instance-sources.json`:

```json
{ "sources": [
    { "id": "anchor",   "kind": "bookmarks+pins", "weight": 1.0, "decay": null,      "provenance": "owner:161 works, 2581 tags" },
    { "id": "feedback", "kind": "site-events",    "weight": 0.5, "decay": "per-rung", "provenance": "counted at boot" },
    { "id": "affinity", "kind": "readers",        "weight": 0.25,"decay": "per-rung", "provenance": "selector: §7", "enabled": false }
  ] }
```

- **Anchor does not decay.** The owner's bookmarks and pins are what the instance is *for*; letting them
  decay means an idle owner's site drifts to whatever their readers liked last month.
- **Pins are tag evidence, never item boosts.** A pinned work contributes its tags as **one work of
  evidence** — the same as one bookmark — so five pins cannot outvote 161 bookmarks unless a tag appears
  *only* in the pins, which is exactly the case worth amplifying. Its own position on a ranking does not
  move; where a pinned work is shown for being editorial, it is on a labelled shelf and says so.
- `Σw·e / Σe` survives all of this unchanged: `e` is decayed evidence per tag, `w` the tag's fold weight.
- **A change budget on the instance field**: no more than 10 % of the field's total weight may be
  replaced per week. One enthusiastic reader, or one batch of ratings, cannot rewrite the theme. This is
  a cap on movement, not on admission.

## 6. The reader field

- Built from the import and from on-site events; one number per work, decayed by age.
- **Evidence floor.** Below 10 works of evidence the field is not used and the surface says so (the
  repo's rule: absence is named, never a silent zero). Below that, ranking is the instance field plus
  intrinsic signals, which is what a stranger gets anyway.
- **Decay** with a half-life per rung (starting proposal: kudos 180 d, save 365 d, rating 540 d —
  priced by §9, not asserted).
- **The reader may see their own field** — their top tags and the works that put them there. That is
  invariant 4 ("the reader field belongs to its reader") and it reveals nothing about the instance.
- **Nobody may see anyone else's**, and there is no operator view. Not a hidden tab, not a debug route.

## 7. Affinity sources (off by default)

Enabling `affinity` admits readers as sources into the instance field. Four requirements, each of which
is a bug if skipped:

1. **Affinity is computed on signals we did not show them** — their imports, not their on-site feedback.
   Computed on shown items, affinity selects for agreement with the thing it is selecting with.
2. **A floor of evidence**: ≥ 25 works, else they are not a source.
3. **Novelty weighting**: a contributing reader's weight is multiplied by the share of their evidence
   that sits in tags the anchor does not carry. The value of a second source is **coverage**, not
   agreement; without this the fold of three behaves like a fold of one with a bigger coefficient.
4. **Declared weight below the anchor's**, and the eligibility list is printed to the operator log at
   boot with counts — never a public list, never a per-reader disclosure.

## 8. The blend, the guards, and what is measured before it ships

```
rank_S(item, r) = (1 − g_S(u_r)) · local_S(item, r) + g_S(u_r) · instance(item)
```

`g` is a per-surface constant today and becomes `g(u)` only once a reader field exists — a ramp with no
reader to ramp over is a constant wearing the ramp's name.

**Guards, in the order they can fail:**

| guard | rule | why |
|---|---|---|
| exploration share | ≥ **15 %** of slots on a personalised surface come from a pool that is *not* instance-blended | without it the reader field is built only from instance-weighted impressions, and convergence measures the instance, not the reader |
| held-out non-inferiority | shipped default only if the paired 95 % CI lower bound on held-out recall@10 ≥ **−0.010** against the current ranker | the house rule; a tie does not earn a default |
| recall floor | the personalised arm must beat the popularity floor by **≥ 1.25×** | a personalised list that does not beat popularity is a buy-sort with extra steps |
| coverage guardrail | distinct works served per reader per week must not fall below **0.8×** the pre-change value | a metric that wins by serving the same ten works has made the product worse |
| instance movement | ≤ **10 %** of field weight replaced per week | one reader cannot rewrite the theme |
| ceiling | `g_max < 1.0` on every surface, and **0.12** in kindred since 2026-11-10: 0.30 was measured at **−4.45 points of recall@10** (ROADMAP FB1c), so the ramp's ceiling is a value with a measurement behind it | disagreement stays representable, and the pull does not become the ranking |

**Convergence, stated as two numbers.** The claim is not "readers become more similar to me"; it is:

> after 20 sessions, mean cosine between a reader's field and the instance field exceeds the control
> cohort's (readers with `g = 0`) by **≥ 0.05 absolute**, **and** that cohort's held-out recall@10 is
> non-inferior within −0.010.

Both halves or it is not a result. Agreement that rises while held-out satisfaction falls is the
feature working and the product failing.

**Pre-registered, before any of it is built:** the replay instrument in §9 runs first, at the starting
values above, and its numbers set the weights. Changing a weight afterwards is its own pre-registered
run — not a knob turned until the number looks right.

## 9. The replay instrument (build this first)

180,697 interactions and 5,892 readers with ≥3 works are enough to simulate the loop offline, before any
schema exists. **One fact limits what the simulation can claim, and it is measured, not assumed:**
`interactions` in the snapshot is `(user_id, work_id)` and carries **no timestamp** — `sqlite3 search.db
"select count(*) from interactions"` → 180,697, and there is no date column to select. `works.updated_days`
exists for 115,699 of 116,433 works, but it is the *work's* update date, not the reader's action.

Consequences, written here so the replay is not read as something it is not:

- **The split is a seeded mask, not a temporal holdout.** The report must say "masked split; the corpus
  carries no interaction dates" beside every number, because a masked split is the weaker rung and a
  reader will otherwise assume the stronger one.
- **Arrival order is synthetic** (seeded shuffle of each reader's training signals). That is acceptable
  here because the thing under test is *how much field has accumulated*, not real elapsed time — the
  ramp is a function of signal count. It will not validate the decay half-lives; only real dates can.
- **Real dates start at FB4.** The feedback log carries `at` from its first row, so the next replay after
  that is genuinely temporal and can price the half-lives against actual gaps between a reader's signals.

For 200 readers, feeding their own bookmarks through the proposed blend in seeded order: record

1. **held-out recall@10** against the popularity floor and the current tag ranker, paired by reader;
2. **drift**: cosine between the reader's field at session 1 and at session 20, and the share of that
   drift explained by what was *shown* versus what they *kept*;
3. **coverage**: distinct works served per reader, and the top-decile concentration.

Decision rules, written here so the build cannot move them:

- If the personalised arm misses the recall floor (1.25× popularity) or the non-inferiority bound, **the
  ramp does not ship**; the instance field and the reader field may still ship separately if each clears
  its own rule.
- If drift is dominated by "shown" rather than "kept", **the exploration share rises before anything
  else is tuned** — the loop is the defect, not the weights.
- Fewer than 150 usable readers on any arm is **NO VERDICT**, reported as such, not padded.

## 10. Storage

Kindred has no mutable relational store; the profile is sidecar JSON and arena votes are JSONL. This
becomes the first concurrent-write store, and it is decided here rather than improvised:

- **Append-only feedback log** (`feedback-events.jsonl`, later a table if volume demands it) as the
  source of truth: every event carries `rk, work, rung, half_steps, at`. Decay is a pure function of
  `at`, so any field is recomputable from the log and a bug in the fold is a rebuild, not a data loss.
- **Materialised fields in memory at boot**; rebuild on log change; compaction rewrites one line per
  (reader, work) at fold time.
- **`src/corpus.rs` remains the only owner of the corpus.** The feedback log is state, in a different
  directory, owned by a single new module. That is an explicit amendment to "corpus.rs is the only
  SQLite owner", not a second database smuggled in — and the amendment is written into SPEC §4.
- **Erasure** deletes a reader's lines and leaves a tombstone `{rk_hash_prefix, deleted_at}` with no
  payload, so a deleted key cannot be resurrected by a stale cache.

## 11. What must never ship

- A field, page, sentence, badge, class name, JSON key, feed, sitemap entry or error message that says
  the instance exists or which items it favours. Silently applied, docs only.
- A "you are N % aligned with this instance" surface. It is the one number that makes the mechanism
  legible, and it is the leak in a friendlier font.
- Public ratings or averages per work. A 4.5 from two ratings is not a quality claim, and it is
  moderation nobody asked to do.
- An admin view of any reader's field, including the operator's own.
- Writing on-site feedback into the corpus's counters.
- `g_max ≥ 1.0` anywhere, or a `?g=` request parameter as a mechanism.
- Decay applied to the anchor, or a field with no floor below which it is not used.

## 12. Refusals, with reasons

| refused | reason |
|---|---|
| accounts now | password reset → email → deliverability and PII obligations, for zero recommendation gain. The key covers portability |
| three additive feedback signals | they are one ladder; summing counts the same enthusiasm three times |
| half-star averages shown per work | false precision, invites a canonical score the frozen corpus does not have |
| pins boosting their own work's score | that is the operator's favourites shelf the estate model names as the failure mode; pins seed tags instead |
| a static instance-wide `g` reported as a "ramp" | the estate model rejects it: unobservable as a change for one reader |
| affinity computed on shown items | circular: it selects readers for agreeing with the thing it selects them with |

## 13. Build order

1. **Replay instrument** (§9) — no schema, no routes, no keys. Numbers first.
2. **Reader key + import** — identity and a reader field with an evidence floor; the highest-value door.
3. **The feedback ladder** — one endpoint, the event log, the fold, decay, erasure.
4. **Instance field with three declared sources** — anchor + feedback + (disabled) affinity sidecar.
5. **The ramp and the exploration share** — only after steps 1–4 clear their pre-registered rules.
6. **Affinity sources** — last, off by default, and only if §9 shows coverage gain.

Every step ships with its gate arm in the same commit, as the repo requires, and a step that misses its
rule is recorded as a refusal in `docs/ROADMAP.md` rather than tuned until it passes.
