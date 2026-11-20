# AO3 personal taste archive

Status: parser, candidate selection, archive writer and CLI shipped 2026-11-20; 100-work pilot still pending.

- Spec: `~/secondbrain/10-Projects/ao3-recommender/2026-11-20-ao3-taste-archive-spec.md`
- Plan: `~/secondbrain/10-Projects/ao3-recommender/2026-11-20-ao3-taste-archive-plan.md`

## Census

REUSE `src/ingest/parse.rs::parse_work`, the read-only mirror, `rusqlite`, `serde`, and the `ingest`-gated HTTP/scraper deps. ADAPT `Cargo.toml`, `.gitignore`, `src/lib.rs`, `docs/HANDOFF.md` and `docs/ROADMAP.md`. BUILD `src/taste_archive.rs`, `src/bin/ao3_taste_archive.rs`, one fixture and one targeted test. Do not rebuild the crawler or recommender.

## Scope

Private preferences live at `config/ao3-taste.local.json`, mode `0600`, gitignored. Archive blobs live under `archive/ao3-taste/`, gitignored. No reader-facing schema or route changes. No bookmarks HTML, preferences, bodies or blobs are committed.

## Verification

- `cargo test -p kindred-rs --features ingest --test taste_archive_test`
- `cargo clippy -p kindred-rs --features ingest --all-targets -- -D warnings`
- `bash scripts/check-provenance.sh`

Current result 2026-11-20: 4/4 targeted tests green; RED was proven first (`error[E0432]: unresolved import kindred_rs::taste_archive`), then GREEN after implementing `src/taste_archive.rs`: `cargo test -p kindred-rs --features ingest --test taste_archive_test` → `test result: ok. 1 passed; 0 failed`. Mutant mapping dislikes to liked tags failed with exit 101 and was restored from `/tmp/ao3-taste-archive-clean.rs`. Targeted clippy emitted no taste_archive warnings. `scripts/check-provenance.sh` is not in this Rust tree; it lives in the Go tree, so it is not a gate for this change. CLI and archive writer are now shipped. Live dry run against the real bookmarks and mirror printed `preferences: authors=48 searches=59 tags=35 ...` and `selected=5 target=5`. Two one-work smoke fetches: adult gate recorded as `error_class=adult_gate`, `body_bytes=None`, checksum verified; public work 7513244 stored 201,561 raw bytes, 127,289 body bytes, metadata title/authors parsed, checksum verified. Private preferences and archive paths are gitignored. Next step: 100-work pilot.
