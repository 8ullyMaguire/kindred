//! Private, local-only AO3 taste extraction from a browser bookmarks export.
//!
//! This module is a data repair/archive helper, not part of the recommender.
//! It never writes to the mirror or to a reader-facing table.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use chrono::Utc;
use rusqlite::{params_from_iter, Connection};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PREFERENCE_VERSION: u32 = 1;
/// A paced archive must not hang forever on one stalled AO3 connection.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Signal {
    pub value: String,
    pub source: String,
    pub confidence: f64,
}

impl Signal {
    pub fn new(value: impl Into<String>, folder: &str, confidence: f64) -> Self {
        Self {
            value: value.into().trim().to_owned(),
            source: format!("bookmarks:{folder}"),
            confidence,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BookmarkProfile {
    pub liked_authors: Vec<Signal>,
    pub liked_searches: Vec<Signal>,
    pub liked_tags: Vec<Signal>,
    pub liked_fandoms: Vec<Signal>,
    pub liked_characters: Vec<Signal>,
    pub liked_relationships: Vec<Signal>,
    pub disliked_tags: Vec<Signal>,
    pub exclusions: Vec<Signal>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrivatePreferences {
    pub version: u32,
    pub updated_at: String,
    pub liked_authors: Vec<Signal>,
    pub liked_searches: Vec<Signal>,
    pub liked_tags: Vec<Signal>,
    pub liked_fandoms: Vec<Signal>,
    pub liked_characters: Vec<Signal>,
    pub liked_relationships: Vec<Signal>,
    pub disliked_tags: Vec<Signal>,
    pub exclusions: Vec<Signal>,
}

impl From<&BookmarkProfile> for PrivatePreferences {
    fn from(profile: &BookmarkProfile) -> Self {
        Self {
            version: PREFERENCE_VERSION,
            updated_at: Utc::now().to_rfc3339(),
            liked_authors: profile.liked_authors.clone(),
            liked_searches: profile.liked_searches.clone(),
            liked_tags: profile.liked_tags.clone(),
            liked_fandoms: profile.liked_fandoms.clone(),
            liked_characters: profile.liked_characters.clone(),
            liked_relationships: profile.liked_relationships.clone(),
            disliked_tags: profile.disliked_tags.clone(),
            exclusions: profile.exclusions.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderKind {
    Authors,
    Searches,
    Tags,
    Fandoms,
    Characters,
    Relationships,
    Dislikes,
    Exclusions,
}

#[allow(dead_code)]
fn classify_folder(folder: &str) -> Option<FolderKind> {
    let f = folder.to_ascii_lowercase();
    if f.contains("dislike") || f.contains("negative") {
        Some(FolderKind::Dislikes)
    } else if f.contains("exclu") {
        Some(FolderKind::Exclusions)
    } else if f.contains("author") || f.contains("writer") {
        Some(FolderKind::Authors)
    } else if f.contains("search") {
        Some(FolderKind::Searches)
    } else if f.contains("relationship") || f.contains("ship") {
        Some(FolderKind::Relationships)
    } else if f.contains("character") {
        Some(FolderKind::Characters)
    } else if f.contains("fandom") {
        Some(FolderKind::Fandoms)
    } else if f.contains("tag") {
        Some(FolderKind::Tags)
    } else {
        None
    }
}

fn fragment_text(fragment: &str) -> String {
    Html::parse_fragment(fragment)
        .root_element()
        .text()
        .map(|text| text.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[allow(dead_code)]
fn folder_sections(html: &str) -> Vec<(String, String)> {
    let lower = html.to_ascii_lowercase();
    let starts: Vec<usize> = lower.match_indices("<h3").map(|(index, _)| index).collect();
    let mut sections = Vec::new();
    for (position, start) in starts.iter().copied().enumerate() {
        let Some(offset) = lower[start..].find("</h3>") else {
            continue;
        };
        let heading_end = start + offset + "</h3>".len();
        let body_end = starts.get(position + 1).copied().unwrap_or(html.len());
        let heading = fragment_text(&html[start..heading_end]);
        if !heading.is_empty() {
            sections.push((heading, html[heading_end..body_end].to_owned()));
        }
    }
    sections
}

#[allow(dead_code)]
fn anchors(section: &str) -> Result<Vec<(String, String)>> {
    let selector = Selector::parse("a[href]").map_err(|error| anyhow!("bad anchor selector: {error}"))?;
    Ok(Html::parse_fragment(section)
        .select(&selector)
        .filter_map(|element| {
            let href = element.value().attr("href")?.to_owned();
            let text = fragment_text(&element.html());
            (!text.is_empty()).then_some((href, text))
        })
        .collect())
}

/// Parse a Netscape bookmarks export into taste signals. Local use only.
///
/// Nested folders matter: an author link under `Fanfic / Authors / X` must be
/// attributed to the whole path, not only to the deepest heading.
pub fn parse_bookmarks(html: &str) -> Result<BookmarkProfile> {
    let lower = html.to_ascii_lowercase();
    let mut tokens: Vec<(usize, u8)> = Vec::new();
    for (index, _) in lower.match_indices("<dl") {
        tokens.push((index, 0));
    }
    for (index, _) in lower.match_indices("</dl") {
        tokens.push((index, 1));
    }
    for (index, _) in lower.match_indices("<h3") {
        tokens.push((index, 2));
    }
    for (index, _) in lower.match_indices("<a ") {
        tokens.push((index, 3));
    }
    tokens.sort_by_key(|(index, _)| *index);

    let mut profile = BookmarkProfile::default();
    let mut folders: Vec<String> = Vec::new();
    let mut pending: Option<String> = None;
    let mut seen_folder_tags = BTreeSet::new();

    for (position, kind) in tokens {
        match kind {
            0 => folders.push(pending.take().unwrap_or_default()),
            1 => {
                folders.pop();
            }
            2 => {
                let Some(offset) = lower[position..].find("</h3>") else {
                    continue;
                };
                let heading = fragment_text(&html[position..position + offset + "</h3>".len()]);
                if !heading.is_empty() {
                    pending = Some(heading);
                }
            }
            _ => {
                let Some(offset) = lower[position..].find("</a>") else {
                    continue;
                };
                let anchor = &html[position..position + offset + "</a>".len()];
                let doc = Html::parse_fragment(anchor);
                let selector = Selector::parse("a[href]")
                    .map_err(|error| anyhow!("bad anchor selector: {error}"))?;
                let Some(element) = doc.select(&selector).next() else {
                    continue;
                };
                let href = element.value().attr("href").unwrap_or("").to_owned();
                let text = fragment_text(anchor);
                if text.is_empty() {
                    continue;
                }
                let path: Vec<String> = folders
                    .iter()
                    .filter(|folder| !folder.is_empty())
                    .cloned()
                    .collect();
                let folder_path = if path.is_empty() {
                    "root".to_owned()
                } else {
                    path.join(" / ")
                };
                let folder_lower = folder_path.to_ascii_lowercase();
                let confidence = if folder_lower.contains("low confidence") {
                    0.4
                } else {
                    1.0
                };

                if href.contains("/users/") {
                    profile.liked_authors.push(Signal::new(&text, &folder_path, confidence));
                }
                if href.contains("works/search") || href.contains("search?") {
                    profile.liked_searches.push(Signal::new(&href, &folder_path, confidence));
                }

                let leaf = path.last().map(String::as_str).unwrap_or("");
                let leaf_lower = leaf.to_ascii_lowercase();
                if folder_lower.contains("dislike") || folder_lower.contains("negative") {
                    profile.disliked_tags.push(Signal::new(&text, &folder_path, confidence));
                } else if folder_lower.contains("exclu") {
                    profile.exclusions.push(Signal::new(&text, &folder_path, confidence));
                } else if !leaf.is_empty()
                    && !matches!(
                        leaf_lower.as_str(),
                        "fanfic" | "tools" | "calibre" | "media" | "reading" | "other"
                    )
                    && (folder_lower.contains("fanfic")
                        || folder_lower.contains("kindred recs")
                        || folder_lower.contains("tag")
                        || folder_lower.contains("fandom")
                        || folder_lower.contains("like"))
                {
                    let tag_value = if leaf_lower.contains("tag") || leaf_lower.contains("like") {
                        text.as_str()
                    } else {
                        leaf
                    };
                    if seen_folder_tags.insert(tag_value.to_owned()) {
                        profile.liked_tags.push(Signal::new(tag_value, &folder_path, confidence));
                    }
                }
            }
        }
    }
    Ok(profile)
}

fn merge_signals(existing: &mut Vec<Signal>, incoming: &[Signal]) {
    for signal in incoming {
        let key = signal.value.to_ascii_lowercase();
        if let Some(found) = existing.iter_mut().find(|item| item.value.to_ascii_lowercase() == key) {
            found.confidence = found.confidence.max(signal.confidence);
            if !found.source.split(';').any(|part| part == signal.source) {
                found.source.push(';');
                found.source.push_str(&signal.source);
            }
        } else {
            existing.push(signal.clone());
        }
    }
}

/// Merge parsed bookmarks into an existing private file, or create it.
///
/// The file is mode 0600 and gitignored by the repository. Existing signals are
/// never removed; the highest confidence and all provenance sources win.
pub fn load_or_create(path: &Path, parsed: &BookmarkProfile) -> Result<PrivatePreferences> {
    let mut preferences = if path.exists() {
        let text = fs::read_to_string(path)?;
        serde_json::from_str::<PrivatePreferences>(&text)?
    } else {
        PrivatePreferences::from(parsed)
    };
    if preferences.version != PREFERENCE_VERSION {
        return Err(anyhow!(
            "unsupported taste preference version {} (expected {})",
            preferences.version,
            PREFERENCE_VERSION
        ));
    }
    merge_signals(&mut preferences.liked_authors, &parsed.liked_authors);
    merge_signals(&mut preferences.liked_searches, &parsed.liked_searches);
    merge_signals(&mut preferences.liked_tags, &parsed.liked_tags);
    merge_signals(&mut preferences.liked_fandoms, &parsed.liked_fandoms);
    merge_signals(&mut preferences.liked_characters, &parsed.liked_characters);
    merge_signals(&mut preferences.liked_relationships, &parsed.liked_relationships);
    merge_signals(&mut preferences.disliked_tags, &parsed.disliked_tags);
    merge_signals(&mut preferences.exclusions, &parsed.exclusions);
    preferences.updated_at = Utc::now().to_rfc3339();

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_vec_pretty(&preferences)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(preferences)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub work_id: i64,
    pub score: f64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchivedMetadata {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub authors: String,
    pub summary: Option<String>,
    pub rating: Option<String>,
    pub word_count: i64,
    pub hits: i64,
    pub kudos: i64,
    pub chapters: Option<String>,
    pub language: Option<String>,
    pub complete: bool,
    pub update_date: Option<String>,
    pub tags: Vec<(String, String)>,
}

impl From<&crate::ingest::parse::WorkMeta> for ArchivedMetadata {
    fn from(work: &crate::ingest::parse::WorkMeta) -> Self {
        Self {
            id: work.id,
            url: work.url.clone(),
            title: work.title.clone(),
            authors: work.authors.clone(),
            summary: work.summary.clone(),
            rating: work.rating.clone(),
            word_count: work.word_count,
            hits: work.hits,
            kudos: work.kudos,
            chapters: work.chapters.clone(),
            language: work.language.clone(),
            complete: work.complete,
            update_date: work.update_date.clone(),
            tags: work
                .tags
                .iter()
                .map(|(name, kind)| (name.clone(), (*kind).to_owned()))
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkManifest {
    pub work_id: i64,
    pub url: String,
    pub fetched_at: String,
    pub http_status: u16,
    pub final_url: String,
    pub parser_version: String,
    pub raw_file: String,
    pub raw_sha256: String,
    pub raw_bytes: usize,
    pub body_file: Option<String>,
    pub body_sha256: Option<String>,
    pub body_bytes: Option<usize>,
    pub error_class: Option<String>,
    pub checksums_verified: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArchiveReport {
    pub discovered: usize,
    pub selected: usize,
    pub skipped: usize,
    pub fetched: usize,
    pub failed: usize,
    pub bytes: usize,
    pub checksums_verified: usize,
}

#[derive(Debug, Clone)]
pub struct ArchiveOptions {
    pub archive_root: PathBuf,
    pub limit: usize,
    pub min_delay: Duration,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn append_index_once(root: &Path, manifest: &WorkManifest) -> Result<()> {
    let path = root.join("index.jsonl");
    let needle = format!("\"work_id\":{}", manifest.work_id);
    let existing = if path.exists() { fs::read_to_string(&path)? } else { String::new() };
    if !existing.lines().any(|line| line.contains(&needle)) {
        use std::io::Write;
        let mut file = fs::OpenOptions::new().create(true).append(true).open(&path)?;
        writeln!(file, "{}", serde_json::to_string(manifest)?)?;
    }
    Ok(())
}

/// Write one immutable work bundle. Existing manifests are reused, not overwritten.
pub fn archive_work_bundle(
    root: &Path,
    work_id: i64,
    raw: &[u8],
    metadata: &crate::ingest::parse::WorkMeta,
    body: Option<&[u8]>,
    http_status: u16,
    error_class: Option<&str>,
) -> Result<WorkManifest> {
    let work_dir = root.join("works").join(work_id.to_string());
    let manifest_path = work_dir.join("manifest.json");
    if manifest_path.exists() {
        let manifest: WorkManifest = serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
        append_index_once(root, &manifest)?;
        return Ok(manifest);
    }
    fs::create_dir_all(&work_dir)?;

    let raw_file = "raw.html".to_owned();
    fs::write(work_dir.join(&raw_file), raw)?;
    fs::write(
        work_dir.join("metadata.json"),
        serde_json::to_vec_pretty(&ArchivedMetadata::from(metadata))?,
    )?;
    let (body_file, body_sha256, body_bytes) = match body {
        Some(bytes) if !bytes.is_empty() => {
            let file = "body.txt".to_owned();
            fs::write(work_dir.join(&file), bytes)?;
            (
                Some(file),
                Some(sha256_hex(bytes)),
                Some(bytes.len()),
            )
        }
        _ => (None, None, None),
    };

    let raw_sha256 = sha256_hex(raw);
    let raw_ondisk = fs::read(work_dir.join(&raw_file))?;
    let checksums_verified = sha256_hex(&raw_ondisk) == raw_sha256
        && body
            .filter(|bytes| !bytes.is_empty())
            .map(|bytes| sha256_hex(bytes) == body_sha256.clone().unwrap_or_default())
            .unwrap_or(true);
    if !checksums_verified {
        bail!("checksum verification failed for work {work_id}");
    }

    let manifest = WorkManifest {
        work_id,
        url: metadata.url.clone(),
        fetched_at: Utc::now().to_rfc3339(),
        http_status,
        final_url: metadata.url.clone(),
        parser_version: "kindred-ingest-parse/1".to_owned(),
        raw_file,
        raw_sha256,
        raw_bytes: raw.len(),
        body_file,
        body_sha256,
        body_bytes,
        error_class: error_class.map(str::to_owned),
        checksums_verified,
    };
    fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;
    append_index_once(root, &manifest)?;
    Ok(manifest)
}

fn work_id_from_text(text: &str) -> Option<i64> {
    let rest = text.split("/works/").nth(1)?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Select mirror works using only private taste signals. Dislikes are hard
/// exclusions; a shortfall is returned as a shorter list, never padded.
pub fn select_candidates(
    db: &Connection,
    preferences: &PrivatePreferences,
    limit: usize,
) -> Result<Vec<Candidate>> {
    let mut author_needles: Vec<(String, String, f64)> = preferences
        .liked_authors
        .iter()
        .map(|signal| {
            (
                signal.value.to_ascii_lowercase(),
                signal.value.clone(),
                signal.confidence,
            )
        })
        .collect();
    let mut tag_needles: Vec<(String, String, f64)> = preferences
        .liked_tags
        .iter()
        .chain(&preferences.liked_fandoms)
        .chain(&preferences.liked_characters)
        .chain(&preferences.liked_relationships)
        .map(|signal| {
            (
                signal.value.to_ascii_lowercase(),
                signal.value.clone(),
                signal.confidence,
            )
        })
        .collect();
    let disliked: Vec<String> = preferences
        .disliked_tags
        .iter()
        .map(|signal| signal.value.to_ascii_lowercase())
        .collect();
    let excluded: BTreeSet<i64> = preferences
        .exclusions
        .iter()
        .filter_map(|signal| work_id_from_text(&signal.value))
        .collect();
    author_needles.sort_by(|a, b| a.0.cmp(&b.0));
    tag_needles.sort_by(|a, b| a.0.cmp(&b.0));
    if author_needles.is_empty() && tag_needles.is_empty() {
        return Ok(Vec::new());
    }

    let mut statement = db.prepare(
        "SELECT id, url, title, authors, kudos FROM works ORDER BY id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(3)?, row.get::<_, i64>(4)?))
    })?;
    let mut kudos = std::collections::HashMap::new();
    let mut scores: std::collections::HashMap<i64, (f64, Vec<String>)> =
        std::collections::HashMap::new();
    for row in rows {
        let (id, authors, work_kudos) = row?;
        kudos.insert(id, work_kudos);
        let lower = authors.to_ascii_lowercase();
        for (needle, original, confidence) in &author_needles {
            if lower.contains(needle) {
                let entry = scores.entry(id).or_default();
                entry.0 += 3.0 * confidence;
                entry.1.push(format!("author:{original}"));
            }
        }
    }

    if !tag_needles.is_empty() {
        let placeholders = vec!["?"; tag_needles.len()].join(",");
        let sql = format!(
            "SELECT wt.work_id, lower(t.name) FROM work_tags wt \
             JOIN tags t ON t.id = wt.tag_id WHERE lower(t.name) IN ({placeholders})"
        );
        let mut statement = db.prepare(&sql)?;
        let names: Vec<String> = tag_needles.iter().map(|(name, _, _)| name.clone()).collect();
        let rows = statement.query_map(params_from_iter(names.iter()), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, name) = row?;
            if let Some((_, original, confidence)) = tag_needles.iter().find(|(needle, _, _)| *needle == name) {
                let entry = scores.entry(id).or_default();
                entry.0 += confidence;
                entry.1.push(format!("tag:{original}"));
            }
        }
    }

    if !disliked.is_empty() {
        let placeholders = vec!["?"; disliked.len()].join(",");
        let sql = format!(
            "SELECT DISTINCT wt.work_id FROM work_tags wt \
             JOIN tags t ON t.id = wt.tag_id WHERE lower(t.name) IN ({placeholders})"
        );
        let mut statement = db.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(disliked.iter()), |row| row.get::<_, i64>(0))?;
        for row in rows {
            if let Some(entry) = scores.get_mut(&row?) {
                entry.0 -= 5.0;
                entry.1.push("disliked".to_owned());
            }
        }
    }

    let mut candidates: Vec<Candidate> = scores
        .into_iter()
        .filter(|(id, (score, _))| !excluded.contains(id) && *score >= 2.0)
        .map(|(work_id, (score, mut reasons))| {
            reasons.sort();
            reasons.dedup();
            Candidate {
                work_id,
                score,
                reason: reasons.join("; "),
            }
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| kudos.get(&b.work_id).cmp(&kudos.get(&a.work_id)))
            .then_with(|| a.work_id.cmp(&b.work_id))
    });
    candidates.truncate(limit);
    Ok(candidates)
}

/// Classify a page that cannot yield metadata or body. Adult gates are not
/// bypassed; a restricted work is recorded honestly with no body.
pub fn classify_page_error(html: &str) -> Option<&'static str> {
    let lower = html.to_ascii_lowercase();
    if lower.contains("adult content warning") {
        Some("adult_gate")
    } else if lower.contains("only available to registered users") {
        Some("restricted")
    } else {
        None
    }
}

fn extract_body(html: &str) -> Option<Vec<u8>> {
    if html.to_ascii_lowercase().contains("only available to registered users") {
        return None;
    }
    let selector = Selector::parse("#chapters .userstuff").ok()?;
    let text = Html::parse_document(html)
        .select(&selector)
        .map(|element| element.text().collect::<Vec<_>>().join("\n"))
        .collect::<Vec<_>>()
        .join("\n\n")
        .trim()
        .to_owned();
    (!text.is_empty()).then(|| text.into_bytes())
}

/// Respect `Retry-After` when AO3 sends one; otherwise back off exponentially.
/// Capped so a hostile header cannot park the archive indefinitely.
pub fn backoff_delay(status: u16, attempt: usize, retry_after: Option<&str>) -> Duration {
    let base = if status == 429 { 30u64 } else { 60u64 };
    let exponent = attempt.saturating_sub(1).min(5) as u32;
    let exponential = base.saturating_mul(2u64.saturating_pow(exponent));
    let requested = retry_after
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(0);
    Duration::from_secs(exponential.max(requested).min(1200))
}

fn check_robots(client: &reqwest::blocking::Client) -> Result<()> {
    let body = client
        .get("https://archiveofourown.org/robots.txt")
        .header("User-Agent", "kindred-taste-archive/1.0")
        .send()?
        .text()?;
    for line in body.lines() {
        let line = line.trim().to_ascii_lowercase();
        if let Some(path) = line.strip_prefix("disallow:") {
            let path = path.trim();
            if path == "/works" || path == "/works/" {
                bail!("AO3 robots.txt disallows /works; no fetch attempted");
            }
        }
    }
    Ok(())
}

/// Fetch and archive selected works. One worker, paced, no cookies or auth.
pub fn fetch_and_archive(options: &ArchiveOptions, ids: &[i64]) -> Result<ArchiveReport> {
    let mut report = ArchiveReport {
        discovered: ids.len(),
        selected: ids.len().min(options.limit),
        ..ArchiveReport::default()
    };
    let client = reqwest::blocking::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()?;
    check_robots(&client)?;
    fs::create_dir_all(options.archive_root.join("works"))?;

    let mut consecutive_rate_limits = 0usize;
    for (position, id) in ids.iter().take(options.limit).enumerate() {
        if position > 0 {
            std::thread::sleep(options.min_delay);
        }
        if options.archive_root.join("works").join(id.to_string()).join("manifest.json").exists() {
            report.skipped += 1;
            continue;
        }
        let url = format!("https://archiveofourown.org/works/{id}?view_full_work=true");
        let response = match client
            .get(&url)
            .header("User-Agent", "kindred-taste-archive/1.0 (personal archive)")
            .send()
        {
            Ok(response) => response,
            Err(error) => {
                report.failed += 1;
                eprintln!("work {id}: fetch failed: {error}");
                continue;
            }
        };
        let status = response.status().as_u16();
        if status == 429 || status == 403 {
            consecutive_rate_limits += 1;
            if consecutive_rate_limits >= 3 {
                bail!("sustained {status} from AO3; stopping after three occurrences");
            }
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            drop(response);
            let delay = backoff_delay(status, consecutive_rate_limits, retry_after.as_deref());
            eprintln!("work {id}: status {status}; backing off {}s", delay.as_secs());
            std::thread::sleep(delay);
            report.failed += 1;
            continue;
        }
        consecutive_rate_limits = 0;
        let final_url = response.url().to_string();
        let bytes = response.bytes()?.to_vec();
        report.bytes += bytes.len();
        report.fetched += 1;
        let text = String::from_utf8_lossy(&bytes);
        let mut metadata = crate::ingest::parse::parse_work(&text, *id)
            .unwrap_or_else(|| crate::ingest::parse::WorkMeta {
                id: *id,
                url: final_url.clone(),
                ..crate::ingest::parse::WorkMeta::default()
            });
        if metadata.url.is_empty() {
            metadata.url = final_url;
        }
        let error_class = classify_page_error(&text)
            .or(if metadata.title.is_empty() {
                Some("parse_failed")
            } else {
                None
            })
            .map(str::to_owned);
        let manifest = archive_work_bundle(
            &options.archive_root,
            *id,
            &bytes,
            &metadata,
            extract_body(&text).as_deref(),
            status,
            error_class.as_deref(),
        )?;
        if manifest.checksums_verified {
            report.checksums_verified += 1;
        }
    }
    Ok(report)
}
