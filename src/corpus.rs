use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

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
}

#[derive(Debug, Serialize)]
pub struct Counts {
    pub works: u64,
    pub tags: u64,
    pub interactions: u64,
    pub cooccurrence_edges: u64,
}

impl Corpus {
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

    pub fn counts(&self) -> AppResult<Counts> {
        self.with(|c| {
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
        })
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
    pub fn neighbours(&self, tag_ids: &[u32], per_tag: u32) -> AppResult<Vec<(u32, u32)>> {
        let mut votes: HashMap<u32, u32> = HashMap::new();
        for tag in tag_ids {
            let rows = self.with(|c| {
                let mut stmt = c.prepare(
                    "SELECT tag_b_id, cooccur_count FROM cooccurrence_edges
                     WHERE tag_a_id = ?1 ORDER BY cooccur_count DESC LIMIT ?2",
                )?;
                let it = stmt.query_map(rusqlite::params![*tag as i64, per_tag as i64], |r| {
                    Ok((r.get::<_, i64>(0)? as u32, r.get::<_, i64>(1)? as u32))
                })?;
                it.collect::<rusqlite::Result<Vec<_>>>()
            })?;
            for (b, count) in rows {
                *votes.entry(b).or_insert(0) += count;
            }
        }
        let mut out: Vec<(u32, u32)> = votes.into_iter().collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        Ok(out)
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

    pub fn tags_for_works(&self, ids: &[WorkId]) -> AppResult<HashMap<WorkId, Vec<TagRef>>> {
        let mut out: HashMap<WorkId, Vec<TagRef>> = HashMap::new();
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
        for chunk in ids.chunks(400) {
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

    /// Works by one byline, kudos-ordered, through `work_authors`.
    ///
    /// The Go page matches `works.authors LIKE '%name%'`, which scans the whole
    /// table — 1.5 GB of summaries — and took 120 s cold here. `work_authors`
    /// has an index on `authors` and one row per (work, author), so this is a
    /// point lookup: the same answer for an exact byline, without the scan.
    pub fn works_by_author(&self, name: &str, limit: u32) -> AppResult<Vec<WorkFull>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT w.id, w.title, w.authors, w.summary, w.rating, w.word_count, w.hits,
                        w.kudos, w.bookmarks, w.chapters, w.language, w.complete, w.update_date, w.url
                 FROM work_authors a JOIN works w ON w.id = a.work_id
                 WHERE a.authors = ?1 COLLATE NOCASE
                 ORDER BY w.kudos DESC, w.id ASC
                 LIMIT ?2",
            )?;
            let it = stmt.query_map([name.trim(), limit.to_string().as_str()], row_to_work_full)?;
            it.collect::<rusqlite::Result<Vec<_>>>()
        })
    }

    pub fn count_works_by_author(&self, name: &str) -> AppResult<u32> {
        self.with(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM work_authors a WHERE a.authors = ?1 COLLATE NOCASE",
                [name.trim()],
                |r| r.get::<_, i64>(0).map(|v| v as u32),
            )
        })
    }

    /// Authors who share works with `name`, counted by shared works.
    ///
    /// It is co-authorship, not co-bookmarking: the mirror has `work_authors`
    /// with an index on `authors`, so this is one indexed lookup, while a
    /// bookmarker-based similarity would need the interaction table twice.
    pub fn similar_authors(&self, name: &str, limit: u32) -> AppResult<Vec<(String, i64)>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT a2.authors, COUNT(DISTINCT a2.work_id) AS shared
                 FROM work_authors a1
                 JOIN work_authors a2 ON a2.work_id = a1.work_id
                 WHERE a1.authors = ?1 AND a2.authors <> ?1
                 GROUP BY a2.authors
                 ORDER BY shared DESC, a2.authors
                 LIMIT ?2",
            )?;
            let it = stmt.query_map([name, limit.to_string().as_str()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?;
            it.collect::<rusqlite::Result<Vec<_>>>()
        })
    }

    /// Co-occurrence rows for one tag: (other tag, works sharing both).
    /// Uses `idx_cooccurrence_a`, so it never scans the edge table.
    pub fn cooccurrence(&self, tag: u32, limit: u32) -> AppResult<Vec<(u32, u32)>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT tag_b_id, cooccur_count FROM cooccurrence_edges
                 WHERE tag_a_id = ?1 ORDER BY cooccur_count DESC LIMIT ?2",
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
            let sql = format!(
                "SELECT id, title, authors, summary, rating, word_count, hits, kudos, bookmarks,
                        chapters, language, complete, update_date, url
                 FROM works WHERE id IN ({}) ORDER BY kudos DESC, id",
                placeholders(chunk.len())
            );
            let rows = self.with(|c| {
                let mut stmt = c.prepare(&sql)?;
                let params: Vec<rusqlite::types::Value> =
                    chunk.iter().map(|i| rusqlite::types::Value::Integer(*i)).collect();
                let it = stmt.query_map(rusqlite::params_from_iter(params), row_to_work_full)?;
                it.collect::<rusqlite::Result<Vec<_>>>()
            })?;
            out.extend(rows);
        }
        Ok(out)
    }
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '%' | '_' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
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
