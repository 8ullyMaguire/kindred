//! The precomputed tag graph: tag -> works (from the search snapshot) and tag -> neighbours
//! (from `cooccurrence_edges`), so a cold pool build never reads 7.75M cold rows (ROADMAP P2).
//!
//! Measured on this host, before any of this existed:
//!
//! | step | cost |
//! | --- | --- |
//! | `corpus.neighbours(12 tags)`, edges cold | 26 s (2.2 s per tag; 56,300 edges for one tag) |
//! | the same edges, warm | 0.12 s — the cost is page cache, not compute |
//! | `corpus.tags_for_works(1200 ids)` in pool order | 102 s |
//! | the same 1,200 ids ascending | 6.7 s |
//! | `pool_by_tags` (12 tags, `GROUP BY`) | 2.9 s |
//!
//! Two lessons are in those numbers and both are in the code below. Sorting fixed the second
//! (see `Corpus::tags_for_works`). The first cannot be fixed by sorting: 7.75M edge rows do not
//! fit in a page cache that also has to hold a 1.9 GB mirror, so every cold start pays the same
//! 26 s again. The fix is to compute the interesting part once and keep it small.
//!
//! "Interesting" is decided by the caller's own cut: the engine asks for the top
//! `per_tag × tags` neighbours, which for a 12-tag seed is 300. Keeping each tag's top 64 by
//! co-occurrence gives 768 candidates for those 300 slots, and a tag ranked below 64 for its
//! own co-occurrence almost never places in a 300-way race. That is a *documented* truncation,
//! not a silent one: `build-tag-graph` writes `top` into the header, and a tag missing from the
//! file returns `None` so the caller falls back to the mirror instead of seeing "no neighbours".

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::error::{AppError, AppResult};

const MAGIC: &[u8; 8] = b"KTAGGRPH";
const VERSION: u32 = 1;

#[derive(Debug, Default)]
pub struct TagGraph {
    /// the search snapshot, for "which works carry these tags"
    snapshot: Option<PathBuf>,
    /// top-`top` neighbours per tag, by co-occurrence, both directions merged
    neighbours: HashMap<u32, Vec<(u32, u32)>>,
    top: u32,
}

impl TagGraph {
    /// A graph over the search snapshot with no neighbour sidecar: `works_by_tags` works,
    /// `neighbours` returns `None` for every tag and the engine falls back to the mirror.
    pub fn over_snapshot(path: &Path) -> Result<Self> {
        if !path.is_file() {
            anyhow::bail!("no search snapshot at {}", path.display());
        }
        Ok(TagGraph {
            snapshot: Some(path.to_path_buf()),
            ..Default::default()
        })
    }

    /// Attach a neighbour sidecar built by `build-tag-graph`.
    pub fn with_neighbours(mut self, path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("no neighbour graph at {}", path.display()))?;
        self.load_neighbours(&bytes)?;
        Ok(self)
    }

    fn load_neighbours(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.len() < 20 || &bytes[0..8] != MAGIC {
            anyhow::bail!("not a tag graph file");
        }
        let version = u32::from_le_bytes(bytes[8..12].try_into()?);
        if version != VERSION {
            anyhow::bail!("tag graph version {version}, this build writes {VERSION}");
        }
        self.top = u32::from_le_bytes(bytes[12..16].try_into()?);
        let tags = u32::from_le_bytes(bytes[16..20].try_into()?) as usize;
        let mut at = 20usize;
        let mut neighbours: HashMap<u32, Vec<(u32, u32)>> = HashMap::with_capacity(tags);
        for _ in 0..tags {
            if at + 8 > bytes.len() {
                anyhow::bail!("tag graph truncated");
            }
            let tag = u32::from_le_bytes(bytes[at..at + 4].try_into()?);
            let n = u32::from_le_bytes(bytes[at + 4..at + 8].try_into()?) as usize;
            at += 8;
            if at + n * 8 > bytes.len() {
                anyhow::bail!("tag graph truncated");
            }
            let mut list = Vec::with_capacity(n);
            for i in 0..n {
                let off = at + i * 8;
                list.push((
                    u32::from_le_bytes(bytes[off..off + 4].try_into()?),
                    u32::from_le_bytes(bytes[off + 4..off + 8].try_into()?),
                ));
            }
            at += n * 8;
            neighbours.insert(tag, list);
        }
        self.neighbours = neighbours;
        Ok(())
    }

    pub fn tags(&self) -> usize {
        self.neighbours.len()
    }

    pub fn top(&self) -> u32 {
        self.top
    }

    /// The kept neighbours of `tag`, best first. `None` means this tag was not in the graph —
    /// the caller must fall back to the mirror rather than read that as "no neighbours", which
    /// would quietly change what the recommender sees.
    pub fn neighbours(&self, tag: u32) -> Option<&[(u32, u32)]> {
        self.neighbours.get(&tag).map(Vec::as_slice)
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
        let Some(path) = self.snapshot.as_ref() else {
            return Err(AppError::Internal("tag graph has no snapshot".into()));
        };
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|e| AppError::Internal(format!("tag graph: {}", e)))?;
        conn.execute_batch(
            "PRAGMA query_only = ON; PRAGMA busy_timeout = 5000; PRAGMA cache_size = -8192;",
        )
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

/// Boot: a missing snapshot or sidecar is a log line, not a panic — the engine falls back.
pub fn open(snapshot: &Path, neighbours: &Path) -> Option<TagGraph> {
    let graph = match TagGraph::over_snapshot(snapshot) {
        Ok(g) => g,
        Err(e) => {
            tracing::info!(path = %snapshot.display(), why = %e, "no tag graph; pools read the mirror");
            return None;
        }
    };
    match graph.with_neighbours(neighbours) {
        Ok(g) => {
            tracing::info!(tags = g.tags(), top = g.top(), "tag graph loaded");
            Some(g)
        }
        Err(e) => {
            tracing::info!(path = %neighbours.display(), why = %e,
                "no neighbour graph; neighbours fall back to the mirror");
            TagGraph::over_snapshot(snapshot).ok()
        }
    }
}

/// Build the neighbour sidecar from `cooccurrence_edges`.
///
/// One pass, both directions merged into an undirected count, then the top `top` per tag.
/// Tags with a document frequency below `min_df` are skipped: they are asked about rarely and
/// keeping them would multiply the file size for candidates that never place.
pub fn build_from_corpus(
    corpus: &crate::corpus::Corpus,
    index: &crate::index::Index,
    top: u32,
    min_df: u32,
) -> Result<TagGraph> {
    let mut edges: HashMap<u32, HashMap<u32, u32>> = HashMap::new();
    corpus.for_each_edge(|a, b, co| {
        if index.df(a) < min_df || index.df(b) < min_df {
            return;
        }
        *edges.entry(a).or_default().entry(b).or_insert(0u32) += co;
        *edges.entry(b).or_default().entry(a).or_insert(0u32) += co;
    })?;

    let mut neighbours: HashMap<u32, Vec<(u32, u32)>> = HashMap::with_capacity(edges.len());
    for (tag, others) in edges {
        let mut list: Vec<(u32, u32)> = others.into_iter().collect();
        list.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
        list.truncate(top as usize);
        neighbours.insert(tag, list);
    }
    Ok(TagGraph {
        snapshot: None,
        neighbours,
        top,
    })
}

impl TagGraph {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + self.neighbours.len() * 64);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.top.to_le_bytes());
        out.extend_from_slice(&(self.neighbours.len() as u32).to_le_bytes());
        let mut tags: Vec<u32> = self.neighbours.keys().copied().collect();
        tags.sort_unstable();
        for tag in tags {
            let list = &self.neighbours[&tag];
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&(list.len() as u32).to_le_bytes());
            for (other, co) in list {
                out.extend_from_slice(&other.to_le_bytes());
                out.extend_from_slice(&co.to_le_bytes());
            }
        }
        out
    }
}
