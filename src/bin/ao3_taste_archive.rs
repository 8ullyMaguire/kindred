//! Bounded personal AO3 taste archive. Private data never leaves this host.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, Result};
use kindred_rs::taste_archive::{
    fetch_and_archive, load_or_create, parse_bookmarks, select_candidates, ArchiveOptions,
};
use rusqlite::{Connection, OpenFlags};

fn home_path(rest: &str) -> PathBuf {
    PathBuf::from(env::var("HOME").unwrap_or_else(|_| "/home/alvaro".into())).join(rest)
}

fn value(args: &[String], index: &mut usize, flag: &str) -> Result<String> {
    let found = args
        .get(*index + 1)
        .cloned()
        .ok_or_else(|| anyhow!("{flag} needs a value"))?;
    *index += 2;
    Ok(found)
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut bookmarks = home_path("Downloads/bookmarks.html");
    let mut preferences = PathBuf::from("config/ao3-taste.local.json");
    let mut archive = PathBuf::from("archive/ao3-taste");
    let mut mirror = PathBuf::from("/home/alvaro/code/python/ao3/recommender/cache/ao3_metadata.db");
    let mut limit = 100usize;
    let mut min_delay_ms = 2000u64;
    let mut ids_file = None;
    let mut apply = false;
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "--bookmarks" => bookmarks = PathBuf::from(value(&args, &mut index, "--bookmarks")?),
            "--prefs" => preferences = PathBuf::from(value(&args, &mut index, "--prefs")?),
            "--archive" => archive = PathBuf::from(value(&args, &mut index, "--archive")?),
            "--mirror" => mirror = PathBuf::from(value(&args, &mut index, "--mirror")?),
            "--ids" => ids_file = Some(PathBuf::from(value(&args, &mut index, "--ids")?)),
            "--limit" => {
                limit = value(&args, &mut index, "--limit")?
                    .parse()
                    .map_err(|_| anyhow!("--limit must be a number"))?;
            }
            "--min-delay-ms" => {
                min_delay_ms = value(&args, &mut index, "--min-delay-ms")?
                    .parse()
                    .map_err(|_| anyhow!("--min-delay-ms must be a number"))?;
            }
            "--yes" => {
                apply = true;
                index += 1;
            }
            other => return Err(anyhow!("unknown argument {other}")),
        }
    }
    let min_delay_ms = min_delay_ms.clamp(2000, 5000);

    let html = fs::read_to_string(&bookmarks)?;
    let parsed = parse_bookmarks(&html)?;
    let prefs = load_or_create(&preferences, &parsed)?;
    println!(
        "preferences: authors={} searches={} tags={} fandoms={} characters={} relationships={} disliked={} exclusions={} path={}",
        prefs.liked_authors.len(),
        prefs.liked_searches.len(),
        prefs.liked_tags.len(),
        prefs.liked_fandoms.len(),
        prefs.liked_characters.len(),
        prefs.liked_relationships.len(),
        prefs.disliked_tags.len(),
        prefs.exclusions.len(),
        preferences.display()
    );

    let candidates = if let Some(path) = ids_file {
        let text = fs::read_to_string(path)?;
        text.lines()
            .filter_map(|line| line.trim().parse::<i64>().ok())
            .map(|work_id| kindred_rs::taste_archive::Candidate {
                work_id,
                score: 100.0,
                reason: "explicit id from pilot list".to_owned(),
            })
            .take(limit)
            .collect()
    } else {
        let uri = format!("file:{}?mode=ro", mirror.display());
        let db = Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )?;
        select_candidates(&db, &prefs, limit)?
    };
    println!("selected={} target={}", candidates.len(), limit);
    if candidates.len() < limit {
        println!("shortfall: requested {limit}, found {} high-confidence works; no padding", candidates.len());
    }
    for candidate in candidates.iter().take(5) {
        println!("candidate {} score={:.1} reason={}", candidate.work_id, candidate.score, candidate.reason);
    }
    if !apply {
        println!("dry run: no fetch; rerun with --yes to archive");
        return Ok(());
    }

    let ids: Vec<i64> = candidates.iter().map(|candidate| candidate.work_id).collect();
    let report = fetch_and_archive(
        &ArchiveOptions {
            archive_root: archive.clone(),
            limit,
            min_delay: Duration::from_millis(min_delay_ms),
        },
        &ids,
    )?;
    println!(
        "archive: discovered={} selected={} skipped={} fetched={} failed={} bytes={} checksums_verified={} path={}",
        report.discovered,
        report.selected,
        report.skipped,
        report.fetched,
        report.failed,
        report.bytes,
        report.checksums_verified,
        archive.display()
    );
    Ok(())
}
