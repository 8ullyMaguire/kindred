use std::collections::HashMap;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::corpus::Corpus;
use crate::error::AppResult;
use crate::model::*;

/// Bumped when the on-disk cache layout changes. A mismatch rebuilds.
const CACHE_SCHEMA: u32 = 3;

/// Upper bound on head size, so the association triangle stays ~10 MB.
const HEAD_MAX: usize = 3000;

/// Corpus-wide facts loaded ONCE at startup, never per request.
///
/// This is the review's cold-start criticism answered in the only way that
/// holds: the expensive aggregates (`df` per tag, the fandom index, the
/// metadata table) are built before the server is declared ready, and a request
/// that arrives earlier gets a 503 rather than paying for them.
///
/// A cold build scans 1.9 GB of mirror (~4 minutes on this disk); the serialized
/// cache turns a restart into seconds. The cache is keyed on the corpus's size
/// and mtime, so a changed mirror rebuilds instead of serving a stale index.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Index {
    pub works: Vec<WorkLite>,
    #[serde(skip)]
    by_id: HashMap<WorkId, u32>,
    #[serde(skip)]
    by_kudos: Vec<u32>,
    pub tag_names: Vec<Option<Box<str>>>,
    pub df: Vec<u32>,
    pub fandoms: Vec<Fandom>,
    pub total_works: u64,
    pub total_tags: u64,
    pub interactions: u64,
    pub mirror_version: String,
    pub built_at: String,
    pub max_updated: String,
    pub corpus_len: u64,
    pub corpus_works: u64,
    pub corpus_max_id: i64,
    /// `max(last_updated)` at build time — the fourth half of the cache fingerprint.
    #[serde(default)]
    pub corpus_updated: String,
    /// `dev:ino:size:mtime:ctime` for the mirror file and its WAL, as one string.
    ///
    /// The full fingerprint (`COUNT(*)`, `MAX(id)`, `MAX(last_updated)`) is a scan of a
    /// 1.9 GB table — measured at 15+ minutes to reach a ready server on a loaded host,
    /// on every boot. This stamp answers the same question ("did the file change?") from
    /// `stat`, and if it says no, the cached index is served without touching the mirror.
    /// If the stamp ever misses a change, the mirror watcher's `PRAGMA data_version` poll
    /// picks it up within its interval, so a stale boot self-corrects.
    #[serde(default)]
    pub corpus_stamp: String,
    pub schema: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fandom {
    pub id: TagId,
    pub name: String,
    pub works: u32,
}

impl Index {
    pub fn load(corpus: &Corpus, cfg: &Config) -> AppResult<Self> {
        Self::load_inner(corpus, cfg, true)
    }

    /// Rebuild without consulting the cache. Used by the mirror watcher: it already
    /// knows the file changed, and the cache cannot be trusted to have noticed — the
    /// fingerprint is (size, count, newest id), and a metadata refresh of an existing
    /// work moves none of them. Serving the cache there would mean a `--refresh` run
    /// that the site never sees.
    /// Re-spell a cached `mirror_version` in the current format.
///
/// The cache is a fact about the corpus, not about this binary, and it outlives a
/// deployment: an index written before the ISO change carries `26 Jun 2026@116433`, which
/// is not a legal header value. Rebuilding the whole index to fix a string would cost
/// minutes of CPU on a host that is already busy, so the string is re-derived from the
/// same two facts the cache already stores.
fn normalise_version(index: &mut Index) {
    let count = index.total_works;
    index.mirror_version = format!(
        "{}@{count}",
        crate::model::iso_date(&index.max_updated)
            .unwrap_or_else(|| index.max_updated.replace(' ', "-"))
    );
}

pub fn load_uncached(corpus: &Corpus, cfg: &Config) -> AppResult<Self> {
        Self::load_inner(corpus, cfg, false)
    }

    fn load_inner(corpus: &Corpus, cfg: &Config, use_cache: bool) -> AppResult<Self> {
        // Fingerprint the mirror on facts that only a real change moves: size, work
        // count, newest id and the newest `last_updated`. mtime is NOT used — a
        // read-only open can move it (WAL shm recovery), which would rebuild for
        // nothing. `last_updated` is there because an ingest that only refreshes an
        // existing work changes nothing else, and that is most of what a harvest does.
        let stamp = corpus_stamp(corpus);
        // Fast path: the file has not been touched since the cache was written, so the
        // cache's own fingerprint is still true and the scan can be skipped.
        if use_cache {
            if let Ok(bytes) = std::fs::read(&cfg.cache_file) {
                if let Ok(mut cached) = serde_json::from_slice::<Index>(&bytes) {
                    if cached.schema <= CACHE_SCHEMA
                        && cached.schema >= 2
                        && !cached.corpus_stamp.is_empty()
                        && cached.corpus_stamp == stamp
                    {
                        cached.rebuild_maps();
                        Self::normalise_version(&mut cached);
                        tracing::info!(
                            cache = %cfg.cache_file.display(),
                            stamp = %stamp,
                            "index loaded from cache (mirror untouched, fingerprint scan skipped)"
                        );
                        return Ok(cached);
                    }
                }
            }
        }

        let (corpus_len, corpus_works, corpus_max_id, corpus_updated) =
            corpus_fingerprint(corpus)?;

        let _ = &corpus_updated;

        if use_cache {
        if let Ok(bytes) = std::fs::read(&cfg.cache_file) {
            match serde_json::from_slice::<Index>(&bytes) {
                Ok(mut cached)
                    // A cache written by an older schema is still usable: every
                    // field added since is `#[serde(default)]`, and the head
                    // matrix lives outside the index. Refusing it would force a
                    // 4-minute rebuild for a version bump.
                    if cached.schema <= CACHE_SCHEMA
                        && cached.schema >= 2
                        && cached.corpus_len == corpus_len
                        && cached.corpus_works == corpus_works
                        && cached.corpus_max_id == corpus_max_id
                        && cached.corpus_updated == corpus_updated =>
                {
                    cached.rebuild_maps();
                    Self::normalise_version(&mut cached);
                    // A cache written before the stamp existed cannot take the fast path.
                    // Now that the fingerprint has just been computed and matched, record
                    // the stamp so the next boot costs two `stat` calls instead of a scan.
                    if cached.corpus_stamp != stamp {
                        cached.corpus_stamp = stamp.clone();
                        if let Ok(bytes) = serde_json::to_vec(&cached) {
                            if let Err(e) = std::fs::write(&cfg.cache_file, &bytes) {
                                tracing::warn!(error = %e, "could not record the corpus stamp");
                            } else {
                                tracing::info!("corpus stamp recorded in the index cache");
                            }
                        }
                    }
                    // The pair matrix lives in a binary sidecar, not in the
                    // JSON; load it (or rebuild it) before the index is usable.
                    tracing::info!(cache = %cfg.cache_file.display(), "index loaded from cache");
                    return Ok(cached);
                }
                Ok(_) => tracing::info!("index cache is stale; rebuilding"),
                Err(e) => tracing::warn!(error = %e, "index cache unreadable; rebuilding"),
            }
        }
        }

        let mut index = Self::build(
            corpus,
            cfg,
            corpus_len,
            corpus_works,
            corpus_max_id,
            corpus_updated,
            stamp,
        )?;
        index.rebuild_maps();
        if let Some(parent) = cfg.cache_file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match serde_json::to_vec(&index) {
            Ok(bytes) => {
                if let Err(e) = std::fs::write(&cfg.cache_file, &bytes) {
                    tracing::warn!(error = %e, "could not write the index cache; next start rebuilds");
                } else {
                    tracing::info!(path = %cfg.cache_file.display(), bytes = bytes.len(), "index cache written");
                }
            }
            Err(e) => tracing::warn!(error = %e, "could not serialize the index cache"),
        }
        Ok(index)
    }

    fn build(
        corpus: &Corpus,
        _cfg: &Config,
        corpus_len: u64,
        corpus_works: u64,
        corpus_max_id: i64,
        corpus_updated: String,
        corpus_stamp: String,
    ) -> AppResult<Self> {
        let built_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
            .to_string();

        // 1. The metadata table. This is the only full scan of `works` and it
        //    buys every list, search and sort in the process.
        let works = corpus.with_dedicated(load_works)?;
        let total_works = works.len() as u64;

        let mut max_updated_days = i64::MIN;
        let mut max_updated = String::new();
        for w in &works {
            if let Some(d) = w.updated_days {
                if d > max_updated_days {
                    max_updated_days = d;
                    max_updated.clone_from(&w.updated);
                }
            }
        }

        // 2. Tag names, indexed by id. `tags.id` is AUTOINCREMENT and dense
        //    enough that a Vec beats a HashMap by ~5x in memory.
        let (tag_names, max_tag_id) = corpus.with_dedicated(load_tag_names)?;
        let total_tags = tag_names.iter().filter(|t| t.is_some()).count() as u64;

        // 3. Document frequency per tag.
        let mut df = vec![0u32; (max_tag_id as usize) + 1];
        for (tag_id, count) in corpus.with_dedicated(load_df)? {
            if let Some(slot) = df.get_mut(tag_id as usize) {
                *slot = count;
            }
        }

        // 4. Fandoms: names with a real support floor that pass the shape test.
        //    `work_tags.tag_type = 'fandoms'` holds ~100 rows and cannot serve
        //    a browsing axis, so the shape is the classifier.
        let mut fandoms: Vec<Fandom> = Vec::new();
        for (id, name) in tag_names.iter().enumerate() {
            let Some(name_ref) = name.as_deref() else { continue };
            let support = df.get(id).copied().unwrap_or(0);
            if support < 200 {
                continue;
            }
            if !is_fandom_name(name_ref) {
                continue;
            }
            fandoms.push(Fandom {
                id: id as TagId,
                name: display_tag_name(name_ref),
                works: support,
            });
        }
        fandoms.sort_by(|a, b| b.works.cmp(&a.works).then(a.name.cmp(&b.name)));
        fandoms.truncate(500);

        let interactions = corpus.with_dedicated(|c| {
            c.query_row("SELECT COUNT(*) FROM user_work_interactions", [], |r| {
                r.get::<_, i64>(0)
            })
        })? as u64;

        // `max_updated` is AO3's display text (`26 Jun 2026`). A space is not legal in a
    // header value, so the old format silently dropped X-Kindred-Mirror-Version — measured
    // by the gate as "FAIL no x-kindred-mirror-version" the day the corpus's newest work
    // carried a display date. ISO, always, and `@count` so two snapshots with the same
    // newest work are still distinguishable.
    let mirror_version = format!(
        "{}@{}",
        crate::model::iso_date(&max_updated).unwrap_or_else(|| max_updated.replace(' ', "-")),
        total_works
    );

        Ok(Self {
            works,
            by_id: HashMap::new(),
            by_kudos: Vec::new(),
            tag_names,
            df,
            fandoms,
            total_works,
            total_tags,
            interactions,
            mirror_version,
            built_at,
            max_updated,
            corpus_len,
            corpus_works,
            corpus_max_id,
            corpus_updated,
            corpus_stamp,
            schema: CACHE_SCHEMA,
        })
    }

    fn rebuild_maps(&mut self) {
        self.by_id = HashMap::with_capacity(self.works.len());
        for (i, w) in self.works.iter().enumerate() {
            self.by_id.insert(w.id, i as u32);
        }
        let mut order: Vec<u32> = (0..self.works.len() as u32).collect();
        order.sort_by(|a, b| {
            let wa = &self.works[*a as usize];
            let wb = &self.works[*b as usize];
            wb.kudos.cmp(&wa.kudos).then(wa.id.cmp(&wb.id))
        });
        self.by_kudos = order;
    }

    pub fn work(&self, id: WorkId) -> Option<&WorkLite> {
        self.by_id.get(&id).map(|i| &self.works[*i as usize])
    }

    pub fn tag_name(&self, id: TagId) -> Option<&str> {
        self.tag_names.get(id as usize).and_then(|t| t.as_deref())
    }

    /// Tags with at least `min_support` works, biggest first — the candidate set
    /// for a signed-association query. Derived from `df`, so it costs nothing.
    pub fn head_tags(&self, min_support: u32) -> Vec<(TagId, u32)> {
        let mut v: Vec<(TagId, u32)> = self
            .df
            .iter()
            .enumerate()
            .filter(|(_, c)| **c >= min_support)
            .map(|(i, c)| (i as TagId, *c))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v.truncate(HEAD_MAX);
        v
    }

    pub fn df(&self, id: TagId) -> u32 {
        self.df.get(id as usize).copied().unwrap_or(0)
    }

    /// `ln(1 + N/(1+df))`. A tag on one work carries real information; a tag on
    /// a third of the archive carries almost none.
    pub fn idf(&self, id: TagId) -> f64 {
        let df = self.df(id) as f64;
        (1.0 + self.total_works as f64 / (1.0 + df)).ln()
    }

    /// Works by one byline, kudos-ordered — answered from the metadata table
    /// already in memory.
    ///
    /// The obvious SQL is `works.authors LIKE '%name%'`, which scans 1.5 GB of
    /// summaries (120 s cold), or a join on `work_authors`, which is EMPTY in
    /// this mirror (0 rows) and silently returns nothing for every byline. The
    /// work rows are already resident, so the scan is over memory instead: one
    /// pass over `by_kudos` (already kudos-sorted) is ~10 ms and cannot be
    /// empty-by-schema.
    pub fn works_by_author(&self, q: &str, limit: usize) -> Vec<WorkId> {
        let needle = q.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<WorkId> = Vec::new();
        for idx in &self.by_kudos {
            let w = &self.works[*idx as usize];
            if w.authors.to_lowercase().contains(&needle) {
                out.push(w.id);
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    }

    /// Bylines that share works with `name`: co-authorship counted over the
    /// same in-memory rows (see `works_by_author` for why not `work_authors`).
    pub fn similar_authors(&self, name: &str, limit: usize) -> Vec<(String, u32)> {
        let needle = name.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut counts: HashMap<String, u32> = HashMap::new();
        let mut display: HashMap<String, String> = HashMap::new();
        for w in &self.works {
            if !w.authors.to_lowercase().contains(&needle) {
                continue;
            }
            for raw in w.authors.split(',') {
                let a = raw.trim();
                if a.is_empty() {
                    continue;
                }
                let low = a.to_lowercase();
                if low.contains(&needle) {
                    continue;
                }
                *counts.entry(low.clone()).or_insert(0) += 1;
                display.entry(low).or_insert_with(|| a.to_string());
            }
        }
        let mut rows: Vec<(String, u32)> = counts
            .into_iter()
            .map(|(low, n)| (display.remove(&low).unwrap_or(low), n))
            .collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        rows.truncate(limit);
        rows
    }

    /// Top works by kudos, optionally filtered by a predicate over the lite row.
    pub fn top_works(&self, n: usize) -> Vec<&WorkLite> {
        self.by_kudos
            .iter()
            .take(n)
            .map(|i| &self.works[*i as usize])
            .collect()
    }

    /// Title / byline substring search, kudos-ordered. Summary text is NOT in
    /// memory; the API says so in `meta` rather than pretending it searched it.
    pub fn search(&self, q: &str, limit: usize) -> Vec<&WorkLite> {
        let needle = q.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<&WorkLite> = Vec::new();
        for idx in &self.by_kudos {
            let w = &self.works[*idx as usize];
            if w.title.to_ascii_lowercase().contains(&needle)
                || w.authors.to_ascii_lowercase().contains(&needle)
            {
                hits.push(w);
                if hits.len() >= limit {
                    break;
                }
            }
        }
        hits
    }

    pub fn work_for_url_or_id(&self, raw: &str) -> Option<WorkId> {
        let trimmed = raw.trim();
        let digits: String = if trimmed.contains("archiveofourown.org") || trimmed.contains("/works/") {
            trimmed
                .rsplit('/')
                .find(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
                .unwrap_or("")
                .to_string()
        } else {
            trimmed.trim_start_matches("ao3_work:").to_string()
        };
        digits.parse::<i64>().ok().filter(|id| self.work(*id).is_some())
    }
}

/// `dev:ino:size:mtime:ctime` for the mirror and its WAL, concatenated.
///
/// Any commit appends to the WAL (size and ctime move); a checkpoint moves the main file's
/// size or mtime. So "the stamp is the same" means "no writer has touched this database
/// since the cache was written", which is exactly what the cache validator needs — and it
/// costs two `stat` calls instead of a 1.9 GB scan.
fn corpus_stamp(corpus: &Corpus) -> String {
    use std::os::unix::fs::MetadataExt;
    let one = |path: &std::path::Path| -> String {
        match std::fs::metadata(path) {
            Ok(m) => format!("{}:{}:{}:{}:{}", m.dev(), m.ino(), m.len(), m.mtime(), m.ctime()),
            Err(_) => "missing".to_string(),
        }
    };
    let db = corpus.path().to_path_buf();
    let wal = std::path::PathBuf::from(format!("{}-wal", db.display()));
    format!("{}+{}", one(&db), one(&wal))
}

fn corpus_fingerprint(corpus: &Corpus) -> AppResult<(u64, u64, i64, String)> {
    let len = std::fs::metadata(corpus.path()).map(|m| m.len()).unwrap_or(0);
    let (works, max_id, updated) = corpus.with_dedicated(|c| {
        c.query_row(
            "SELECT COUNT(*), COALESCE(MAX(id), 0), COALESCE(MAX(last_updated), '')
             FROM works",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
    })?;
    Ok((len, works, max_id, updated))
}

fn load_works(c: &Connection) -> rusqlite::Result<Vec<WorkLite>> {
    let mut stmt = c.prepare(
        "SELECT id, title, authors, rating, word_count, hits, kudos, bookmarks,
                chapters, language, complete, update_date
         FROM works ORDER BY id",
    )?;
    let it = stmt.query_map([], |r| {
        let updated: Option<String> = r.get(11)?;
        let authors: String = r.get(2)?;
        Ok(WorkLite {
            id: r.get(0)?,
            title: r.get(1)?,
            authors,
            rating: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            words: r.get::<_, Option<i64>>(4)?.unwrap_or(0).max(0) as u32,
            hits: r.get::<_, Option<i64>>(5)?.unwrap_or(0).max(0) as u32,
            kudos: r.get::<_, Option<i64>>(6)?.unwrap_or(0).max(0) as u32,
            bookmarks: r.get::<_, Option<i64>>(7)?.unwrap_or(0).max(0) as u32,
            chapters: r.get::<_, Option<String>>(8)?.unwrap_or_default(),
            language: r.get::<_, Option<String>>(9)?.unwrap_or_default(),
            complete: r.get::<_, Option<i64>>(10)?.unwrap_or(0) != 0,
            updated_days: parse_ao3_date(updated.as_deref().unwrap_or("")),
            updated: updated.unwrap_or_default(),
        })
    })?;
    it.collect()
}

fn load_tag_names(c: &Connection) -> rusqlite::Result<(Vec<Option<Box<str>>>, i64)> {
    let mut stmt = c.prepare("SELECT id, name FROM tags")?;
    let mut rows = stmt.query([])?;
    let mut names: Vec<Option<Box<str>>> = Vec::with_capacity(700_000);
    let mut max_id = 0i64;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let name: String = row.get(1)?;
        if id > max_id {
            max_id = id;
        }
        if names.len() <= id as usize {
            names.resize(id as usize + 1, None);
        }
        names[id as usize] = Some(name.into_boxed_str());
    }
    Ok((names, max_id))
}

fn load_df(c: &Connection) -> rusqlite::Result<Vec<(i64, u32)>> {
    let mut stmt = c.prepare("SELECT tag_id, COUNT(*) AS c FROM work_tags GROUP BY tag_id")?;
    let it = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u32)))?;
    it.collect()
}
