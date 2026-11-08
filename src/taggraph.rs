//! The precomputed tag graph: tag -> works, answered from the search snapshot instead of the
//! 1.9 GB mirror (ROADMAP P2).
//!
//! Measured before this existed: a cold pool build on this host took **217 s** for one seed,
//! because `corpus.pool_by_tags` runs `GROUP BY work_id` over `work_tags` on the mirror, and
//! the mirror has no index that makes that cheap. The same question against the 505 MB search
//! snapshot — `tags(name, kind, work_id)` with `tags_name` on `(name, kind, work_id)` — is an
//! index lookup per tag.
//!
//! The snapshot is not a second copy of the truth: it is built from the mirror by
//! `build-search`, carries the same work ids, and is already the file every search surface
//! answers from. What this module adds is the one query the recommender needed and the search
//! path never asked: "which works carry any of these tags, and how many of them".

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::error::{AppError, AppResult};

#[derive(Debug)]
pub struct TagGraph {
    path: PathBuf,
}

/// A tag's works: `(tag names, exclude work, limit)`.
impl TagGraph {
    pub fn new(path: &Path) -> Result<Self> {
        if !path.is_file() {
            anyhow::bail!("no search snapshot at {}", path.display());
        }
        Ok(TagGraph { path: path.to_path_buf() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Works carrying the most of `names`, excluding `exclude`, best first.
    ///
    /// This is the pool the engine used to build from the mirror. Counts are returned so the
    /// caller can rank by overlap without a second query.
    pub fn works_by_tags(
        &self,
        names: &[String],
        exclude: i64,
        limit: usize,
    ) -> AppResult<Vec<(i64, u32)>> {
        if names.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let conn = rusqlite::Connection::open_with_flags(
            &self.path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|e| AppError::Internal(format!("tag graph: {}", e)))?;
        // The graph is read by at most a handful of request threads, and each query is an
        // index lookup; a connection per call would pay sqlite's open cost on every seed.
        conn.execute_batch("PRAGMA query_only = ON; PRAGMA busy_timeout = 5000; PRAGMA cache_size = -8192;")
            .map_err(|e| AppError::Internal(format!("tag graph pragmas: {}", e)))?;

        let placeholders = std::iter::repeat("?")
            .take(names.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT work_id, COUNT(*) AS c FROM tags
             WHERE name IN ({placeholders}) COLLATE NOCASE AND work_id <> ?
             GROUP BY work_id ORDER BY c DESC, work_id ASC LIMIT ?"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| AppError::Internal(format!("tag graph prepare: {}", e)))?;
        let mut params: Vec<rusqlite::types::Value> = names
            .iter()
            .map(|n| rusqlite::types::Value::Text(n.clone()))
            .collect();
        params.push(rusqlite::types::Value::Integer(exclude));
        params.push(rusqlite::types::Value::Integer(limit as i64));
        let rows = stmt
            .query_map(rusqlite::params_from_iter(params), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u32))
            })
            .map_err(|e| AppError::Internal(format!("tag graph query: {}", e)))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| AppError::Internal(format!("tag graph row: {}", e)))?);
        }
        Ok(out)
    }
}

/// Cheap construction at boot: the connection is opened per call, so a missing snapshot is a
/// startup log line rather than a panic.
pub fn open(path: &Path) -> Option<TagGraph> {
    match TagGraph::new(path) {
        Ok(g) => Some(g),
        Err(e) => {
            tracing::info!(path = %path.display(), why = %e, "no tag graph; pools fall back to the mirror");
            None
        }
    }
}
