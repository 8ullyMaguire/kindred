use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::Serialize;

use crate::error::{AppError, AppResult};
use crate::model::*;

/// The only type in the process that owns a SQLite connection.
///
/// Connections are opened `SQLITE_OPEN_READ_ONLY` and the handle also carries
/// `PRAGMA query_only`, so a write is refused by SQLite as well as by the type
/// system. Nothing on a request path reaches the network; the crawler that built
/// this mirror is a separate process and is not part of this crate.
pub struct Corpus {
    path: PathBuf,
    conns: Vec<Mutex<Connection>>,
    next: AtomicUsize,
    /// tag_id → AO3 tag type (`fandoms`, `characters`, `relationships`,
    /// `freeforms`, `warnings`, `categories`, `ratings`). A tag's type is fixed
    /// for the life of the mirror, so this is cached for the process: the
    /// neighbours page asks for up to 400 of them per request.
    types: RwLock<HashMap<TagId, String>>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
    pub works: u64,
    pub tags: u64,
    pub interactions: u64,
    pub cooccurrence_edges: u64,
}

static COUNTS_CACHE: std::sync::Mutex<Option<(std::time::Instant, Counts)>> =
    std::sync::Mutex::new(None);

impl Corpus {
    /// `max(last_updated)@count`, the snapshot's own name.
    ///
    /// The index builds the same string from the same two facts; this exists so a build
    /// step (the sitemap) can name the snapshot without loading the index.
    pub fn version_string(&self) -> anyhow::Result<String> {
        let (max, count): (Option<String>, i64) = self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT MAX(last_updated), COUNT(*) FROM works",
            )?;
            let row = stmt.query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(row)
        })?;
        let raw = max.unwrap_or_else(|| "unknown".into());
        let date = crate::model::iso_date(&raw).unwrap_or_else(|| raw.replace(' ', "-"));
        Ok(format!("{date}@{count}"))
    }

    pub fn open(path: &Path, pool: usize) -> anyhow::Result<Self> {
        let pool = pool.max(1);
        let mut conns = Vec::with_capacity(pool);
        for _ in 0..pool {
            let conn = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(|e| anyhow::anyhow!("opening {} read-only: {e}", path.display()))?;
            conn.execute_batch(
                "PRAGMA query_only = ON; PRAGMA busy_timeout = 5000; PRAGMA mmap_size = 134217728;",
            )?;
            conns.push(Mutex::new(conn));
        }
        Ok(Self {
            path: path.to_path_buf(),
            conns,
            next: AtomicUsize::new(0),
            types: RwLock::new(HashMap::new()),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> AppResult<T> {
        let i = self.next.fetch_add(1, Ordering::Relaxed) % self.conns.len();
        let guard = match self.conns[i].lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        f(&guard).map_err(AppError::Db)
    }

    /// Used only by the startup index loader. It opens its OWN connection
    /// rather than borrowing a pooled slot: a four-minute scan must not hold
    /// one of the four connections a request needs.
    /// The AO3 type of each tag, for the types the mirror actually carries.
    ///
    /// `work_tags` is keyed `(work_id, tag_id, tag_type)`, so a tag's type is not
    /// on the `tags` row — it has to be read off an assignment. `LIMIT 1` on the
    /// `tag_id` index is a single index seek per tag (microseconds), which is why
    /// this is per-request rather than precomputed for 650k tags.
    ///
    /// Returns "unknown" for a tag with no assignments, and that string is shown
    /// as-is: a page must not silently call an untyped tag a freeform.
    pub fn tag_types(&self, ids: &[TagId]) -> AppResult<HashMap<TagId, String>> {
        let mut out: HashMap<TagId, String> = HashMap::new();
        {
            let cache = match self.types.read() {
                Ok(c) => c,
                Err(p) => p.into_inner(),
            };
            for id in ids {
                if let Some(t) = cache.get(id) {
                    out.insert(*id, t.clone());
                }
            }
        }
        let missing: Vec<TagId> = ids
            .iter()
            .filter(|id| !out.contains_key(*id))
            .copied()
            .collect();
        if missing.is_empty() {
            return Ok(out);
        }
        let mut fresh: HashMap<TagId, String> = HashMap::new();
        for id in missing {
            let t: Option<String> = self.with(|c| {
                let mut st = c.prepare_cached(
                    "SELECT tag_type FROM work_tags WHERE tag_id = ?1 LIMIT 1",
                )?;
                st.query_row([id], |r| r.get::<_, String>(0)).optional()
            })?;
            fresh.insert(id, t.unwrap_or_else(|| "unknown".to_string()));
        }
        {
            let mut cache = match self.types.write() {
                Ok(c) => c,
                Err(p) => p.into_inner(),
            };
            for (k, v) in &fresh {
                cache.insert(*k, v.clone());
            }
        }
        out.extend(fresh);
        Ok(out)
    }

    /// Per-reader bookmark lists, for held-out evaluation.
    ///
    /// Collected in one scan and grouped in memory: 6,262 readers over 180,697
    /// interactions is ~1.4 MB of ids, and doing it per reader would be 6,262
    /// queries against a table with no covering index for that shape.
    pub fn reader_lists(
        &self,
        min_bookmarks: usize,
        limit: usize,
    ) -> AppResult<Vec<(i64, Vec<WorkId>)>> {
        let mut all: Vec<(i64, Vec<WorkId>)> = self.with(|c| {
            let mut st = c.prepare(
                "SELECT user_id, work_id FROM user_work_interactions \
                 ORDER BY user_id, work_id",
            )?;
            let mut rows = st.query([])?;
            let mut out: Vec<(i64, Vec<WorkId>)> = Vec::new();
            let mut cur: Option<(i64, Vec<WorkId>)> = None;
            while let Some(row) = rows.next()? {
                let uid: i64 = row.get(0)?;
                let wid: i64 = row.get(1)?;
                match cur.as_mut() {
                    Some((id, v)) if *id == uid => v.push(wid),
                    _ => {
                        if let Some(done) = cur.replace((uid, vec![wid])) {
                            out.push(done);
                        }
                    }
                }
            }
            if let Some(done) = cur.take() {
                out.push(done);
            }
            Ok(out)
        })?;
        all.retain(|(_, v)| v.len() >= min_bookmarks);
        all.truncate(limit);
        Ok(all)
    }

    pub fn with_dedicated<T>(
        &self,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> AppResult<T> {
        let conn = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| AppError::Internal(format!("opening {} for the index loader: {e}", self.path.display())))?;
        conn.execute_batch("PRAGMA query_only = ON; PRAGMA busy_timeout = 15000;")
            .map_err(AppError::Db)?;
        f(&conn).map_err(AppError::Db)
    }

    /// The cached counts, without computing them. A page that would otherwise wait for the
    /// scan can render what it has and say so.
    pub fn counts_cached() -> Option<Counts> {
        let g = COUNTS_CACHE.lock().ok()?;
        let (at, c) = g.as_ref()?;
        if at.elapsed() < std::time::Duration::from_secs(600) {
            Some(c.clone())
        } else {
            None
        }
    }

    /// Cached for ten minutes: three `COUNT(*)`s over the mirror measured 19.1 s cold
    /// (`/home/alvaro/kindling-data/ao3_metadata.db`: 116,433 works, 650,003 tags, 180,697
    /// interactions), which put /stats past a 45 s timeout. These numbers change once a night
    /// when the ingest runs, so a stale window of minutes cannot mislead anyone.
    pub fn counts(&self) -> AppResult<Counts> {
        if let Ok(g) = COUNTS_CACHE.lock() {
            if let Some((at, c)) = g.as_ref() {
                if at.elapsed() < std::time::Duration::from_secs(600) {
                    return Ok(c.clone());
                }
            }
        }
        let fresh = self.with(|c| {
            let works = c.query_row("SELECT COUNT(*) FROM works", [], |r| r.get::<_, i64>(0))?;
            let tags = c.query_row("SELECT COUNT(*) FROM tags", [], |r| r.get::<_, i64>(0))?;
            let interactions =
                c.query_row("SELECT COUNT(*) FROM user_work_interactions", [], |r| r.get::<_, i64>(0))?;
            Ok(Counts {
                works: works as u64,
                tags: tags as u64,
                interactions: interactions as u64,
                cooccurrence_edges: 0,
            })
        })?;
        if let Ok(mut g) = COUNTS_CACHE.lock() {
            *g = Some((std::time::Instant::now(), fresh.clone()));
        }
        Ok(fresh)
    }

    pub fn work(&self, id: WorkId) -> AppResult<Option<WorkFull>> {
        self.with(|c| {
            c.query_row(
                "SELECT id, title, authors, summary, rating, word_count, hits, kudos, bookmarks,
                        chapters, language, complete, update_date, url
                 FROM works WHERE id = ?1",
                [id],
                |r| {
                    let authors: String = r.get(2)?;
                    let updated: Option<String> = r.get(12)?;
                    Ok(WorkFull {
                        lite: WorkLite {
                            id: r.get(0)?,
                            title: r.get(1)?,
                            authors,
                            rating: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                            words: r.get::<_, Option<i64>>(5)?.unwrap_or(0).max(0) as u32,
                            hits: r.get::<_, Option<i64>>(6)?.unwrap_or(0).max(0) as u32,
                            kudos: r.get::<_, Option<i64>>(7)?.unwrap_or(0).max(0) as u32,
                            bookmarks: r.get::<_, Option<i64>>(8)?.unwrap_or(0).max(0) as u32,
                            chapters: r.get::<_, Option<String>>(9)?.unwrap_or_default(),
                            language: r.get::<_, Option<String>>(10)?.unwrap_or_default(),
                            complete: r.get::<_, Option<i64>>(11)?.unwrap_or(0) != 0,
                            updated_days: parse_ao3_date(updated.as_deref().unwrap_or("")),
                            updated: updated.unwrap_or_default(),
                        },
                        summary: r.get::<_, Option<String>>(3)?,
                        url: r.get::<_, Option<String>>(13)?
                            .unwrap_or_else(|| format!("https://archiveofourown.org/works/{id}")),
                    })
                },
            )
            .optional()
        })
    }

    /// Every work's id and title (116,433 rows), for offline matching by `build-profile`.
    ///
    /// This exists here rather than in the profile builder because `Corpus` is the mirror's
    /// only owner: a second struct reading the works table is how two ideas of "the title"
    /// start to drift.
    pub fn title_index(&self) -> AppResult<Vec<(WorkId, String)>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT id, title FROM works")?;
            let mut rows = st.query([])?;
            let mut out: Vec<(WorkId, String)> = Vec::new();
            while let Some(r) = rows.next()? {
                out.push((r.get(0)?, r.get(1)?));
            }
            Ok(out)
        })
    }

    pub fn tags_for_work(&self, id: WorkId) -> AppResult<Vec<TagRef>> {
        let rows = self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT t.id, t.name, wt.tag_type
                 FROM work_tags wt JOIN tags t ON t.id = wt.tag_id
                 WHERE wt.work_id = ?1",
            )?;
            let it = stmt.query_map([id], |r| {
                Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })?;
            it.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        Ok(rows
            .into_iter()
            .map(|(id, name, ty)| {
                let kind = classify_tag(&name, &ty);
                TagRef {
                    id,
                    name: display_tag_name(&name),
                    kind: kind.to_string(),
                }
            })
            .collect())
    }

    pub fn works_by_tag(&self, tag: u32, limit: u32, offset: u32) -> AppResult<Vec<WorkFull>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT w.id, w.title, w.authors, w.summary, w.rating, w.word_count, w.hits,
                        w.kudos, w.bookmarks, w.chapters, w.language, w.complete, w.update_date, w.url
                 FROM work_tags wt JOIN works w ON w.id = wt.work_id
                 WHERE wt.tag_id = ?1
                 ORDER BY w.kudos DESC, w.id ASC
                 LIMIT ?2 OFFSET ?3",
            )?;
            let it = stmt.query_map([tag as i64, limit as i64, offset as i64], row_to_work_full)?;
            it.collect::<rusqlite::Result<Vec<_>>>()
        })
    }

    pub fn tag_row(&self, id: u32) -> AppResult<Option<(u32, String)>> {
        self.with(|c| {
            c.query_row("SELECT id, name FROM tags WHERE id = ?1", [id as i64], |r| {
                Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?))
            })
            .optional()
        })
    }

    pub fn tag_by_name(&self, name: &str) -> AppResult<Option<(u32, String)>> {
        self.with(|c| {
            c.query_row(
                "SELECT id, name FROM tags WHERE name = ?1 COLLATE NOCASE",
                [name.trim().to_ascii_lowercase()],
                |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?)),
            )
            .optional()
        })
    }

    pub fn tags_prefix(&self, q: &str, limit: u32) -> AppResult<Vec<(u32, String)>> {
        let q = q.trim().to_ascii_lowercase();
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT id, name FROM tags WHERE name LIKE ?1 || '%' ORDER BY name LIMIT ?2",
            )?;
            let it = stmt.query_map([q, limit.to_string()], |r| {
                Ok((r.get::<_, i64>(0)? as u32, r.get::<_, String>(1)?))
            })?;
            it.collect::<rusqlite::Result<Vec<_>>>()
        })
    }

    /// Works carrying any of `tag_ids`, ranked by how many of them they carry.
    pub fn pool_by_tags(
        &self,
        tag_ids: &[u32],
        exclude: WorkId,
        limit: u32,
    ) -> AppResult<Vec<(WorkId, u32)>> {
        if tag_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = placeholders(tag_ids.len());
        let sql = format!(
            "SELECT work_id, COUNT(*) AS c FROM work_tags
             WHERE tag_id IN ({placeholders}) AND work_id <> ?{n}
             GROUP BY work_id ORDER BY c DESC, work_id ASC LIMIT ?{lim}",
            n = tag_ids.len() + 1,
            lim = tag_ids.len() + 2
        );
        self.with(|c| {
            let mut stmt = c.prepare(&sql)?;
            let mut params: Vec<rusqlite::types::Value> =
                tag_ids.iter().map(|t| rusqlite::types::Value::Integer(*t as i64)).collect();
            params.push(rusqlite::types::Value::Integer(exclude));
            params.push(rusqlite::types::Value::Integer(limit as i64));
            let it = stmt.query_map(rusqlite::params_from_iter(params), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u32))
            })?;
            it.collect::<rusqlite::Result<Vec<_>>>()
        })
    }

    /// Tag co-occurrence neighbours for up to a dozen seed tags, strongest first.
    /// One indexed lookup per tag: a single scan of `cooccurrence_edges` is
    /// minutes on this mirror, so the per-tag index is the only usable shape.
    ///
    /// The graph is stored in ONE direction per pair (for "Slow Burn": 18,937
    /// rows as `tag_a`, 652 as `tag_b`), so querying `tag_a_id` alone silently
    /// loses most of a tag's neighbours. Both directions, always.
    pub fn neighbours(&self, tag_ids: &[u32], per_tag: u32) -> AppResult<Vec<(u32, u32)>> {
        let mut votes: HashMap<u32, u32> = HashMap::new();
        for tag in tag_ids {
            for (b, count) in self.tag_edges(*tag)? {
                *votes.entry(b).or_insert(0) += count;
            }
        }
        let mut out: Vec<(u32, u32)> = votes.into_iter().collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out.truncate((per_tag as usize).max(1) * tag_ids.len().max(1));
        Ok(out)
    }

    /// Stream every co-occurrence edge through `f`, in both directions as stored.
    ///
    /// This exists for `build-tag-graph`, which has to fold 7.75M rows into a per-tag top-N and
    /// must not materialise them: the whole point of the sidecar is that those rows do not fit
    /// in memory alongside the mirror.
    pub fn for_each_edge(&self, mut f: impl FnMut(u32, u32, u32)) -> AppResult<()> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT tag_a_id, tag_b_id, cooccur_count FROM cooccurrence_edges",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let a = r.get::<_, i64>(0)? as u32;
                let b = r.get::<_, i64>(1)? as u32;
                let co = r.get::<_, i64>(2)? as u32;
                f(a, b, co);
            }
            Ok(())
        })
    }

    /// Every stored co-occurrence edge for one tag, in either direction.
    pub fn tag_edges(&self, tag_id: u32) -> AppResult<HashMap<u32, u32>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT other, co FROM (
                     SELECT tag_b_id AS other, cooccur_count AS co
                       FROM cooccurrence_edges WHERE tag_a_id = ?1
                     UNION ALL
                     SELECT tag_a_id AS other, cooccur_count AS co
                       FROM cooccurrence_edges WHERE tag_b_id = ?1
                 )",
            )?;
            let it = stmt.query_map([tag_id as i64], |r| {
                Ok((r.get::<_, i64>(0)? as u32, r.get::<_, i64>(1)? as u32))
            })?;
            let mut out: HashMap<u32, u32> = HashMap::new();
            for row in it {
                let (other, co) = row?;
                // A pair stored in both directions must not be double counted.
                let e = out.entry(other).or_insert(0);
                *e = (*e).max(co);
            }
            Ok(out)
        })
    }

    /// Co-occurrence counts between the head tags, over the WHOLE mirror.
    ///
    /// One sequential pass over `work_tags` in primary-key order: for each work,
    /// take the tags that are in the head and emit every pair. With 34.5 tags a
    /// work and ~3.5 of them in the head, that is ~6 pair increments per work,
    /// so ~700k total for the 2,232-tag head — a few seconds, not the 65M a
    /// full pair space would need.
    ///
    /// Returns `(i, j, count)` with `i < j` as indices into `head`.
    pub fn head_cooccurrence(&self, head: &[u32]) -> AppResult<Vec<(u32, u32, u32)>> {
        let index_of: HashMap<u32, u32> = head
            .iter()
            .enumerate()
            .map(|(i, id)| (*id, i as u32))
            .collect();
        let mut pairs: HashMap<u64, u32> = HashMap::new();
        // `with_dedicated`: this pass runs for minutes. Taking a pooled slot
        // would starve every request behind it — the server hung on /author
        // while the build held one of two connections, and nothing logged a
        // reason. A batch job gets its own connection or it does not run.
        self.with_dedicated(|c| {
            let mut stmt = c.prepare("SELECT work_id, tag_id FROM work_tags ORDER BY work_id")?;
            let mut rows = stmt.query([])?;
            let mut current: Option<i64> = None;
            let mut here: Vec<u32> = Vec::with_capacity(16);
            let flush = |here: &mut Vec<u32>, pairs: &mut HashMap<u64, u32>| {
                if here.len() < 2 {
                    here.clear();
                    return;
                }
                here.sort_unstable();
                here.dedup();
                for x in 0..here.len() {
                    for y in (x + 1)..here.len() {
                        let (i, j) = (here[x], here[y]);
                        *pairs.entry(((i as u64) << 32) | j as u64).or_insert(0) += 1;
                    }
                }
                here.clear();
            };
            while let Some(row) = rows.next()? {
                let work: i64 = row.get(0)?;
                let tag: i64 = row.get(1)?;
                if Some(work) != current {
                    flush(&mut here, &mut pairs);
                    current = Some(work);
                }
                if let Some(i) = index_of.get(&(tag as u32)) {
                    here.push(*i);
                }
            }
            flush(&mut here, &mut pairs);
            Ok::<(), rusqlite::Error>(())
        })?;
        let mut out: Vec<(u32, u32, u32)> = pairs
            .into_iter()
            .map(|(k, v)| ((k >> 32) as u32, (k & 0xffff_ffff) as u32, v))
            .collect();
        out.sort_unstable();
        Ok(out)
    }

    /// The basis the co-occurrence graph was built over: (works, computed_at).
    ///
    /// This is NOT the mirror's work count. The graph covers 20,262 works while
    /// the mirror holds 116,433, so any probability that divides by the mirror
    /// size is wrong by a constant factor — every pair looks like it repels.
    /// The pages print this number next to the statistic.
    pub fn graph_basis(&self) -> AppResult<(u64, String)> {
        self.with(|c| {
            match c.query_row(
                "SELECT total_works, computed_at FROM cooccurrence_graph_meta WHERE id = 1",
                [],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, String>(1)?)),
            ) {
                Ok(v) => Ok(v),
                Err(_) => Ok((0, String::from("unknown"))),
            }
        })
    }

    /// Works co-bookmarked with the seed: readers who bookmarked the seed and
    /// also bookmarked something else.
    pub fn collab_pool(&self, seed: WorkId, limit: u32) -> AppResult<Vec<(WorkId, u32)>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT u2.work_id, COUNT(DISTINCT u2.user_id) AS shared
                 FROM user_work_interactions u1
                 JOIN user_work_interactions u2 ON u2.user_id = u1.user_id
                 WHERE u1.work_id = ?1 AND u1.interaction_type = 'bookmarked'
                   AND u2.interaction_type = 'bookmarked' AND u2.work_id <> ?1
                 GROUP BY u2.work_id ORDER BY shared DESC, u2.work_id ASC LIMIT ?2",
            )?;
            let it = stmt.query_map(rusqlite::params![seed, limit as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u32))
            })?;
            it.collect::<rusqlite::Result<Vec<_>>>()
        })
    }

    /// Tags for many works.
    ///
    /// The ids are sorted before they reach sqlite, and that is not cosmetic. Measured on this
    /// mirror (1.9 GB, `work_tags` 3.99M rows, covering autoindex on `work_id`): 1,200 ids in
    /// random order cost **102 s**, the same 1,200 ids ascending cost **6.7 s**. A pool's ids
    /// arrive in score order, so they are random with respect to the index and every probe is a
    /// fresh page from a file larger than the page cache — the walk is sequential only if the
    /// query asks for the ids in order.
    pub fn tags_for_works(&self, ids: &[WorkId]) -> AppResult<HashMap<WorkId, Vec<TagRef>>> {
        let mut out: HashMap<WorkId, Vec<TagRef>> = HashMap::new();
        let mut ids: Vec<WorkId> = ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        for chunk in ids.chunks(400) {
            let placeholders = placeholders(chunk.len());
            let sql = format!(
                "SELECT wt.work_id, t.id, t.name, wt.tag_type
                 FROM work_tags wt JOIN tags t ON t.id = wt.tag_id
                 WHERE wt.work_id IN ({placeholders})"
            );
            let rows = self.with(|c| {
                let mut stmt = c.prepare(&sql)?;
                let params: Vec<rusqlite::types::Value> =
                    chunk.iter().map(|i| rusqlite::types::Value::Integer(*i)).collect();
                let it = stmt.query_map(rusqlite::params_from_iter(params), |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)? as u32,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })?;
                it.collect::<rusqlite::Result<Vec<_>>>()
            })?;
            for (work_id, tag_id, name, ty) in rows {
                out.entry(work_id).or_default().push(TagRef {
                    id: tag_id,
                    name: display_tag_name(&name),
                    kind: classify_tag(&name, &ty).to_string(),
                });
            }
        }
        Ok(out)
    }

    /// Summaries for a page of works, in one statement. The work page fetches
    /// its own; a list of 50 blurbs must not be 50 round trips.
    pub fn summaries(&self, ids: &[WorkId]) -> AppResult<HashMap<WorkId, Option<String>>> {
        let mut out = HashMap::with_capacity(ids.len());
        // Ascending, for the same measured reason as `tags_for_works`: random primary-key
        // probes on a cold 1.9 GB file cost ~50 ms each.
        let mut ids_sorted: Vec<WorkId> = ids.to_vec();
        ids_sorted.sort_unstable();
        ids_sorted.dedup();
        for chunk in ids_sorted.chunks(400) {
            let placeholders = placeholders(chunk.len());
            let sql = format!("SELECT id, summary FROM works WHERE id IN ({placeholders})");
            let rows = self.with(|c| {
                let mut stmt = c.prepare(&sql)?;
                let params: Vec<rusqlite::types::Value> =
                    chunk.iter().map(|i| rusqlite::types::Value::Integer(*i)).collect();
                let it = stmt.query_map(rusqlite::params_from_iter(params), |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
                })?;
                it.collect::<rusqlite::Result<Vec<_>>>()
            })?;
            for (id, summary) in rows {
                out.insert(id, summary);
            }
        }
        Ok(out)
    }

    /// Number of works carrying a tag. Used for relations on a tag page; the
    /// corpus-wide table in `Index` answers the same question for scoring.
    pub fn tag_support(&self, tag: u32) -> AppResult<u32> {
        self.with(|c| {
            c.query_row(
                "SELECT COUNT(DISTINCT work_id) FROM work_tags WHERE tag_id = ?1",
                [tag as i64],
                |r| r.get::<_, i64>(0).map(|v| v as u32),
            )
        })
    }

    /// Co-occurrence rows for one tag: (other tag, works sharing both).
    /// Uses `idx_cooccurrence_a`, so it never scans the edge table.
    pub fn cooccurrence(&self, tag: u32, limit: u32) -> AppResult<Vec<(u32, u32)>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT other, co FROM (
                     SELECT tag_b_id AS other, cooccur_count AS co
                       FROM cooccurrence_edges WHERE tag_a_id = ?1
                     UNION ALL
                     SELECT tag_a_id AS other, cooccur_count AS co
                       FROM cooccurrence_edges WHERE tag_b_id = ?1
                 ) ORDER BY co DESC LIMIT ?2",
            )?;
            let it = stmt.query_map([tag as i64, limit as i64], |r| {
                Ok((r.get::<_, i64>(0)? as u32, r.get::<_, i64>(1)? as u32))
            })?;
            it.collect::<rusqlite::Result<Vec<_>>>()
        })
    }

    /// Bulk name -> id resolution. `tags.name` is unique, so this is one
    /// indexed lookup per name instead of one connection round-trip per name.
    pub fn tag_ids_by_names(&self, names: &[String]) -> AppResult<HashMap<String, u32>> {
        let mut out: HashMap<String, u32> = HashMap::new();
        for chunk in names.chunks(400) {
            let sql = format!(
                "SELECT id, name FROM tags WHERE name IN ({})",
                placeholders(chunk.len())
            );
            let rows = self.with(|c| {
                let mut stmt = c.prepare(&sql)?;
                let params: Vec<rusqlite::types::Value> = chunk
                    .iter()
                    .map(|n| rusqlite::types::Value::Text(n.clone()))
                    .collect();
                let it = stmt.query_map(rusqlite::params_from_iter(params), |r| {
                    Ok((r.get::<_, String>(1)?, r.get::<_, i64>(0)? as u32))
                })?;
                it.collect::<rusqlite::Result<Vec<_>>>()
            })?;
            for (name, id) in rows {
                out.insert(name.to_ascii_lowercase(), id);
            }
        }
        Ok(out)
    }

    pub fn works_by_ids(&self, ids: &[WorkId]) -> AppResult<Vec<WorkFull>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut out: Vec<WorkFull> = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(400) {
            // Ascending ids, then restore the caller's order below. Same measurement as
            // `tags_for_works`: random primary-key probes on a 1.9 GB file cost ~50 ms each
            // when the page cache is cold; ordered ones are sequential.
            let mut sorted: Vec<WorkId> = chunk.to_vec();
            sorted.sort_unstable();
            let sql = format!(
                "SELECT id, title, authors, summary, rating, word_count, hits, kudos, bookmarks,
                        chapters, language, complete, update_date, url
                 FROM works WHERE id IN ({}) ORDER BY kudos DESC, id",
                placeholders(sorted.len())
            );
            let rows = self.with(|c| {
                let mut stmt = c.prepare(&sql)?;
                let params: Vec<rusqlite::types::Value> =
                    sorted.iter().map(|i| rusqlite::types::Value::Integer(*i)).collect();
                let it = stmt.query_map(rusqlite::params_from_iter(params), row_to_work_full)?;
                it.collect::<rusqlite::Result<Vec<_>>>()
            })?;
            // The ORDER BY kudos in the SQL is not the caller's order; callers rank by their own
            // score, so what must survive is the caller's sequence, not kudos.
            let mut by_id: std::collections::HashMap<WorkId, WorkFull> =
                rows.into_iter().map(|w| (w.lite.id, w)).collect();
            for id in chunk {
                if let Some(w) = by_id.remove(id) {
                    out.push(w);
                }
            }
        }
        Ok(out)
    }
}

fn placeholders(n: usize) -> String {
    (1..=n).map(|i| format!("?{i}")).collect::<Vec<_>>().join(",")
}

fn row_to_work_full(r: &rusqlite::Row<'_>) -> rusqlite::Result<WorkFull> {
    let updated: Option<String> = r.get(12)?;
    let id: i64 = r.get(0)?;
    Ok(WorkFull {
        lite: WorkLite {
            id,
            title: r.get(1)?,
            authors: r.get(2)?,
            rating: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            words: r.get::<_, Option<i64>>(5)?.unwrap_or(0).max(0) as u32,
            hits: r.get::<_, Option<i64>>(6)?.unwrap_or(0).max(0) as u32,
            kudos: r.get::<_, Option<i64>>(7)?.unwrap_or(0).max(0) as u32,
            bookmarks: r.get::<_, Option<i64>>(8)?.unwrap_or(0).max(0) as u32,
            chapters: r.get::<_, Option<String>>(9)?.unwrap_or_default(),
            language: r.get::<_, Option<String>>(10)?.unwrap_or_default(),
            complete: r.get::<_, Option<i64>>(11)?.unwrap_or(0) != 0,
            updated_days: parse_ao3_date(updated.as_deref().unwrap_or("")),
            updated: updated.unwrap_or_default(),
        },
        summary: r.get::<_, Option<String>>(3)?,
        url: r
            .get::<_, Option<String>>(13)?
            .unwrap_or_else(|| format!("https://archiveofourown.org/works/{id}")),
    })
}
