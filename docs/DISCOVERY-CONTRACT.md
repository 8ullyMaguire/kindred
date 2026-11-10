# The discovery contract — the nouns, and who owns each one

Written after K1's instrument and before the crate exists, on purpose. A crate extracted
*out of* a working engine inherits that engine's accidents; a crate extracted *against* a
contract inherits the problem. This file is the contract: ten nouns, each marked **data**
(comes from the site's corpus), **policy** (the site's opinion, never shared) or **caller's**
(the site implements it and the crate must not care).

The estate rule this implements, from `polaris-estate-programme.md`:

> Share nouns and interfaces, never databases or policies.

And the shape check from ADR 0001: **if any of this needs to know it is serving fanfiction,
images or links, the abstraction is wrong.**

---

## 1. Seed

**Caller's.** The entity a recommendation starts from, as an opaque `u32`/`i64` the caller
defines. kindred: a work id. suki: an image id. Nothing in the crate may assume ids are
contiguous, ordered, or that a missing id is an error — `WorkNotFound` is a caller concept.

## 2. Candidate

**Data.** `(Id, &[TagId])`. Tags are opaque integers; the crate never parses a tag, never
knows a taxonomy, never checks a `kind`. Two candidates are related **only** through the
tag sets the caller supplies.

## 3. Source

**Policy, declared.** The paths that propose candidates. kindred has three:

| source | what it asks | kindred's budget |
|---|---|---|
| `Tags` | works sharing the seed's rarest tags | the pool cap |
| `Collab` | works the seed's readers also bookmarked | 400 |
| `Neighbours` | works sharing a *co-occurring* tag, not a seed tag | pool cap / 2, min 50 |

A site declares which sources it has and how many candidates each may propose. A site with
no interaction table simply does not declare `Collab` — and that must be visible in the
answer, not silently absent (§7).

**Measured today (kindred, 200 held-out readers):** see `docs/ROADMAP.md` K1. The
per-source *only* column is the cost of removing a source and is the number a pool change
must be argued against.

## 4. Signal

**Caller's arithmetic, crate's contract.** The trait is the whole interface:

```rust
pub trait Signal {
    fn name(&self) -> &'static str;
    /// `None` means THIS SIGNAL COULD NOT RUN for this candidate — not "scored zero".
    fn score(&self, seed: Id, candidate: Id, tags: &[TagId]) -> Option<f64>;
}
```

`Option` is not a convenience. Three estate recommenders today disagree about "no
evidence": one returns `0.0`, one `None`, one `None` plus a named degradation. `0.0` is a
claim (this candidate is bad); `None` is a fact (this signal has nothing to say). Confusing
them is why a profile below its evidence gate can look like a ranking opinion.

Signals must return roughly `[0,1]`. An unbounded raw value (kindred's neighbourhood vote
SUM once ranged 20–130) lets one signal decide every ranking, and then no weight tuning can
change anything — five ablations came back byte-identical, which reads as "the tune does not
matter" and is actually "one arm is the ranking".

## 5. Profile

**Policy, declared; the SHAPE is the component.** A named map of signal name → weight with
**Σw = 1.0**, validated in the constructor. The validation is the shared part: it is what
makes "weight 0.12 of the ranking" a true sentence, and what stops a profile from silently
ranking on a different scale (kindred shipped that bug: identical ratios at sum 1.66 vs 1.0
gave different orderings).

The weights themselves are the site's taste. They never travel.

## 6. Blend (a prior, not an eighth signal)

**Policy, declared, with a cap.** A prior — owner taste, a reader's dial, an embedding lean —
is applied as a **capped convex blend**, never registered as another signal:

```
score' = (1 - λ) · score + λ · prior(c)      λ ≤ cap, default 0.30
```

Registration would renormalise Σw = 1 for every profile and invalidate every stored tune and
browser parity fixture. The cap is the safety device: above ~0.30 the prior stops being a
lean and becomes the ranking.

**Disclosure is the site's policy, and it is a two-value declaration:** `silent` (nothing on
any surface names it) or `summary` (a startup-time declaration that a lean exists, its
weight and its cap — never the profile contents, never a per-candidate contribution: two
requests differing by one candidate recover the profile by subtraction).

## 7. Degradation

**The crate's output, the caller's rendering.** A named list of what could not run:
`["collab", "embedding"]`. Never an empty list rendered as "all good", never a zero score.
kindred renders it in `meta.degraded`; the rule it enforces is *absence is published*.

## 8. Budget

**Policy, validated.** `Source → usize`, with Σ ≤ pool cap. Validation refuses a budget that
exceeds the cap rather than truncating silently, because silent truncation is how a pool
"loses" a source nobody noticed was declared twice.

## 9. Floor

**Policy, declared; soft by construction.** `at_least: usize` of the top-k reserved for
candidates matching a predicate, applied by **multiplying, never filtering**. A floor that
filters is a different product (a filter the reader cannot see is worse); a floor that
multiplies is a promise about the list ("two slow burns, even if they rank lower") that the
page can state and a test can assert.

## 10. Answer

**The response shape.** Items in rank order, the degradations, and the pool report
(per-source counts, scored, returned). The pool report is not decoration: it is the only
place a caller can see that a source is inert, and an inert source is indistinguishable from
a broken one without it.

## 11. Stamp (sidecars)

**Format, not code.** Every precomputed artefact carries:

```
magic b"KINDRED\x01" | version u32 | dims u32 | stamp: "<max(updated)>@<count>" | rows
```

Three rules, all learned by getting them wrong:

1. **Stale is a named warning, never a silent disable.** A sidecar that turns itself off
   invisibly converts one stale file into a mystery feature.
2. **Builders are per site.** A builder knows its corpus; the reader is ~80 lines against
   the spec.
3. **Normalise and finiteness-check on load**, and name the offending row. A file from
   another build must not skew a ranking quietly.

The `stamp` is what makes an id survive an ingest and a stale file detectable — nothing else
in the format does.

## 12. Surface grammar

**Shareable as prose, rendered per site.** A discovery surface is one strip of items, each
with one sentence saying why it is there, and a link that explains the mode when the mode is
unusual. Two rules:

- **Capped markers.** A marker on every item means nothing; one per ten is a signal.
- **The sentence carries a number** ("shares 4 of your rarest tags", "ranked #3 of 12 in its
  fandom"), or it is decoration.

## 13. Adoption is deletion

A crate adopted correctly leaves the site **smaller**. kindred's acceptance for extracting
`polaris-candidates` is therefore not "tests pass" but: **byte-identical top-10 for 200
seeds, gate unchanged, and the moved code gone**. An extraction that moves the ranking is an
experiment; an extraction that leaves the old implementation in place is a second
implementation with a dependency edge.

## 14. What the crate must NOT know

- a tag's name, kind, or taxonomy;
- an entity's title, summary, or any text (a similarity may be computed *by the caller* and
  passed in as a number);
- the words "work", "image", "scene", "post";
- the difference between an owner, an admin and a reader — a prior arrives as a closure or a
  vector, never as a profile;
- the network. No request path in the estate may call another service to rank.

## 15. Open questions this contract deliberately leaves to each site

- Whether `Collab` exists at all (kindred yes, suki no votes yet, darkhold via affinity).
- The pool cap. kindred: 1200 served, 800 in its own eval arms — a mismatch recorded in K1.
- Whether the prior is applied at all, and whether it may be announced.
- Which items a strip shows when the seed is unrepresentative (the empty-result case is a
  caller decision, and a page must say *why* it is empty).
