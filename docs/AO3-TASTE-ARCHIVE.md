# AO3 personal taste archive

Status: parser, candidate selection, archive writer and CLI shipped 2026-11-20; 100-work pilot blocked again by sustained AO3 429 after five attempts; 48/100 archived; slower/external source needed.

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

Current result 2026-11-20: 4/4 targeted tests green; RED was proven first (`error[E0432]: unresolved import kindred_rs::taste_archive`), then GREEN after implementing `src/taste_archive.rs`: `cargo test -p kindred-rs --features ingest --test taste_archive_test` → `test result: ok. 1 passed; 0 failed`. Mutant mapping dislikes to liked tags failed with exit 101 and was restored from `/tmp/ao3-taste-archive-clean.rs`. Targeted clippy emitted no taste_archive warnings. `scripts/check-provenance.sh` is not in this Rust tree; it lives in the Go tree, so it is not a gate for this change. CLI and archive writer are now shipped. Live dry run against the real bookmarks and mirror printed `preferences: authors=48 searches=59 tags=35 ...` and `selected=5 target=5`. Two one-work smoke fetches: adult gate recorded as `error_class=adult_gate`, `body_bytes=None`, checksum verified; public work 7513244 stored 201,561 raw bytes, 127,289 body bytes, metadata title/authors parsed, checksum verified. Private preferences and archive paths are gitignored. 100-work pilot attempted 2026-11-20 with `--limit 100 --yes`. It selected 100 candidates, archived 31 before AO3 returned three sustained 429s, and exited with `Error: sustained 429 from AO3; stopping after three occurrences`. Partial archive: 31 manifests/index rows, 5 works with bodies, 26 gated/parse_failed, 7,197,532 raw bytes. Resume started after an AO3 probe returned HTTP 200. Command: `cargo run -q -p kindred-rs --features ingest --bin ao3-taste-archive -- --bookmarks /home/alvaro/Downloads/bookmarks.html --limit 100 --min-delay-ms 5000 --yes`, appended to `/tmp/ao3-taste-100-pilot.log`. A single wait window of 420 s timed out while the job was still running. At the state check the archive had 43 manifests/index rows, up from 31 at the rate-limit stop. Existing manifests are skipped, so no work is repeated. Completion notification: `RESUME_RC=1`, three transport failures followed by `Error: sustained 429 from AO3; stopping after three occurrences`. Final partial pilot: 43 manifests/index rows, 9 bodies, 32 adult gates, 2 parse_failed, 10,197,837 raw bytes. 57 selected works remain. Clearing condition: AO3 must permit sustained requests at the 5-second floor; no code change is needed, rerun the same command. A respectful backoff is now implemented: on 429/403 the fetcher waits for `Retry-After` or 30s/60s exponential, capped at 600s, before the next attempt, and still stops after three sustained occurrences. Targeted test covers the delay rule; the next run should use this build. If 429s recur after backoff, the next fix is a slower/external source of work HTML, not a bypass.

Retry 5 completed with `DROP_PILOT_RC=1`. The response-drop fix worked: the worker walked through multiple 30s/60s backoffs and reached 48/100 before `Error: sustained 429 from AO3; stopping after three occurrences`. Final partial pilot: 48 manifests/index rows, 11 bodies, 35 adult gates, 2 parse failures, 13,558,711 raw bytes. 52 works remain blocked. Clearing condition: a much longer AO3 cooldown or a slower/external public work-HTML source. No bypass, auth or access-control workaround is allowed.
