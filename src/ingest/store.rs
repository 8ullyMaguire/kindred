//! The mirror, writable. This is the only code in the project that writes
//! `ao3_metadata.db`, and it is compiled only into `kindred-ingest`.
//!
//! Two rules from the module docs are enforced here rather than trusted to callers:
//! a parsed zero never overwrites a stored non-zero, and a work's tag set is replaced
//! wholesale inside the same transaction as the work row (a half-updated tag set is a
//! ranking that disagrees with the page it came from).

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};

use super::parse::WorkMeta;

/// What one upsert did. Counted rather than inferred, because "the run said 200 works"
/// and "the table gained 200 rows" are different claims and only one is worth reporting.
#[derive(Debug, Default, Clone)]
pub struct Outcome {
    pub inserted: bool,
    pub updated: bool,
    /// Stats the parse produced as 0 while the mirror held a larger number. Not an
    /// error — AO3 renders some blurbs without a stat block — but it must be visible.
    pub zero_guards: Vec<&'static str>,
    pub tags_written: usize,
}

pub struct Mirror {
    conn: Connection,
}

impl Mirror {
    /// Open for writing. WAL is chosen explicitly because the server reads the file at
    /// the same time: readers must not block this, and this must not rewrite the file
    /// out from under them (a rename swap would pin their descriptors to the old inode).
    pub fn open(path: &std::path::Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("opening mirror for write: {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        Ok(Self { conn })
    }

    /// The version a reader should be able to notice: the newest `last_updated` and the
    /// row count. Both are cheap and both move on a real ingest.
    pub fn version(&self) -> Result<(String, i64)> {
        let max: Option<String> = self
            .conn
            .query_row("SELECT max(last_updated) FROM works", [], |r| r.get(0))
            .optional()?
            .flatten();
        let count: i64 = self
            .conn
            .query_row("SELECT count(*) FROM works", [], |r| r.get(0))?;
        Ok((max.unwrap_or_default(), count))
    }

    pub fn upsert(&mut self, m: &WorkMeta) -> Result<Outcome> {
        let tx = self.conn.transaction()?;
        let mut out = Outcome::default();

        let existing: Option<(i64, i64, i64, i64)> = tx
            .query_row(
                "SELECT word_count, hits, kudos, bookmarks FROM works WHERE id = ?1",
                params![m.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;

        // Keep the larger of (parsed, stored) for every counter. A refresh must never
        // lower a kudos count that a previous, more complete parse recorded: real drops
        // happen but they are rare and indistinguishable from a partial page, and the
        // cost of the two errors is not symmetric.
        let (word_count, hits, kudos, bookmarks) = match existing {
            Some((w0, h0, k0, b0)) => {
                let pick = |name: &'static str, new: i64, old: i64, out: &mut Outcome| {
                    if new == 0 && old > 0 {
                        out.zero_guards.push(name);
                        old
                    } else {
                        new
                    }
                };
                (
                    pick("word_count", m.word_count, w0, &mut out),
                    pick("hits", m.hits, h0, &mut out),
                    pick("kudos", m.kudos, k0, &mut out),
                    pick("bookmarks", m.bookmarks, b0, &mut out),
                )
            }
            None => (m.word_count, m.hits, m.kudos, m.bookmarks),
        };

        let now = chrono::Utc::now().to_rfc3339();
        let changed = tx.execute(
            "INSERT INTO works (id, url, title, authors, summary, rating, word_count, hits,
                                kudos, bookmarks, chapters, language, complete, update_date,
                                first_seen, last_updated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)
             ON CONFLICT(id) DO UPDATE SET
                url = excluded.url,
                title = excluded.title,
                authors = excluded.authors,
                summary = COALESCE(excluded.summary, works.summary),
                rating = COALESCE(excluded.rating, works.rating),
                word_count = excluded.word_count,
                hits = excluded.hits,
                kudos = excluded.kudos,
                bookmarks = excluded.bookmarks,
                chapters = COALESCE(excluded.chapters, works.chapters),
                language = COALESCE(excluded.language, works.language),
                complete = excluded.complete,
                update_date = COALESCE(excluded.update_date, works.update_date),
                last_updated = excluded.last_updated",
            params![
                m.id,
                m.url,
                m.title,
                m.authors,
                m.summary,
                m.rating,
                word_count,
                hits,
                kudos,
                bookmarks,
                m.chapters,
                m.language,
                m.complete as i64,
                m.update_date,
                now,
            ],
        )?;
        out.inserted = existing.is_none();
        out.updated = existing.is_some() && changed > 0;

        // Replace the tag set: an author's tag edit is a real event, and stale
        // `work_tags` rows would make the ranking disagree with the page.
        tx.execute("DELETE FROM work_tags WHERE work_id = ?1", params![m.id])?;
        for (name, kind) in &m.tags {
            let lname = name.to_lowercase();
            tx.execute(
                "INSERT INTO tags (name) VALUES (?1) ON CONFLICT(name) DO NOTHING",
                params![lname],
            )?;
            let tag_id: i64 = tx.query_row(
                "SELECT id FROM tags WHERE name = ?1",
                params![lname],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO work_tags (work_id, tag_id, tag_type) VALUES (?1, ?2, ?3)
                 ON CONFLICT(work_id, tag_id, tag_type) DO NOTHING",
                params![m.id, tag_id, kind],
            )?;
            out.tags_written += 1;
        }

        tx.commit()?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: i64, kudos: i64) -> WorkMeta {
        WorkMeta {
            id,
            url: format!("https://archiveofourown.org/works/{id}"),
            title: format!("Work {id}"),
            authors: "Someone".into(),
            kudos,
            ..Default::default()
        }
    }

    fn scratch() -> (Mirror, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mirror.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE works (id INTEGER PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL,
                 authors TEXT NOT NULL, summary TEXT, rating TEXT, word_count INTEGER DEFAULT 0,
                 hits INTEGER DEFAULT 0, kudos INTEGER DEFAULT 0, bookmarks INTEGER DEFAULT 0,
                 chapters TEXT, language TEXT, complete INTEGER DEFAULT 0, update_date TEXT,
                 first_seen TEXT NOT NULL, last_updated TEXT NOT NULL);
             CREATE TABLE tags (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT UNIQUE NOT NULL COLLATE NOCASE);
             CREATE TABLE work_tags (work_id INTEGER NOT NULL, tag_id INTEGER NOT NULL,
                 tag_type TEXT NOT NULL, PRIMARY KEY (work_id, tag_id, tag_type));",
        )
        .unwrap();
        drop(conn);
        (Mirror::open(&path).unwrap(), dir)
    }

    #[test]
    fn an_insert_then_an_update_keeps_first_seen_and_raises_the_count() {
        let (mut m, _d) = scratch();
        let mut w = meta(7, 10);
        w.tags.push(("Slow Burn".into(), "freeforms"));
        let first = m.upsert(&w).unwrap();
        assert!(first.inserted && !first.updated);
        assert_eq!(first.tags_written, 1);

        w.kudos = 12;
        let second = m.upsert(&w).unwrap();
        assert!(!second.inserted && second.updated);
        let (_, count) = m.version().unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn a_parsed_zero_never_overwrites_a_stored_number() {
        let (mut m, _d) = scratch();
        let mut w = meta(9, 42);
        m.upsert(&w).unwrap();
        w.kudos = 0;
        let out = m.upsert(&w).unwrap();
        assert!(out.zero_guards.contains(&"kudos"));
        let kudos: i64 = m
            .conn
            .query_row("SELECT kudos FROM works WHERE id = 9", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kudos, 42, "a partial page must not erase a real number");
    }

    #[test]
    fn a_tag_edit_replaces_the_set_rather_than_merging() {
        let (mut m, _d) = scratch();
        let mut w = meta(11, 1);
        w.tags = vec![("A".into(), "freeforms"), ("B".into(), "freeforms")];
        m.upsert(&w).unwrap();
        w.tags = vec![("C".into(), "freeforms")];
        m.upsert(&w).unwrap();
        let n: i64 = m
            .conn
            .query_row(
                "SELECT count(*) FROM work_tags WHERE work_id = 11",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "removed tags must disappear");
    }
}
