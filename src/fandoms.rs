//! Rolling freeform-tag edges up to a FANDOM-level verdict (ROADMAP A7).
//!
//! `/neighbours?tag=<fandom>&mode=repel` already works, because fandom is a tag type and W1
//! restricts opposition to within one type. What that answers is "which fandoms co-occur less
//! often than chance with this one", which is a statement about a corpus, not about taste: two
//! huge fandoms can co-occur never simply because nobody writes crossovers between them.
//!
//! This module answers the other question — do the READERS of two fandoms want the same kind
//! of story — by rolling the freeform-tag layer up to the fandom: each fandom is a vector over
//! the freeform vocabulary of the works in it, weighted by tf-idf, and two fandoms are alike
//! when the cosine between those vectors is high. Freeform tags are where taste actually
//! lives ("angst with a happy ending", "slow burn", "fix-it"), so a fandom pair with a high
//! cosine wants the same things even where they never co-occur.
//!
//! The vector work is 2,716 fandoms x ~1,500 head freeforms, which is why it is a build
//! subcommand into a sidecar and not a request: the page reads the JSON, and the mirror is
//! never in the request path.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// One verdict row: the other fandom and the cosine that ranks it.
pub type Pair = (String, f64);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fandom {
    /// Works in this fandom that carry at least one head freeform.
    pub works: u32,
    /// Highest cosine, i.e. wants the same things.
    pub alike: Vec<Pair>,
    /// Lowest non-zero cosine, i.e. shares the vocabulary and uses it for something else.
    pub apart: Vec<Pair>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edges {
    pub built_at: String,
    pub mirror: String,
    /// Head freeforms used as the vector space, so the page can say what it measured.
    pub features: usize,
    /// Works that carry a fandom tag at all. Measured on this mirror: 3,706 of 116,433 — the
    /// fandom-level verdict can only speak about those, and the page has to say so rather than
    /// implying it covers the corpus.
    pub tagged_works: usize,
    /// Fandoms with at least `MIN_WORKS` works, keyed by name.
    pub fandoms: BTreeMap<String, Fandom>,
}

/// A fandom with fewer works than this cannot support a verdict: its vector is three tags and
/// a cosine between two such vectors is noise dressed as a number. Measured on this mirror:
/// 50 leaves 9 fandoms (of 2,716), 25 leaves 97, 10 leaves 221. 25 is the floor that keeps the
/// number worth printing while still being a number rather than an accident.
pub const MIN_WORKS: u32 = 25;
/// A freeform must appear in this many works to be a dimension. The population here is not the
/// corpus but the 3,706 works that carry a fandom tag, so the ceiling is low by necessity:
/// at 100 this mirror has 33 dimensions, at 25 it has a few hundred.
pub const MIN_TAG_WORKS: u32 = 25;
const NEIGHBOURS: usize = 8;

/// Where `build-fandom-edges` writes and the server reads by default.
pub fn default_path() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    std::path::PathBuf::from(home).join(".cache/kindred-rs/fandom-edges.json")
}

impl Edges {
    /// The verdict in words, so the page does not have to invent a threshold per surface.
    pub fn verdict(cosine: f64) -> &'static str {
        if cosine >= 0.55 {
            "the same appetite"
        } else if cosine >= 0.40 {
            "a shared shelf"
        } else if cosine >= 0.20 {
            "an overlapping shelf"
        } else {
            "different appetites"
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }
}

/// Build the sidecar from the search snapshot (never from the 1.9 GB mirror: same numbers,
/// a tenth of the pages, and the snapshot is already the file the request path reads).
pub fn build(search_db: &Path) -> Result<Edges> {
    let conn = Connection::open_with_flags(search_db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("opening {}", search_db.display()))?;
    conn.execute_batch("PRAGMA query_only = ON; PRAGMA busy_timeout = 15000; PRAGMA temp_store = FILE;")
        .context("pragmas")?;

    let mirror: String = conn
        .query_row("SELECT value FROM meta WHERE key = 'mirror'", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap_or_else(|_| "unknown".to_string());

    // The snapshot stores kind as a PLURAL table name ('fandoms', 'freeforms'); the first
    // build of this module queried the singular and produced 0 fandoms in 0.6 s, which is what
    // an empty result looks like when the filter matches nothing.
    //
    // Work -> primary fandom. AO3 allows several; the alphabetically first is deterministic and
    // is what the catalogue pages group by, so the verdict agrees with the browsing surface.
    let mut work_fandom: HashMap<i64, String> = HashMap::new();
    {
        let mut st = conn.prepare(
            "SELECT work_id, name FROM tags WHERE kind = 'fandoms' ORDER BY name",
        )?;
        let mut rows = st.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let name: String = row.get(1)?;
            work_fandom.entry(id).or_insert(name);
        }
    }

    // Freeform tags with their document frequency, and the work -> freeform list.
    let mut tag_df: HashMap<String, u32> = HashMap::new();
    let mut work_tags: HashMap<i64, Vec<String>> = HashMap::new();
    {
        let mut st = conn.prepare("SELECT work_id, name FROM tags WHERE kind = 'freeforms'")?;
        let mut rows = st.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let name: String = row.get(1)?;
            if !work_fandom.contains_key(&id) {
                continue; // no fandom, no verdict to contribute
            }
            *tag_df.entry(name.clone()).or_insert(0) += 1;
            work_tags.entry(id).or_default().push(name);
        }
    }

    // Head freeforms only, and only the ones that can carry weight.
    let features: Vec<String> = {
        let mut v: Vec<(String, u32)> = tag_df
            .into_iter()
            .filter(|(_, df)| *df >= MIN_TAG_WORKS)
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v.into_iter().map(|(name, _)| name).collect()
    };
    let feature_ix: HashMap<&str, usize> = features
        .iter()
        .enumerate()
        .map(|(i, f)| (f.as_str(), i))
        .collect();

    // fandom -> tf (count of works in the fandom carrying the freeform)
    let tagged_works = work_fandom.len();
    let mut tf: HashMap<String, HashMap<usize, f64>> = HashMap::new();
    let mut fandom_works: HashMap<String, u32> = HashMap::new();
    for (id, tags) in &work_tags {
        let Some(f) = work_fandom.get(id) else { continue };
        let entry = tf.entry(f.clone()).or_default();
        let mut seen: Vec<usize> = Vec::new();
        for t in tags {
            if let Some(ix) = feature_ix.get(t.as_str()) {
                if !seen.contains(ix) {
                    seen.push(*ix);
                }
            }
        }
        if seen.is_empty() {
            continue;
        }
        *fandom_works.entry(f.clone()).or_insert(0) += 1;
        for ix in seen {
            *entry.entry(ix).or_insert(0.0) += 1.0;
        }
    }

    // idf over fandoms: a freeform that every fandom uses says nothing about taste.
    let mut ff_df: HashMap<usize, u32> = HashMap::new();
    for vec in tf.values() {
        for ix in vec.keys() {
            *ff_df.entry(*ix).or_insert(0) += 1;
        }
    }
    let n_fandoms = tf.len().max(1) as f64;
    let idf: HashMap<usize, f64> = ff_df
        .iter()
        .map(|(ix, df)| (*ix, (n_fandoms / *df as f64).ln().max(0.0) + 0.5))
        .collect();

    // Weighted, normalised vectors. BTreeMap keeps the output deterministic.
    let mut vectors: BTreeMap<String, BTreeMap<usize, f64>> = BTreeMap::new();
    let mut norms: HashMap<String, f64> = HashMap::new();
    for (f, counts) in &tf {
        if fandom_works.get(f).copied().unwrap_or(0) < MIN_WORKS {
            continue;
        }
        let total = fandom_works[f] as f64;
        let mut v: BTreeMap<usize, f64> = BTreeMap::new();
        let mut norm2 = 0.0;
        for (ix, c) in counts {
            let w = (c / total) * idf.get(ix).copied().unwrap_or(0.5);
            if w <= 0.0 {
                continue;
            }
            norm2 += w * w;
            v.insert(*ix, w);
        }
        if norm2 <= 0.0 {
            continue;
        }
        norms.insert(f.clone(), norm2.sqrt());
        vectors.insert(f.clone(), v);
    }

    // Pairwise cosine. 2,716 fandoms is 3.7M pairs — one pass, sparse dot products that touch
    // only the smaller vector's keys.
    let names: Vec<String> = vectors.keys().cloned().collect();
    let mut alike: HashMap<String, Vec<Pair>> = HashMap::new();
    let mut apart: HashMap<String, Vec<Pair>> = HashMap::new();
    for a in &names {
        let va = &vectors[a];
        let na = norms[a];
        let mut row: Vec<Pair> = Vec::with_capacity(names.len() / 8);
        for b in &names {
            if a == b {
                continue;
            }
            let vb = &vectors[b];
            let (small, large) = if va.len() <= vb.len() { (va, vb) } else { (vb, va) };
            let mut dot = 0.0;
            for (ix, w) in small {
                if let Some(w2) = large.get(ix) {
                    dot += w * w2;
                }
            }
            if dot <= 0.0 {
                continue;
            }
            let cos = dot / (na * norms[b]);
            if cos <= 0.0 {
                continue;
            }
            row.push((b.clone(), cos));
        }
        row.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap_or(std::cmp::Ordering::Equal).then(x.0.cmp(&y.0)));
        let top: Vec<Pair> = row.iter().take(NEIGHBOURS).cloned().collect();
        // "Apart" is the LOWEST non-zero cosine: fandoms that share the vocabulary but spend it
        // on different things. A zero cosine is not opposition, it is a different corpus. The
        // list is printed most-apart first, so it reads as a rank in the same direction as the
        // alike list (first row = strongest statement) — the first build reversed it and the
        // gate caught the two halves ordered opposite ways.
        let bottom: Vec<Pair> = row.iter().rev().take(NEIGHBOURS).cloned().collect();
        alike.insert(a.clone(), top);
        apart.insert(a.clone(), bottom);
    }

    let mut fandoms: BTreeMap<String, Fandom> = BTreeMap::new();
    for name in names {
        fandoms.insert(
            name.clone(),
            Fandom {
                works: fandom_works.get(&name).copied().unwrap_or(0),
                alike: alike.remove(&name).unwrap_or_default(),
                apart: apart.remove(&name).unwrap_or_default(),
            },
        );
    }

    Ok(Edges {
        built_at: {
            let days = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| (d.as_secs() / 86_400) as i64)
                .unwrap_or(0);
            let (y, m, d) = crate::model::civil_from_days(days);
            format!("{y:04}-{m:02}-{d:02}")
        },
        mirror: mirror.clone(),
        features: features.len(),
        tagged_works,
        fandoms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_verdict_names_the_band_it_is_in() {
        // Four bands, and the boundaries belong to the stronger statement: a cosine of exactly
        // 0.40 is "a shared shelf", not "an overlapping shelf", because rounding down a
        // similarity is the error that produces a misleading sentence.
        assert_eq!(Edges::verdict(0.90), "the same appetite");
        assert_eq!(Edges::verdict(0.55), "the same appetite");
        assert_eq!(Edges::verdict(0.40), "a shared shelf");
        assert_eq!(Edges::verdict(0.20), "an overlapping shelf");
        assert_eq!(Edges::verdict(0.19), "different appetites");
        assert_eq!(Edges::verdict(0.0), "different appetites");
    }

    #[test]
    fn a_sidecar_round_trips_and_a_missing_one_is_an_error() {
        let mut fandoms = BTreeMap::new();
        fandoms.insert(
            "alpha".to_string(),
            Fandom {
                works: 40,
                alike: vec![("beta".to_string(), 0.61)],
                apart: vec![("gamma".to_string(), 0.05)],
            },
        );
        let e = Edges {
            built_at: "2026-11-08".into(),
            mirror: "2026-06-26@116433".into(),
            features: 271,
            tagged_works: 3706,
            fandoms,
        };
        let text = serde_json::to_string(&e).unwrap();
        let back: Edges = serde_json::from_str(&text).unwrap();
        assert_eq!(back.features, 271);
        assert_eq!(back.tagged_works, 3706);
        assert_eq!(back.fandoms["alpha"].alike[0].1, 0.61);
        // A missing sidecar must be an error the boot can log, not an empty Edges that would
        // make every fandom look uncomputed in a way nobody could tell from "not built yet".
        assert!(Edges::load(Path::new("/nonexistent/fandom-edges.json")).is_err());
    }
}

