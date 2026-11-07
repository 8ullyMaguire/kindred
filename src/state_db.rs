use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::error::{AppError, AppResult};

/// A READ-ONLY view of the Go build's state database (`STATE=/var/lib/kindred`).
///
/// The port never writes it. Arena votes, eval runs and tag families live there
/// and the Go service still owns the writing side, so opening it read-only means
/// two processes can look at the same file without a lock fight — and it means a
/// half-ported vote path cannot corrupt the ratings the Go arena computed.
pub struct StateDb {
    path: PathBuf,
    conn: Mutex<Connection>,
    /// How the file is actually being read: `readonly` through a normal lock, or
    /// `immutable` because no writer can be trusted to leave a `-shm` behind.
    /// Reported by `/api/v1/health` so the mode is a visible fact, not a comment.
    mode: &'static str,
}

impl StateDb {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        // Two ways in, and the order is the point.
        //
        // A plain read-only open still needs to CREATE `-shm` when the database
        // is in WAL mode and no shared-memory file exists — which is exactly the
        // state left behind when the last writer shuts down cleanly. That is a
        // write to the directory, so a reader without write access fails with
        // "unable to open database file (14)" even though the file is readable.
        // (This is how the arena pages 500'd the moment the Go writer stopped.)
        //
        // `immutable=1` says "no process can change this file", which is true now
        // that the writer is archived: no locks, no `-shm`, no recovery. We try
        // the normal open first so that restoring the Go service (see
        // archive/kindred-go-2026-11-07/RESTORE.md) keeps working unchanged.
        match Self::open_with(path, false) {
            Ok(db) => Ok(db),
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "read-only open failed (no -shm, directory not writable); \
                     retrying immutable, which is only sound while no writer runs"
                );
                Self::open_with(path, true)
            }
        }
    }

    fn open_with(path: &Path, immutable: bool) -> anyhow::Result<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI;
        let uri = if immutable {
            format!("file:{}?mode=ro&immutable=1", path.display())
        } else {
            format!("file:{}?mode=ro", path.display())
        };
        let conn = Connection::open_with_flags(&uri, flags)
            .map_err(|e| anyhow::anyhow!("opening {} read-only: {e}", path.display()))?;
        // Force a real read: `open` alone does not touch the file, so a broken
        // WAL/shm situation would only surface on the first page request.
        conn.query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
        conn.execute_batch("PRAGMA query_only = ON; PRAGMA busy_timeout = 5000;")?;
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
            mode: if immutable { "immutable" } else { "readonly" },
        })
    }

    pub fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> AppResult<T> {
        let guard = match self.conn.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        f(&guard).map_err(AppError::Db)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn has_table(&self, name: &str) -> bool {
        self.with(|c| {
            c.query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [name],
                |_| Ok(true),
            )
            .optional()
            .map(|o| o.unwrap_or(false))
        })
        .unwrap_or(false)
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RatingRow {
    pub work_id: i64,
    pub mu: f64,
    pub phi: f64,
    pub comparisons: i64,
    pub wins: i64,
    pub losses: i64,
    pub draws: i64,
}

impl StateDb {
    /// `immutable` means no writer process is expected: the port is serving a
    /// file it has told SQLite cannot change. Anything that starts writing to the
    /// state DB again must make the next process take the `readonly` path.
    pub fn mode(&self) -> &'static str {
        self.mode
    }

    /// The leaderboard. `mu` is the skill estimate and `phi` its uncertainty, so
    /// the list is ordered by the conservative bound `mu - phi`, not by `mu`:
    /// sorting on `mu` alone puts a work with three lucky votes above one with
    /// three hundred.
    pub fn leaderboard(&self, limit: u32) -> AppResult<Vec<RatingRow>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT work_id, mu, phi, comparisons, wins, losses, draws
                 FROM arena_ratings WHERE comparisons > 0
                 ORDER BY (mu - phi) DESC, comparisons DESC
                 LIMIT ?1",
            )?;
            let it = stmt.query_map([limit as i64], |r| {
                Ok(RatingRow {
                    work_id: r.get(0)?,
                    mu: r.get(1)?,
                    phi: r.get(2)?,
                    comparisons: r.get::<_, i64>(3)?,
                    wins: r.get::<_, i64>(4)?,
                    losses: r.get::<_, i64>(5)?,
                    draws: r.get::<_, i64>(6)?,
                })
            })?;
            it.collect()
        })
    }

    pub fn rating(&self, work_id: i64) -> AppResult<Option<RatingRow>> {
        self.with(|c| {
            c.query_row(
                "SELECT work_id, mu, phi, comparisons, wins, losses, draws
                 FROM arena_ratings WHERE work_id = ?1",
                [work_id],
                |r| {
                    Ok(RatingRow {
                        work_id: r.get(0)?,
                        mu: r.get(1)?,
                        phi: r.get(2)?,
                        comparisons: r.get::<_, i64>(3)?,
                        wins: r.get::<_, i64>(4)?,
                        losses: r.get::<_, i64>(5)?,
                        draws: r.get::<_, i64>(6)?,
                    })
                },
            )
            .optional()
        })
    }

    pub fn rating_history(&self, work_id: i64, limit: u32) -> AppResult<Vec<(String, f64, f64, i64)>> {
        self.with(|c| {
            // WITHOUT ROWID, keyed (work_id, period): there is no `id` column
            // and no `comparisons` column, so the history is ordered by period.
            let mut stmt = c.prepare(
                "SELECT at, mu, phi, period FROM arena_rating_history
                 WHERE work_id = ?1 ORDER BY period DESC LIMIT ?2",
            )?;
            let it = stmt.query_map([work_id, limit as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)?))
            })?;
            it.collect()
        })
    }

    pub fn arena_totals(&self) -> AppResult<(i64, i64, i64)> {
        self.with(|c| {
            let rated: i64 = c.query_row(
                "SELECT COUNT(*) FROM arena_ratings WHERE comparisons > 0",
                [],
                |r| r.get(0),
            )?;
            let comparisons: i64 =
                c.query_row("SELECT COUNT(*) FROM arena_comparisons", [], |r| r.get(0))?;
            let judged: i64 = c.query_row(
                "SELECT COUNT(*) FROM arena_comparisons WHERE choice IS NOT NULL AND choice <> ''",
                [],
                |r| r.get(0),
            )?;
            Ok((rated, comparisons, judged))
        })
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct EvalRun {
    pub id: i64,
    pub ran_at: String,
    pub k: i64,
    pub readers: i64,
    pub held_out: i64,
    pub hits: i64,
    pub recall_at_k: f64,
    pub ndcg_at_k: f64,
    pub coverage: f64,
    pub mode: String,
    pub degraded: String,
    pub pool_depth: i64,
    pub pool_recall: f64,
    pub tag_overlap: f64,
    pub distinct_fandoms: f64,
    pub tune: String,
}

impl StateDb {
    pub fn eval_runs(&self, limit: u32) -> AppResult<Vec<EvalRun>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT id, ran_at, k, readers, held_out, hits, recall_at_k, ndcg_at_k,
                        coverage, mode, degraded, pool_depth, pool_recall, tag_overlap,
                        distinct_fandoms, tune
                 FROM eval_runs ORDER BY id DESC LIMIT ?1",
            )?;
            let it = stmt.query_map([limit as i64], |r| {
                Ok(EvalRun {
                    id: r.get(0)?,
                    ran_at: r.get(1)?,
                    k: r.get(2)?,
                    readers: r.get(3)?,
                    held_out: r.get(4)?,
                    hits: r.get(5)?,
                    recall_at_k: r.get(6)?,
                    ndcg_at_k: r.get(7)?,
                    coverage: r.get(8)?,
                    mode: r.get(9)?,
                    degraded: r.get(10)?,
                    pool_depth: r.get(11)?,
                    pool_recall: r.get(12)?,
                    tag_overlap: r.get(13)?,
                    distinct_fandoms: r.get(14)?,
                    tune: r.get(15)?,
                })
            })?;
            it.collect()
        })
    }

    pub fn eval_slices(&self, run_id: i64) -> AppResult<Vec<(String, String, i64, i64)>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT axis, name, n, hits FROM eval_slices WHERE run_id = ?1
                 ORDER BY axis, (CAST(hits AS REAL) / MAX(n, 1)) DESC, n DESC",
            )?;
            let it = stmt.query_map([run_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
            })?;
            it.collect()
        })
    }

    pub fn eval_position_summary(&self, run_id: i64) -> AppResult<Vec<(i64, i64)>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT position, COUNT(*) FROM eval_positions WHERE run_id = ?1
                 GROUP BY position ORDER BY position",
            )?;
            let it = stmt.query_map([run_id], |r| Ok((r.get(0)?, r.get::<_, i64>(1)?)))?;
            it.collect()
        })
    }

    pub fn embed_runs(&self, limit: u32) -> AppResult<Vec<(i64, i64, i64, f64, String)>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT id, rows, dim, mean_norm, built_at FROM embed_runs
                 ORDER BY id DESC LIMIT ?1",
            )?;
            let it = stmt.query_map([limit as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            it.collect()
        })
    }

    pub fn build_log(&self, limit: u32) -> AppResult<Vec<(String, String, String)>> {
        self.with(|c| {
            // `SELECT *` because the Go build owns this table's shape; reading
            // every column as a Value keeps a new INTEGER column from turning
            // the page into a 500 (which is exactly what a String read did).
            let mut stmt = c.prepare("SELECT * FROM build_log ORDER BY rowid DESC LIMIT ?1")?;
            let cols: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
            let it = stmt.query_map([limit as i64], |r| {
                let mut when = String::new();
                let mut step = String::new();
                let mut detail = String::new();
                for (i, name) in cols.iter().enumerate() {
                    let raw: rusqlite::types::Value = r.get(i)?;
                    let v = match raw {
                        rusqlite::types::Value::Null => String::new(),
                        rusqlite::types::Value::Integer(n) => n.to_string(),
                        rusqlite::types::Value::Real(f) => format!("{f:.3}"),
                        rusqlite::types::Value::Text(t) => t,
                        rusqlite::types::Value::Blob(_) => "<blob>".into(),
                    };
                    match name.as_str() {
                        "at" | "ran_at" | "built_at" | "ts" => when = v,
                        "step" | "kind" | "name" => step = v,
                        _ => {
                            if !v.is_empty() {
                                if !detail.is_empty() {
                                    detail.push(' ');
                                }
                                detail.push_str(&v);
                            }
                        }
                    }
                }
                Ok((when, step, detail))
            })?;
            it.collect()
        })
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TagFamily {
    pub id: i64,
    pub label: String,
    pub size: i64,
}

impl StateDb {
    pub fn tag_families(&self, limit: u32) -> AppResult<Vec<TagFamily>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT id, label, size FROM tag_family ORDER BY size DESC, label LIMIT ?1",
            )?;
            let it = stmt.query_map([limit as i64], |r| {
                Ok(TagFamily { id: r.get(0)?, label: r.get(1)?, size: r.get(2)? })
            })?;
            it.collect()
        })
    }

    pub fn tag_family(&self, id: i64) -> AppResult<Option<TagFamily>> {
        self.with(|c| {
            c.query_row(
                "SELECT id, label, size FROM tag_family WHERE id = ?1",
                [id],
                |r| Ok(TagFamily { id: r.get(0)?, label: r.get(1)?, size: r.get(2)? }),
            )
            .optional()
        })
    }

    pub fn tag_family_members(&self, family: i64, limit: u32) -> AppResult<Vec<(i64, f64)>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT tag_id, dist FROM tag_family_member WHERE family = ?1
                 ORDER BY dist DESC LIMIT ?2",
            )?;
            let it = stmt.query_map([family, limit as i64], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            it.collect()
        })
    }
}
