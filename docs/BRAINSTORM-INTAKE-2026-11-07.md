# Brainstorm sweep 2026-11-07 — filed into Concord

409 ideas from the product brainstorm (`multi-seed` → `hidden gem badge`), plus a
second batch of 21 from the project's own brainstorms, are filed as features in
`concord.polarisocial.xyz/projects/kindred`.

Filed over SQL, not the HTTP API, for one reason: the API costs 15–65 s per idea and
rate-limits at 100 req/min, so 409 ideas is a four-hour run; a feature row is one
INSERT. The rows carry `origin = 'import'`, `status = 'draft'`, and **`impact` and
`effort_score` NULL on purpose** — the column is nullable so a row can exist without
claiming a judgement, and 409 section-defaults would have put invented numbers into
the Impact ÷ Effort table that the owner sorts by.

Duplicate check: token-overlap against the 152 existing features found none above
0.55; a hand pass over the existing titles found 13 semantic collisions, and those
rows say so in their body ("Possibly already covered by feature #43 …") rather than
being dropped. A silent duplicate costs a merge; a silent omission costs an idea.

## What is in Concord now

| batch | count | source |
| --- | --- | --- |
| Discovery & Recommendation Engine | 49 | paste 300–348 |
| Tag System & Exploration | 20 | paste 349–368 |
| Search | 14 | paste 369–382 |
| Work Pages | 13 | paste 383–395 |
| Navigation & Information Architecture | 15 | paste 396–410 |
| Social & Sharing | 11 | paste 411–421 |
| Visual Design | 14 | paste 422–435 |
| Accessibility | 12 | paste 436–447 |
| Performance | 18 | paste 448–465 |
| Data & Corpus | 10 | paste 466–475 |
| Algorithms & Tuning | 14 | paste 476–489 |
| Observability & Operations | 16 | paste 490–505 |
| Security & Privacy | 15 | paste 506–520 |
| Session & Reader State | 11 | paste 521–531 |
| Home Page & First Visit | 14 | paste 532–545 |
| Specific Pages | 15 | paste 546–560 |
| Internationalisation | 5 | paste 561–565 |
| Developer Experience | 15 | paste 566–580 |
| Content & Editorial | 7 | paste 581–587 |
| Growth & Discoverability | 13 | paste 588–600 |
| Legal & Ethical | 7 | paste 601–607 |
| Infrastructure | 13 | paste 608–620 |
| Experimental / Ambitious | 21 | paste 621–641 |
| API Extensions | 13 | paste 642–654 |
| Testing | 14 | paste 655–668 |
| Community & Ecosystem | 8 | paste 669–676 |
| Mobile & PWA | 8 | paste 677–684 |
| Data Visualisation | 10 | paste 685–694 |
| Micro-interactions & Polish | 14 | paste 695–708 |
| from this project's brainstorms | 21 | A7–A10, B12, F1–F6, and nine §5 items the port never adopted |

Project total after the import: **582 features** (152 before, 409 + 21 new), all titles
unique, verified through the same API the page reads
(`GET /api/v1/projects/kindred/features` → 582, 582 unique).
