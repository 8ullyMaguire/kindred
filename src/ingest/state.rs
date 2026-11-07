//! `ingest.db` — the small bookkeeping database the harvester keeps for itself.
//!
//! Deliberately **not** the state DB. `kindred.db` is opened with `immutable=1`, and
//! that is only sound while nothing writes it; giving the ingest a table there would
//! trade a guarantee the whole read path rests on for the convenience of one file.
//!
//! It is also not the mirror: the mirror's schema belongs to whoever writes the mirror,
//! and progress is this process's business, not the corpus's.

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

pub struct IngestState {
    conn: Connection,
}

#[derive(Debug, Default, Clone)]
pub struct Target {
    pub name: String,
    pub last_page: i64,
    pub last_run: Option<String>,
    pub last_ok: Option<String>,
    pub note: Option<String>,
}

impl IngestState {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("opening ingest state: {}", path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS targets (
                 name TEXT PRIMARY KEY,
                 last_page INTEGER NOT NULL DEFAULT 0,
                 last_run TEXT,
                 last_ok TEXT,
                 note TEXT
             );
             CREATE TABLE IF NOT EXISTS runs (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 target TEXT NOT NULL,
                 started TEXT NOT NULL,
                 finished TEXT,
                 fetched INTEGER NOT NULL DEFAULT 0,
                 inserted INTEGER NOT NULL DEFAULT 0,
                 updated INTEGER NOT NULL DEFAULT 0,
                 failed INTEGER NOT NULL DEFAULT 0,
                 note TEXT
             );",
        )?;
        Ok(Self { conn })
    }

    pub fn target(&self, name: &str) -> Result<Option<Target>> {
        Ok(self
            .conn
            .query_row(
                "SELECT name, last_page, last_run, last_ok, note FROM targets WHERE name = ?1",
                params![name],
                |r| {
                    Ok(Target {
                        name: r.get(0)?,
                        last_page: r.get(1)?,
                        last_run: r.get(2)?,
                        last_ok: r.get(3)?,
                        note: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    /// Record what happened. `note` is where a partial run explains itself; a run that
    /// failed must not look like a run that found nothing.
    pub fn record(
        &self,
        target: &str,
        page: i64,
        ok: bool,
        fetched: i64,
        inserted: i64,
        updated: i64,
        failed: i64,
        note: &str,
    ) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO runs (target, started, finished, fetched, inserted, updated, failed, note)
             VALUES (?1, ?2, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![target, now, fetched, inserted, updated, failed, note],
        )?;
        self.conn.execute(
            "INSERT INTO targets (name, last_page, last_run, last_ok, note)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(name) DO UPDATE SET
                last_page = MAX(targets.last_page, excluded.last_page),
                last_run = excluded.last_run,
                last_ok = CASE WHEN ?6 THEN excluded.last_run ELSE targets.last_ok END,
                note = excluded.note",
            params![target, page, now, now, note, ok as i64],
        )?;
        Ok(())
    }

    pub fn last_runs(&self, limit: i64) -> Result<Vec<(String, String, i64, i64, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT target, finished, fetched, failed, COALESCE(note, '') FROM runs
             ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}
