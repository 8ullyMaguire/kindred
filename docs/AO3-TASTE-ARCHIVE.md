# AO3 personal taste archive

Status: spec/plan written 2026-11-20; implementation started with RED test.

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

Current result 2026-11-20: RED proven first (`error[E0432]: unresolved import kindred_rs::taste_archive`), then GREEN after implementing `src/taste_archive.rs`: `cargo test -p kindred-rs --features ingest --test taste_archive_test` → `test result: ok. 1 passed; 0 failed`. Mutant mapping dislikes to liked tags failed with exit 101 and was restored from `/tmp/ao3-taste-archive-clean.rs`. Targeted clippy emitted no taste_archive warnings. `scripts/check-provenance.sh` is not in this Rust tree; it lives in the Go tree, so it is not a gate for this change. Next step: CLI and archive writer.
