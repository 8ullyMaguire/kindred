//! `search.db` — the searchable snapshot, built offline from the mirror and read by the
//! request path.
//!
//! ## Why a second file
//!
//! `src/corpus.rs` is the only owner of the AO3 mirror, and it opens it read-only. FTS5
//! needs its own tables, and writing them into the mirror would mean the server process
//! holding a writable handle — the one thing the deployment is built to prevent. So the
//! search index is built by a subcommand (`kindred-rs build-search`) into its own file,
//! and the server only ever reads it.
//!
//! ## Why it carries the filter columns too
//!
//! The alternative is `ATTACH`ing the mirror to the search connection, which works and
//! would avoid copying 116 433 works and 3 997 637 tag rows. It also means every search
//! query joins across two attached databases, and it puts a second process's reading of
//! the mirror's schema inside the request path — precisely what "corpus.rs is the only
//! owner" is for. A self-contained file costs ~350 MB of disk on a host with 113 GB free
//! and buys a search path that cannot be surprised by a harvest mid-query.
//!
//! The file is replaced whole, never edited: `build-search` writes `search.db.tmp`,
//! checkpointed and closed, then renames it over `search.db`. A reader that has the old
//! file open keeps the old inode and answers from a consistent snapshot; the next
//! request opens the new one. That is the one place a rename is the right tool, because
//! the writers and the readers never need to agree on a moment.
//!
//! ## The schema
//!
//! ```text
//! works(id, title, authors, summary, rating, word_count, hits, kudos, bookmarks,
//!       chapters, complete, language, updated_days)
//! fts(title, authors, summary)    -- FTS5, external content on works
//! tags(work_id, name, kind)       -- name is NOCASE
//! meta(key, value)
//! ```
//!
//! `src/searchq.rs` documents the language and builds the SQL against exactly this.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OpenFlags};

use crate::corpus::Corpus;
use crate::model::{parse_ao3_date, split_authors};
use crate::searchq::{self, Query};

pub const SCHEMA: u32 = 1;

/// Where the search snapshot lives by default, beside the index cache.
pub fn default_path() -> PathBuf {
    if let Ok(p) = std::env::var("KINDRED_SEARCH_DB") {
        return PathBuf::from(p);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".cache/kindred-rs/search.db")
}

/// One search result row, before the caller turns it into a card.
#[derive(Debug, Clone)]
pub struct Hit {
    pub id: i64,
    pub score: f64,
}

/// A page of results plus the facts a reader needs to trust them.
#[derive(Debug, Clone)]
pub struct Results {
    pub ids: Vec<i64>,
    /// How many works matched in total, before the page was cut.
    pub total: i64,
    /// `(kind, name, count)` for the most common tags among the matches, per kind. This
    /// is what lets a reader narrow a query instead of re-typing it.
    pub facets: Vec<(String, String, i64)>,
    pub took_ms: u64,
    /// How the page was ordered, and why — a page ordered by popularity because OR made
    /// bm25 impossible must be able to say so.
    pub ranking: crate::searchq::Ranking,
}

/// Build `search.db` from the mirror.
///
/// One pass over `works`, one pass over `work_tags` joined to `tags`, one FTS rebuild,
/// one `ANALYZE`. Everything in a single transaction so a killed build leaves the
/// existing file untouched.
pub fn build(corpus: &Corpus, out: &Path) -> Result<BuildReport> {
    let tmp = out.with_extension("db.tmp");
    let _ = std::fs::remove_file(&tmp);
    if let Some(parent) = tmp.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let mut report = BuildReport::default();
    let started = std::time::Instant::now();
    {
        let conn = Connection::open(&tmp).context("creating search.db.tmp")?;
        conn.execute_batch(
            "PRAGMA journal_mode = OFF;
             PRAGMA synchronous = OFF;
             PRAGMA cache_size = -131072;
             CREATE TABLE works (
                 id INTEGER PRIMARY KEY,
                 title TEXT NOT NULL,
                 authors TEXT NOT NULL,
                 summary TEXT,
                 rating TEXT,
                 word_count INTEGER NOT NULL DEFAULT 0,
                 hits INTEGER NOT NULL DEFAULT 0,
                 kudos INTEGER NOT NULL DEFAULT 0,
                 bookmarks INTEGER NOT NULL DEFAULT 0,
                 chapters INTEGER,
                 complete INTEGER NOT NULL DEFAULT 0,
                 language TEXT,
                 updated_days INTEGER,
                 -- The display forms. A work page prints the date text and the chapter string,
                 -- not the parsed numbers, so the sidecar carries what the page prints.
                 updated TEXT,
                 chapters_text TEXT
             );
             CREATE TABLE tags (
                 work_id INTEGER NOT NULL,
                 -- The pool build needs the tag's id, not just its name: the engine weights a
                 -- candidate by the idf of each tag and has no name->id map at hand. Carrying
                 -- the id here is what lets the whole pool build answer from this file instead
                 -- of a 1.9 GB mirror whose page cache cannot hold it.
                 tag_id INTEGER NOT NULL DEFAULT 0,
                 name TEXT NOT NULL COLLATE NOCASE,
                 kind TEXT NOT NULL
             );
             -- Collaborator candidates: other works the same readers bookmarked. This table is
             -- 180k rows, and copying it here is what lets the whole pool answer from the
             -- snapshot instead of the mirror.
             CREATE TABLE interactions (
                 user_id INTEGER NOT NULL,
                 work_id INTEGER NOT NULL
             );
             CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE VIRTUAL TABLE fts USING fts5(
                 title, authors, summary,
                 content='works', content_rowid='id',
                 tokenize=\"unicode61 remove_diacritics 2\"
             );",
        )?;

        let tx_started = std::time::Instant::now();
        // The scan runs inside `with_dedicated`, and the destination statement is
        // prepared outside it: a `Statement` returned from that closure borrows the
        // pool's connection, which outlives the call and is exactly what the borrow
        // checker refuses.
        {
            let mut ins = conn.prepare(
                "INSERT INTO works (id, title, authors, summary, rating, word_count, hits,
                                    kudos, bookmarks, chapters, complete, language,
                                    updated_days, updated, chapters_text)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?;
            conn.execute_batch("BEGIN")?;
            let works = corpus.with_dedicated(|c| {
                let mut stmt = c.prepare(
                    "SELECT id, title, authors, summary, rating, word_count, hits, kudos,
                            bookmarks, chapters, complete, language, update_date
                     FROM works",
                )?;
                let mut n = 0u64;
                let mut rows = stmt.query([])?;
                while let Some(r) = rows.next()? {
                    let id: i64 = r.get(0)?;
                    let title: String = r.get(1)?;
                    // The mirror stores authors as AO3 wrote them (a comma-joined list);
                    // normalising the separators makes `author:` substring matching behave.
                    let authors: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
                    let authors = split_authors(&authors).join(", ");
                    let summary: Option<String> = r.get(3)?;
                    let rating: Option<String> = r.get(4)?;
                    // The mirror's counters are nullable: a work harvested from a blurb
                    // without a stats block has NULL where it has no number, and a NULL
                    // is not a zero (the ingest's own rule). Search treats it as absent,
                    // which for ordering is the same as zero and for `kudos:0` is not.
                    let words: i64 = r.get::<_, Option<i64>>(5)?.unwrap_or(0);
                    let hits: i64 = r.get::<_, Option<i64>>(6)?.unwrap_or(0);
                    let kudos: i64 = r.get::<_, Option<i64>>(7)?.unwrap_or(0);
                    let bookmarks: i64 = r.get::<_, Option<i64>>(8)?.unwrap_or(0);
                    let chapters_raw: Option<String> = r.get(9)?;
                    let complete: i64 = r.get::<_, Option<i64>>(10)?.unwrap_or(0);
                    let language: Option<String> = r.get(11)?;
                    let update_raw: Option<String> = r.get(12)?;
                    let (chapters, complete_flag) = parse_chapters(chapters_raw.as_deref(), complete);
                    let updated_days = update_raw.as_deref().and_then(parse_date_any);
                    ins.execute(params![
                        id,
                        title,
                        authors,
                        strip_html(summary.as_deref()),
                        rating,
                        words,
                        hits,
                        kudos,
                        bookmarks,
                        chapters,
                        complete_flag,
                        language,
                        updated_days,
                        update_raw,
                        chapters_raw
                    ])?;
                    n += 1;
                }
                Ok(n)
            })?;
            conn.execute_batch("COMMIT")?;
            report.works = works;
        }
        report.works_ms = tx_started.elapsed().as_millis() as u64;

        let tag_started = std::time::Instant::now();
        {
            let mut ins =
                conn.prepare("INSERT INTO tags (work_id, tag_id, name, kind) VALUES (?1, ?2, ?3, ?4)")?;
            conn.execute_batch("BEGIN")?;
            let tags = corpus.with_dedicated(|c| {
                let mut stmt = c.prepare(
                    "SELECT wt.work_id, wt.tag_id, t.name, wt.tag_type
                     FROM work_tags wt JOIN tags t ON t.id = wt.tag_id",
                )?;
                let mut n = 0u64;
                let mut rows = stmt.query([])?;
                while let Some(r) = rows.next()? {
                    let work_id: i64 = r.get(0)?;
                    let tag_id: i64 = r.get(1)?;
                    let name: String = r.get(2)?;
                    let kind: String = r.get(3)?;
                    ins.execute(params![work_id, tag_id, name, kind])?;
                    n += 1;
                }
                Ok(n)
            })?;
            conn.execute_batch("COMMIT")?;
            report.tags = tags;
        }
        report.tags_ms = tag_started.elapsed().as_millis() as u64;

        let inter_started = std::time::Instant::now();
        {
            let mut ins = conn.prepare("INSERT INTO interactions (user_id, work_id) VALUES (?1, ?2)")?;
            conn.execute_batch("BEGIN")?;
            let n = corpus.with_dedicated(|c| {
                // A mirror without the interaction table (test fixtures, or a mirror that has
                // never been through a reader sync) is not an error: the pool simply has no
                // collaborator candidates, which is the same answer as an empty table.
                let present: i64 = c.query_row(
                    "SELECT COUNT(*) FROM sqlite_master
                      WHERE type = 'table' AND name = 'user_work_interactions'",
                    [],
                    |r| r.get(0),
                )?;
                if present == 0 {
                    return Ok(0u64);
                }
                let mut stmt = c.prepare(
                    "SELECT user_id, work_id FROM user_work_interactions
                     WHERE interaction_type = 'bookmarked'",
                )?;
                let mut n = 0u64;
                let mut rows = stmt.query([])?;
                while let Some(r) = rows.next()? {
                    ins.execute(params![r.get::<_, i64>(0)?, r.get::<_, i64>(1)?])?;
                    n += 1;
                }
                Ok(n)
            })?;
            conn.execute_batch("COMMIT")?;
            report.interactions = n;
        }
        report.interactions_ms = inter_started.elapsed().as_millis() as u64;

        let idx_started = std::time::Instant::now();
        conn.execute_batch(
            "INSERT INTO fts(fts) VALUES('rebuild');
             CREATE INDEX tags_name ON tags(name, kind, work_id);
             CREATE INDEX tags_work ON tags(work_id, tag_id);
             CREATE INDEX tags_id ON tags(tag_id);
             CREATE INDEX works_kudos ON works(kudos DESC);
             CREATE INDEX works_updated ON works(updated_days DESC);
             CREATE INDEX interactions_work ON interactions(work_id, user_id);
             CREATE INDEX interactions_user ON interactions(user_id);
             ANALYZE;",
        )?;
        report.index_ms = idx_started.elapsed().as_millis() as u64;

        let (mirror_version, _) = corpus
            .with_dedicated(|c| {
                c.query_row("SELECT COALESCE(MAX(last_updated), ''), COUNT(*) FROM works", [], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })
            })
            .unwrap_or_default();
        conn.execute(
            "INSERT INTO meta(key, value) VALUES ('schema', ?1), ('built_at', ?2),
                    ('works', ?3), ('tags', ?4), ('mirror', ?5)",
            params![
                SCHEMA.to_string(),
                now_rfc3339(),
                report.works.to_string(),
                report.tags.to_string(),
                mirror_version
            ],
        )?;
        conn.execute_batch("PRAGMA optimize;")?;
    }
    report.total_ms = started.elapsed().as_millis() as u64;

    std::fs::rename(&tmp, out)
        .with_context(|| format!("moving {} into place", tmp.display()))?;
    report.path = out.to_path_buf();
    report.bytes = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    Ok(report)
}

#[derive(Debug, Default, Clone)]
pub struct BuildReport {
    pub works: u64,
    pub tags: u64,
    pub interactions: u64,
    pub works_ms: u64,
    pub tags_ms: u64,
    pub interactions_ms: u64,
    pub index_ms: u64,
    pub total_ms: u64,
    pub bytes: u64,
    pub path: PathBuf,
}

/// One read-only connection per thread, reopened when the snapshot file is replaced.
///
/// The first deployment opened a fresh connection per request. Measured after the load
/// test: **RSS 486 MB against a 400 MB budget** — the page cache SQLite allocates per
/// connection, multiplied by concurrent requests, on a 505 MB file. A thread-local
/// connection bounds that at one 4 MB cache per worker thread, and the inode+mtime stamp
/// is what keeps the atomic-rename swap safe: a new file is a new inode, so the next
/// query on that thread reopens. Nothing has to purge a cache.
fn with_conn<T>(path: &Path, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    struct Cached {
        path: PathBuf,
        stamp: (u64, u64, i64),
        conn: Connection,
    }
    std::thread_local! {
        static SLOT: std::cell::RefCell<Option<Cached>> = const { std::cell::RefCell::new(None) };
    }

    let stamp = {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).with_context(|| format!("stat {}", path.display()))?;
        (m.dev(), m.ino(), m.mtime())
    };

    SLOT.with(|slot| {
        let mut slot = slot.borrow_mut();
        let fresh = !matches!(slot.as_ref(), Some(c) if c.path == path && c.stamp == stamp);
        if fresh {
            *slot = Some(Cached {
                path: path.to_path_buf(),
                stamp,
                conn: open_readonly(path)?,
            });
        }
        let cached = slot.as_ref().expect("just inserted");
        f(&cached.conn)
    })
}

fn open_readonly(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("opening {}", path.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    // `temp_store = FILE` on purpose. The facet query groups over the whole match set,
    // which SQLite answers with a temporary b-tree; with `temp_store = MEMORY` that
    // b-tree lives in the heap and is handed back to an allocator that keeps it — measured
    // as RSS climbing 183 → 407 → 495 → 521 MB across three gate runs, against a 400 MB
    // budget. On file it costs a temp file per query and nothing that outlives it.
    conn.execute_batch(
        "PRAGMA query_only = 1;
         PRAGMA cache_size = -4096;
         PRAGMA mmap_size = 0;
         PRAGMA temp_store = FILE;",
    )?;
    Ok(conn)
}

/// True when a usable snapshot exists.
pub fn available(path: &Path) -> bool {
    path.exists()
}

/// Run a parsed query against the snapshot.
pub fn search(path: &Path, q: &Query) -> Result<Results> {
    let started = std::time::Instant::now();
    let sql = searchq::to_sql(q);
    with_conn(path, |conn| {

    let join = if sql.match_sql.is_some() {
        "JOIN fts ON fts.rowid = w.id"
    } else {
        ""
    };
    let match_clause = if sql.match_sql.is_some() {
        "fts MATCH ?"
    } else {
        "1"
    };
    let where_extra = if sql.where_sql.is_empty() {
        format!("WHERE {match_clause}")
    } else {
        format!("WHERE {match_clause} AND {}", sql.where_sql)
    };

    let select = format!(
        "SELECT w.id FROM works w {join} {where_extra} ORDER BY {} LIMIT ? OFFSET ?",
        sql.order_sql
    );

    let mut binds: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(m) = &sql.match_sql {
        binds.push(m.clone().into());
    }
    binds.extend(sql.params.clone());
    binds.push((sql.limit as i64).into());
    binds.push((sql.offset as i64).into());

    let mut stmt = conn.prepare(&select)?;
    let ids: Vec<i64> = stmt
        .query_map(rusqlite::params_from_iter(binds.iter()), |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;

    // The count is the same predicate without the window. It is a second query on
    // purpose: `COUNT(*) OVER ()` would make SQLite materialise every match, which is
    // the whole corpus for a broad query.
    let count_sql = format!("SELECT COUNT(*) FROM works w {join} {where_extra}");
    let mut count_binds: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(m) = &sql.match_sql {
        count_binds.push(m.clone().into());
    }
    count_binds.extend(sql.params.clone());
    let total: i64 = conn.query_row(
        &count_sql,
        rusqlite::params_from_iter(count_binds.iter()),
        |r| r.get(0),
    )?;

    Ok(Results {
        ids,
        total,
        facets: Vec::new(),
        took_ms: started.elapsed().as_millis() as u64,
        ranking: sql.ranking,
    })
    })
}

/// Facets for the current query: the most common tags among the matches, per kind.
///
/// Runs only when the caller asks (the HTML page does, the API does when `facets=1`),
/// because it is one grouped scan per kind over the same match set.
pub fn facets(path: &Path, q: &Query, per_kind: usize) -> Result<Vec<(String, String, i64)>> {
    let sql = searchq::to_sql(q);
    with_conn(path, |conn| {
    let join = if sql.match_sql.is_some() {
        "JOIN fts ON fts.rowid = w.id"
    } else {
        ""
    };
    let match_clause = if sql.match_sql.is_some() {
        "fts MATCH ?"
    } else {
        "1"
    };
    let where_extra = if sql.where_sql.is_empty() {
        format!("WHERE {match_clause}")
    } else {
        format!("WHERE {match_clause} AND {}", sql.where_sql)
    };
    let inner = format!("SELECT w.id FROM works w {join} {where_extra}");

    let stmt_sql = format!(
        "WITH m AS ({inner})
         SELECT t.kind, t.name, COUNT(*) AS n
         FROM m JOIN tags t ON t.work_id = m.id
         GROUP BY t.kind, t.name
         ORDER BY n DESC
         LIMIT {}",
        per_kind.saturating_mul(8).max(24)
    );

    let mut binds: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(m) = &sql.match_sql {
        binds.push(m.clone().into());
    }
    binds.extend(sql.params.clone());

    let mut stmt = conn.prepare(&stmt_sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(binds.iter()))?;
    let mut all: Vec<(String, String, i64)> = Vec::new();
    while let Some(r) = rows.next()? {
        all.push((r.get(0)?, r.get(1)?, r.get(2)?));
    }
    // Cap per kind so one tag type cannot fill the whole rail.
    let mut per: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut out = Vec::new();
    for (kind, name, n) in all {
        let count = per.entry(kind.clone()).or_insert(0);
        if *count >= per_kind {
            continue;
        }
        *count += 1;
        out.push((kind, name, n));
    }
    Ok(out)
    })
}

/// Tag completion: canonical names starting with `prefix`, most-used first.
///
/// A tag filter matches a canonical name exactly, which is right — `fandom:original` is
/// not "Original Work" — and unusable without a way to find the name. AO3 answers that
/// with autocomplete and so does this; the suggestion is the tag the filter will match.
pub fn suggest(path: &Path, prefix: &str, limit: usize) -> Result<Vec<(String, String, i64)>> {
    with_conn(path, |conn| {
        let mut stmt = conn.prepare(
            "SELECT kind, name, COUNT(DISTINCT work_id) AS n
             FROM tags
             WHERE name LIKE ?1
             GROUP BY kind, name
             ORDER BY n DESC, name
             LIMIT ?2",
        )?;
        let pattern = format!("{}%", prefix.replace('%', ""));
        let rows = stmt
            .query_map(params![pattern, limit as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
}

/// A one-line summary of the snapshot, for `/api/v1/mirror/status` and the doctor.
pub fn describe(path: &Path) -> Result<serde_json::Value> {
    with_conn(path, |conn| {
        let mut stmt = conn.prepare("SELECT key, value FROM meta")?;
        let mut rows = stmt.query([])?;
        let mut map = serde_json::Map::new();
        while let Some(r) = rows.next()? {
            let k: String = r.get(0)?;
            let v: String = r.get(1)?;
            map.insert(k, serde_json::Value::String(v));
        }
        Ok(serde_json::Value::Object(map))
    })
}

/// `12/?` → `(12, 0)`; `12/12` → `(12, 1)`. The mirror's `chapters` text keeps AO3's
/// own notation, and a work is complete when the posted count equals the total.
fn parse_chapters(raw: Option<&str>, complete: i64) -> (Option<i64>, i64) {
    let Some(raw) = raw else {
        return (None, complete);
    };
    let (posted, total) = raw.split_once('/').unwrap_or((raw, "?"));
    let posted: Option<i64> = posted.trim().parse().ok();
    let complete = match total.trim() {
        "?" => complete,
        t => match (posted, t.parse::<i64>().ok()) {
            (Some(p), Some(t)) if t > 0 && p >= t => 1,
            _ => 0,
        },
    };
    (posted, complete)
}

/// AO3 writes `14 Nov 2025` on the page; some rows carry ISO from the earlier harvest.
/// The parser lives in `searchq` so the snapshot and the query agree on what a date is.
fn parse_date_any(raw: &str) -> Option<i64> {
    crate::searchq::date_to_days(raw)
}

/// AO3 summaries are HTML (`<p>…</p>`, `<br/>`). FTS tokenising raw tags would index
/// `p` and `br` as words and rank a summary by its markup.
fn strip_html(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for c in raw.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    let cleaned = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
    let trimmed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn now_rfc3339() -> String {
    // The server binary has no date crate (chrono is ingest-only), and a build stamp
    // only needs to be sortable and human-readable.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format!("epoch:{secs}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapters_parse_from_aos_notation() {
        assert_eq!(parse_chapters(Some("12/?"), 0), (Some(12), 0));
        assert_eq!(parse_chapters(Some("12/12"), 0), (Some(12), 1));
        assert_eq!(parse_chapters(Some("3/9"), 0), (Some(3), 0));
        assert_eq!(parse_chapters(None, 1), (None, 1));
    }

    #[test]
    fn dates_parse_in_both_formats_the_mirror_holds() {
        assert!(parse_date_any("14 Nov 2025").is_some());
        assert!(parse_date_any("2025-11-14").is_some());
        assert!(parse_date_any("2025-11-14T10:00:00Z").is_some());
        assert_eq!(parse_date_any("nonsense"), None);
    }

    #[test]
    fn summaries_lose_their_markup() {
        let s = strip_html(Some("<p>It begins<br/>here &amp; there.</p>")).unwrap();
        assert_eq!(s, "It begins here & there.");
        assert_eq!(strip_html(Some("<p></p>")), None);
    }
}
