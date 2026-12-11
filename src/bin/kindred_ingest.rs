//! `kindred-ingest` — the writer. Replaces the archived Python harvester (kindling).
//!
//! ```text
//! kindred-ingest --db /home/alvaro/kindling-data/ao3_metadata.db \
//!                --state /home/alvaro/kindling-data/ingest.db \
//!                --tag "slow burn" --pages 3
//!
//! kindred-ingest --db … --ids 30788489,10057010
//! kindred-ingest --db … --ids 30788489 --dry-run      # parse, write nothing
//! kindred-ingest --db … --status                      # what the last runs did
//! ```
//!
//! Exit codes are the contract a timer needs: `0` every fetched page was applied,
//! `1` something failed (and `--status` says what), `2` refused to start (missing
//! arguments, mirror not writable).
//!
//! ## What it refuses
//!
//! `--tag` walks a tag's listing; it does not crawl AO3. There is no `--all`, no
//! author-page walk and no series walk: those need a crawl budget and a policy that
//! nobody has written yet, and a harvester whose scope is "everything" gets blocked in a
//! day. When AO3 answers 429 or 503 the run stops on the first one rather than retrying
//! through it, and the state DB records the refusal so the next run knows.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Result};

const AO3_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0";
use fanfic_scrapers::pace::{fetch_text_blocking, Pacing};
use kindred_rs::ingest::{parse, IngestState, Mirror};

fn usage() -> ! {
    eprintln!(
        "kindred-ingest — metadata-only AO3 mirror writer

  --db PATH          the mirror (ao3_metadata.db); required except with --help
  --state PATH       ingest bookkeeping (default: alongside the mirror as ingest.db)
  --tag NAME         walk a tag's work listing
  --pages N          how many listing pages to walk (default 1)
  --ids A,B,C        refresh specific works by id
  --refresh-incomplete N
                     refresh the N most recently updated works that are still
                     incomplete — the ones whose stats actually move
  --delay SECS       gap between requests (default 2)
  --retries N        retries per request before failing the run (default 2)
  --limit N          stop after N works applied
  --dry-run          fetch and parse, write nothing
  --status           print the last runs and exit

Exit: 0 ok · 1 a page or work failed · 2 refused to start."
    );
    std::process::exit(2)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("kindred-ingest: {e:#}");
        std::process::exit(1);
    }
}

struct Args {
    db: PathBuf,
    state: PathBuf,
    tag: Option<String>,
    pages: i64,
    ids: Vec<i64>,
    refresh_incomplete: Option<usize>,
    delay: u64,
    retries: u32,
    limit: usize,
    dry_run: bool,
    status: bool,
}

fn parse_args() -> Args {
    let mut db = None;
    let mut state = None;
    let mut tag = None;
    let mut pages = 1;
    let mut ids: Vec<i64> = Vec::new();
    let mut refresh_incomplete = None;
    let mut delay = 2;
    let mut retries = 2;
    let mut limit = usize::MAX;
    let mut dry_run = false;
    let mut status = false;

    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut next = || it.next().unwrap_or_else(|| usage());
        match a.as_str() {
            "--db" => db = Some(PathBuf::from(next())),
            "--state" => state = Some(PathBuf::from(next())),
            "--tag" => tag = Some(next()),
            "--pages" => pages = next().parse().unwrap_or(1),
            "--ids" => {
                ids = next()
                    .split(',')
                    .filter_map(|s| s.trim().parse::<i64>().ok())
                    .collect()
            }
            "--refresh-incomplete" => refresh_incomplete = next().parse().ok(),
            "--delay" => delay = next().parse().unwrap_or(2),
            "--retries" => retries = next().parse().unwrap_or(2),
            "--limit" => limit = next().parse().unwrap_or(usize::MAX),
            "--dry-run" => dry_run = true,
            "--status" => status = true,
            "-h" | "--help" => usage(),
            other => {
                eprintln!("kindred-ingest: unknown argument {other}");
                usage()
            }
        }
    }

    let Some(db) = db else {
        eprintln!("kindred-ingest: --db is required");
        usage()
    };
    let state = state.unwrap_or_else(|| db.with_file_name("ingest.db"));
    if tag.is_none() && ids.is_empty() && refresh_incomplete.is_none() && !status {
        eprintln!("kindred-ingest: one of --tag, --ids or --status is required");
        usage()
    }
    Args {
        db,
        state,
        tag,
        pages,
        ids,
        refresh_incomplete,
        delay,
        retries,
        limit,
        dry_run,
        status,
    }
}

fn run() -> Result<()> {
    let args = parse_args();

    if args.status {
        let st = IngestState::open(&args.state)?;
        println!("ingest state: {}", args.state.display());
        for (target, finished, fetched, failed, note) in st.last_runs(10)? {
            println!("  {finished}  {target:24} fetched {fetched:4}  failed {failed:3}  {note}");
        }
        return Ok(());
    }

    if !args.db.exists() {
        bail!("mirror not found: {}", args.db.display());
    }
    // A dry run must not need write access to the corpus — that is the whole point of
    // being able to point it at the production file while the server is serving it.
    let mut mirror = if args.dry_run {
        None
    } else {
        Some(Mirror::open(&args.db)?)
    };
    let st = IngestState::open(&args.state)?;
    let pacing = Pacing {
        jitter_min_ms: args.delay.saturating_mul(1000),
        jitter_max_ms: args.delay.saturating_mul(1000).saturating_add(500),
        retry_429_floor: Duration::from_secs(60),
        max_retries: args.retries,
    };
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;

    let mut applied = 0usize;
    let mut failures = 0usize;
    // AO3 saying "slow down" is not the tool breaking. Before 2026-12-11 a run of 25
    // refreshes counted 15 rate-limit refusals as failures, exited 1, and kept asking
    // work after work — which is how one refusal became fifteen.
    let mut deferred = 0usize;

    if let Some(tag) = &args.tag {
        let mut start_page = st.target(tag)?.map(|t| t.last_page + 1).unwrap_or(1);
        if start_page < 1 {
            start_page = 1;
        }
        for page in start_page..start_page + args.pages {
            let url = parse::tag_listing_url(tag, page);
            println!("page {page}: {url}");
            let html = match fetch_text_blocking(&client, &url, &pacing, AO3_USER_AGENT) {
                Ok(h) => h,
                Err(e) => {
                    // Record and stop: a listing page that cannot be fetched means the
                    // rest of the walk would be a different population, not a continuation.
                    st.record(tag, page - 1, false, 0, 0, 0, 1, &format!("{e}"))?;
                    eprintln!("kindred-ingest: {e}");
                    bail!("stopped after page {}", page - 1);
                }
            };
            let rows = parse::parse_listing(&html);
            if rows.is_empty() {
                st.record(tag, page, false, 0, 0, 0, 1, "no blurbs parsed — markup drift?")?;
                bail!("page {page} produced no works; refusing to record an empty harvest");
            }
            let mut ins = 0;
            let mut upd = 0;
            for m in rows {
                if applied >= args.limit {
                    break;
                }
                match mirror.as_mut() {
                    Some(mir) => {
                        let out = mir.upsert(&m)?;
                        ins += out.inserted as i64;
                        upd += out.updated as i64;
                        if !out.zero_guards.is_empty() {
                            println!(
                                "  {} kept stored {} (page had no value)",
                                m.id,
                                out.zero_guards.join(", ")
                            );
                        }
                    }
                    None => println!(
                        "  would upsert {} — {} [{} tags]",
                        m.id,
                        m.title,
                        m.tags.len()
                    ),
                }
                applied += 1;
            }
            st.record(tag, page, true, applied as i64, ins, upd, 0, "")?;
            println!("  applied {applied} (inserted {ins}, updated {upd})");
        }
    }

    // The default nightly job: refresh works that are still being written. Their stats
    // move; a completed work's do not. That makes "what should tonight's run touch?" a
    // question with a defensible answer, instead of a tag somebody guessed.
    let mut ids = args.ids.clone();
    if let Some(n) = args.refresh_incomplete {
        let mirror_path = args.db.clone();
        let conn = rusqlite::Connection::open_with_flags(
            &mirror_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let mut stmt = conn.prepare(
            "SELECT id FROM works WHERE complete = 0 AND update_date IS NOT NULL
             ORDER BY update_date DESC LIMIT ?1",
        )?;
        ids = stmt
            .query_map([n as i64], |r| r.get::<_, i64>(0))?
            .filter_map(Result::ok)
            .collect();
        println!("refresh-incomplete: {} work(s) selected", ids.len());
        if ids.is_empty() {
            bail!("nothing to refresh — no incomplete works with an update date");
        }
    }

    if !ids.is_empty() {
        for id in &ids {
            if applied >= args.limit {
                break;
            }
            let url = parse::work_url(*id);
            let html = match fetch_text_blocking(&client, &url, &pacing, AO3_USER_AGENT) {
                Ok(h) => h,
                Err(e) if is_rate_limit(&e) => {
                    // Stop the run, do not continue into more refusals. The doc header
                    // promised this; the loop did the opposite.
                    eprintln!("kindred-ingest: work {id}: {e}");
                    st.record(&format!("work:{id}"), 0, false, 0, 0, 0, 0, "rate limited")?;
                    deferred += 1;
                    break;
                }
                Err(e) => {
                    eprintln!("kindred-ingest: work {id}: {e}");
                    st.record(&format!("work:{id}"), 0, false, 0, 0, 0, 1, &format!("{e}"))?;
                    failures += 1;
                    continue;
                }
            };
            let Some(m) = parse::parse_work(&html, *id) else {
                eprintln!("kindred-ingest: work {id}: page parsed but no metadata (markup drift?)");
                st.record(&format!("work:{id}"), 0, false, 0, 0, 0, 1, "no metadata parsed")?;
                failures += 1;
                continue;
            };
            match mirror.as_mut() {
                Some(mir) => {
                    let out = mir.upsert(&m)?;
                    println!(
                        "  {} {} ({}, {} tags)",
                        m.id,
                        m.title,
                        if out.inserted { "new" } else { "updated" },
                        out.tags_written
                    );
                }
                None => println!("  would upsert {} — {}", m.id, m.title),
            }
            st.record(&format!("work:{id}"), 0, true, 1, 0, 0, 0, "")?;
            applied += 1;
        }
    }

    println!(
        "done: {applied} works applied, {failures} failed, {deferred} deferred (rate limited){}",
        if args.dry_run { " (dry run — nothing written)" } else { "" }
    );
    if failures > 0 {
        bail!("{failures} work(s) failed");
    }
    Ok(())
}

/// Whether the scrapers crate called this a rate-limit refusal (`429`/`503`).
fn is_rate_limit(error: &fanfic_scrapers::ScrapeError) -> bool {
    matches!(error, fanfic_scrapers::ScrapeError::RateLimited(_))
}

#[cfg(test)]
mod tests {
    use super::is_rate_limit;
    use fanfic_scrapers::ScrapeError;

    #[test]
    fn a_rate_limit_is_not_a_failure() {
        assert!(is_rate_limit(&ScrapeError::RateLimited(
            "429 after bounded retries".into()
        )));
        assert!(is_rate_limit(&ScrapeError::RateLimited(
            "503: source asked us to back off".into()
        )));
    }
}
