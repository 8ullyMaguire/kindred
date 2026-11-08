//! The home page's shelf, precomputed at build time (ROADMAP R4, SPEC §7.8).
//!
//! A landing page that says "Popular on this mirror" is a sort, not a recommendation: it
//! cannot answer "why is this here". The answer needs numbers the request path must not
//! compute — kudos per hit across the mirror, the longest complete works, the top work of
//! each of the twenty biggest fandoms — so they are computed once by `build-lists` into a
//! JSON sidecar and read at boot. The page then carries a sentence per work, and the
//! sentence carries a number.
//!
//! Nothing here is invented. Each `reason` is a statement about counters that exist in the
//! mirror; where a counter is missing the row is skipped rather than described vaguely.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::corpus::Corpus;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pick {
    pub id: i64,
    /// The sentence printed under the work, with its number in it.
    pub reason: String,
    /// Which shelf it came from, so the page can group and the gate can count.
    pub shelf: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lists {
    pub built_at: String,
    pub mirror: String,
    pub picks: Vec<Pick>,
}

impl Lists {
    /// The twelve picks the landing page shows, taken ROUND-ROBIN across the shelves.
    ///
    /// Sequential order put eight hidden gems in a row and the page read like one list
    /// repeated; a reader should see the shelves mix. Within a shelf the order is the
    /// shelf's own (worst ratio first, longest first), because that order is the claim.
    pub fn show(&self, n: usize) -> Vec<Pick> {
        let mut lanes: Vec<Vec<&Pick>> = Vec::new();
        let mut names: Vec<&str> = Vec::new();
        for p in &self.picks {
            if let Some(i) = names.iter().position(|s| *s == p.shelf.as_str()) {
                lanes[i].push(p);
            } else {
                names.push(p.shelf.as_str());
                lanes.push(vec![p]);
            }
        }
        let mut out = Vec::with_capacity(n);
        let mut round = 0;
        while out.len() < n {
            let mut moved = false;
            for lane in &lanes {
                if let Some(p) = lane.get(round) {
                    out.push((*p).clone());
                    moved = true;
                    if out.len() == n {
                        break;
                    }
                }
            }
            if !moved {
                break;
            }
            round += 1;
        }
        out
    }
}

/// Build every shelf and return them in the order the page prints them.
///
/// Reads the SEARCH SNAPSHOT, not the mirror. The first version read the mirror and was
/// killed after 25 minutes having read 69 MB of 1.9 GB: three `ORDER BY kudos/hits`
/// passes over a table whose rows carry summaries is a full read for every shelf. The
/// snapshot holds the same counters in 505 MB with the columns already narrowed, and it is
/// rebuilt by `build-search` whenever the mirror moves — so it is derived data derived
/// again, which is the cheap direction.
pub fn build(search_db: &Path, per_shelf: usize) -> Result<Lists> {
    let conn = rusqlite::Connection::open_with_flags(
        search_db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .with_context(|| format!("opening {}", search_db.display()))?;
    conn.execute_batch("PRAGMA query_only = ON; PRAGMA busy_timeout = 15000;")
        .context("pragmas")?;

    let mirror: String = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'mirror'",
            [],
            |r| r.get::<_, String>(0),
        )
        .unwrap_or_else(|_| "unknown".into());

    let mut picks: Vec<Pick> = Vec::new();
    let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();

    // (shelf, SQL over the snapshot's columns).
    let shelves: [(&str, &str); 3] = [
        (
            "hidden-gem",
            // Read and not kudosed: the RATIO, with a hits floor so a 12-hit work with one
            // kudos cannot top the list.
            // 50 kudos, not 1: measured, the unfloored ratio was topped by
            // `1 kudos on 937,437 hits` four times over — counters that are broken or
            // mis-parsed, not works nobody loved. A shelf a reader would click needs a
            // work that was read enough to be judged.
            // Bounded on BOTH sides: 100+ kudos (a work judged at all) and hits inside
            // 5,000..500,000. Unbounded, the tail was `55 kudos on 4,734,933 hits` — the
            // mirror's counters for a handful of rows are not credible, and a shelf built
            // on them recommends a data error to a reader.
            "SELECT id, COALESCE(hits,0), COALESCE(kudos,0) FROM works
              WHERE COALESCE(hits,0) BETWEEN 5000 AND 500000
                AND COALESCE(kudos,0) >= 100
              ORDER BY CAST(COALESCE(kudos,0) AS REAL) / COALESCE(hits,0) ASC,
                       COALESCE(hits,0) DESC
              LIMIT ?1",
        ),
        (
            "loved",
            "SELECT id, COALESCE(hits,0), COALESCE(kudos,0) FROM works
              WHERE COALESCE(hits,0) BETWEEN 5000 AND 500000
                AND COALESCE(kudos,0) >= 100
              ORDER BY CAST(COALESCE(kudos,0) AS REAL) / COALESCE(hits,0) DESC
              LIMIT ?1",
        ),
        (
            "longfic",
            "SELECT id, COALESCE(word_count,0), 0 FROM works
              WHERE COALESCE(word_count,0) >= 150000 AND COALESCE(complete,0) = 1
              ORDER BY COALESCE(word_count,0) DESC
              LIMIT ?1",
        ),
    ];

    for (shelf, sql) in shelves {
        let mut st = conn.prepare(sql)?;
        let rows = st
            .query_map([per_shelf as i64], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, a, b) in rows {
            if !seen.insert(id) {
                continue;
            }
            let reason = match shelf {
                "hidden-gem" => format!(
                    "Hidden gem: {} kudos on {} hits",
                    thousands(a.min(b)),
                    thousands(a.max(b))
                ),
                "loved" => format!(
                    "Loved: {} kudos on {} hits",
                    thousands(b.min(a)),
                    thousands(b.max(a))
                ),
                _ => format!("Longfic: {} words, complete", thousands(a)),
            };
            picks.push(Pick {
                id,
                reason,
                shelf: shelf.to_string(),
            });
        }
    }

    // One work per top-20 fandom: the biggest fandoms in the snapshot, each with its
    // most-kudosed work. The snapshot's `tags` table stores the tag name, so the sentence
    // can name the fandom without a second lookup.
    let mut st = conn.prepare(
        "WITH top AS (
             SELECT name, COUNT(*) AS n FROM tags
              WHERE kind IN ('fandom', 'fandoms') GROUP BY name ORDER BY n DESC LIMIT 20
         ),
         ranked AS (
             SELECT t.name AS name, w.id AS id, COALESCE(w.kudos,0) AS k,
                    ROW_NUMBER() OVER (
                        PARTITION BY t.name ORDER BY COALESCE(w.kudos,0) DESC
                    ) AS rn
               FROM tags t JOIN works w ON w.id = t.work_id
              WHERE t.name IN (SELECT name FROM top)
         )
         SELECT id, name, k FROM ranked WHERE rn = 1 ORDER BY k DESC",
    )?;
    let fandom_rows = st
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, name, kudos) in fandom_rows {
        if !seen.insert(id) {
            continue;
        }
        picks.push(Pick {
            id,
            reason: format!(
                "Most-kudosed in {}: {} kudos",
                crate::model::display_tag_name(&name),
                thousands(kudos)
            ),
            shelf: "fandom".to_string(),
        });
    }

    Ok(Lists {
        built_at: now_iso(),
        mirror,
        picks,
    })
}

/// Group digits so a six-figure count is readable in a sentence.
fn thousands(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn now_iso() -> String {
    // Seconds since the epoch, formatted by the same civil conversion the sitemap uses.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs / 86_400;
    let (y, m, d) = crate::model::civil_from_days(days);
    let rem = secs % 86_400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

pub fn default_path() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("KINDRED_LISTS") {
        return std::path::PathBuf::from(p);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    std::path::PathBuf::from(home).join(".cache/kindred-rs/lists.json")
}

/// Read the sidecar. A missing or unreadable file is `None`, never an error: the landing
/// page falls back to the index's own ordering and says so.
pub fn load(path: &Path) -> Option<Lists> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice::<Lists>(&bytes) {
        Ok(l) if l.picks.len() >= 12 => Some(l),
        Ok(l) => {
            tracing::warn!(
                path = %path.display(),
                picks = l.picks.len(),
                "lists sidecar has fewer than 12 picks; falling back to the index order"
            );
            None
        }
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "lists sidecar is unreadable");
            None
        }
    }
}

pub fn write(lists: &Lists, out: &Path) -> Result<()> {
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    let tmp = out.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(lists)?;
    std::fs::write(&tmp, body).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, out).with_context(|| format!("renaming into {}", out.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousands_groups_digits() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    #[test]
    fn a_sidecar_with_fewer_than_twelve_picks_is_not_used() {
        let dir = std::env::temp_dir().join(format!("kindred-lists-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("lists.json");
        let thin = Lists {
            built_at: "2026-01-01T00:00:00Z".into(),
            mirror: "x@1".into(),
            picks: vec![Pick {
                id: 1,
                reason: "r".into(),
                shelf: "loved".into(),
            }],
        };
        write(&thin, &p).unwrap();
        assert!(load(&p).is_none(), "11 picks short of a landing page");
        std::fs::remove_file(&p).ok();
    }
}
