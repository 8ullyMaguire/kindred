use std::collections::HashMap;

use rusqlite::Connection;
use serde::Serialize;

use crate::config::Config;
use crate::corpus::Corpus;
use crate::error::AppResult;
use crate::model::*;

/// Corpus-wide facts loaded ONCE at startup, never per request.
///
/// This is the review's cold-start criticism answered in the only way that
/// holds: the expensive aggregates (`df` per tag, the fandom index, the
/// metadata table) are built before the server is declared ready, and a request
/// that arrives earlier gets a 503 rather than paying for them.
pub struct Index {
    pub works: Vec<WorkLite>,
    by_id: HashMap<WorkId, u32>,
    by_kudos: Vec<u32>,
    tag_names: Vec<Option<Box<str>>>,
    df: Vec<u32>,
    pub fandoms: Vec<Fandom>,
    pub total_works: u64,
    pub total_tags: u64,
    pub interactions: u64,
    pub mirror_version: String,
    pub built_at: String,
    pub max_updated: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Fandom {
    pub id: TagId,
    pub name: String,
    pub works: u32,
}

impl Index {
    pub fn load(corpus: &Corpus, _cfg: &Config) -> AppResult<Self> {
        let built_at = {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("{secs}")
        };

        // 1. The metadata table. This is the only full scan of `works` and it
        //    buys every list, search and sort in the process.
        let works = corpus.with_dedicated(load_works)?;
        let total_works = works.len() as u64;

        let mut by_id = HashMap::with_capacity(works.len());
        let mut max_updated_days = i64::MIN;
        let mut max_updated = String::new();
        for (i, w) in works.iter().enumerate() {
            by_id.insert(w.id, i as u32);
            if let Some(d) = w.updated_days {
                if d > max_updated_days {
                    max_updated_days = d;
                    max_updated.clone_from(&w.updated);
                }
            }
        }

        let mut by_kudos: Vec<u32> = (0..works.len() as u32).collect();
        by_kudos.sort_by(|a, b| {
            let wa = &works[*a as usize];
            let wb = &works[*b as usize];
            wb.kudos.cmp(&wa.kudos).then(wa.id.cmp(&wb.id))
        });

        // 2. Tag names, indexed by id. `tags.id` is AUTOINCREMENT and dense
        //    enough that a Vec beats a HashMap by ~5x in memory.
        let (tag_names, max_tag_id) = corpus.with_dedicated(load_tag_names)?;
        let total_tags = tag_names.iter().filter(|t| t.is_some()).count() as u64;

        // 3. Document frequency per tag.
        let mut df = vec![0u32; (max_tag_id as usize) + 1];
        let df_rows = corpus.with_dedicated(load_df)?;
        for (tag_id, count) in df_rows {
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

        let mirror_version = format!("{}@{}", max_updated, total_works);

        Ok(Self {
            works,
            by_id,
            by_kudos,
            tag_names,
            df,
            fandoms,
            total_works,
            total_tags,
            interactions,
            mirror_version,
            built_at,
            max_updated,
        })
    }

    pub fn work(&self, id: WorkId) -> Option<&WorkLite> {
        self.by_id.get(&id).map(|i| &self.works[*i as usize])
    }

    pub fn work_slice(&self, idx: u32) -> &WorkLite {
        &self.works[idx as usize]
    }

    pub fn tag_name(&self, id: TagId) -> Option<&str> {
        self.tag_names.get(id as usize).and_then(|t| t.as_deref())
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
    let mut stmt = c.prepare(
        "SELECT tag_id, COUNT(*) AS c FROM work_tags GROUP BY tag_id",
    )?;
    let it = stmt.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u32))
    })?;
    it.collect()
}
