//! The owner's taste profile, and the gravity that leans discovery toward it
//! (SPEC §6a, ROADMAP F1–F5).
//!
//! The spec is explicit about the formula, so this follows it literally:
//!
//! ```text
//! owner_taste(c) = Σ_{t ∈ tags(c)} w_t · e_t  /  Σ_{t ∈ tags(c)} e_t
//! ```
//!
//! `w_t` is the profile weight of a tag and `e_t` its evidence (how many of the owner's works
//! carry it). A tag drawn from one work cannot outvote one drawn from twenty, and a candidate
//! sharing no profile tag scores 0 rather than being dropped — gravity is a pull, not a filter.
//!
//! The prior is gated on EVIDENCE, not on a coefficient: until the profile has ≥100 tags with
//! non-zero evidence drawn from ≥20 works, `g` is 0 and the response says why. The Go-era
//! profile (35 tags, 3 works, every evidence 0) never cleared that gate, which is why the
//! feature was not shipped as a coefficient multiplying nothing.
//!
//! The profile is built offline by `build-profile` from the owner's own reading list — titles
//! and ratings — matched into the mirror. A work that does not match is not counted, and the
//! build reports the shortfall (`offered` vs `works`), because a match rate nobody printed is
//! a match rate nobody can check.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::corpus::Corpus;

/// The gate SPEC §6a puts on the prior. Both halves must hold.
pub const MIN_EVIDENCED_TAGS: usize = 100;
pub const MIN_WORKS: u32 = 20;
/// Above this the prior stops being a lean and starts being the ranking. Enforced in config
/// parsing (SPEC §6a), not in the UI.
///
/// **Lowered from 0.30 to 0.12 on 2026-11-10, because the old cap was measured.** ROADMAP FB1c ran
/// `eval --gravity 0.30` over 200 paired readers (k=10, pool `all`, tune `full`): recall@10 **0.2965
/// neutral vs 0.2520 leaned**, difference +0.0445 in the neutral arm's favour, 95 % CI
/// **[+0.0260, +0.0635]**. The pull at the old ceiling costs 2.6–6.4 points of held-out recall — a
/// 15 % relative loss, four times the 1-point tolerance the rule allowed. A cap that measurably
/// breaks the ranker is not a cap, it is a setting; 0.12 is the only value with a measurement that
/// does not exclude a small cost (F6, Δ −0.0053, CI [−0.0183, +0.0078], NO VERDICT at 120 readers).
pub const MAX_GRAVITY: f64 = 0.12;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileTag {
    pub id: i64,
    pub name: String,
    /// How much this tag describes the owner's taste, in 0..=1.
    pub weight: f64,
    /// How many of the owner's works carry it. Zero evidence means the tag cannot vote.
    pub evidence: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnerProfile {
    pub profile: String,
    pub built_at: String,
    pub mirror: String,
    /// Works from the reading list that were matched into the mirror.
    pub works: u32,
    /// Lines the sources offered, so the match rate is visible rather than implied.
    pub offered: u32,
    pub tags: Vec<ProfileTag>,
    /// Derived from `tags` on load; never serialised.
    #[serde(skip)]
    by_id: HashMap<i64, ProfileTag>,
}

impl OwnerProfile {
    /// SPEC §6a's formula, over the tag ids the cached pool already carries.
    pub fn score(&self, tag_ids: &[i64]) -> f64 {
        if tag_ids.is_empty() || self.by_id.is_empty() {
            return 0.0;
        }
        let mut num = 0.0;
        let mut den = 0.0;
        for t in tag_ids {
            if let Some(pt) = self.by_id.get(t) {
                if pt.evidence == 0 {
                    continue;
                }
                num += pt.weight * pt.evidence as f64;
                den += pt.evidence as f64;
            }
        }
        if den <= 0.0 {
            0.0
        } else {
            (num / den).clamp(0.0, 1.0)
        }
    }

    pub fn evidenced_tags(&self) -> usize {
        self.tags.iter().filter(|t| t.evidence > 0).count()
    }

    /// The gate, in one place, so the page, the API and `/eval` cannot disagree about it.
    pub fn clears_gate(&self) -> bool {
        self.works >= MIN_WORKS && self.evidenced_tags() >= MIN_EVIDENCED_TAGS
    }

    /// Why the prior is off, in the words the response will print.
    pub fn refusal(&self) -> Option<String> {
        if self.clears_gate() {
            return None;
        }
        Some(format!(
            "profile below threshold: {} works and {} evidenced tags (needs ≥{} works and ≥{} evidenced tags)",
            self.works,
            self.evidenced_tags(),
            MIN_WORKS,
            MIN_EVIDENCED_TAGS
        ))
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        let mut p: OwnerProfile = serde_json::from_str(&text)
            .with_context(|| format!("parsing {}", path.display()))?;
        p.reindex();
        Ok(p)
    }

    fn reindex(&mut self) {
        self.by_id = self.tags.iter().map(|t| (t.id, t.clone())).collect();
    }

    /// The profile as the response reports it: counts, never the whole vector.
    pub fn summary(&self) -> serde_json::Value {
        serde_json::json!({
            "profile": self.profile,
            "tags": self.tags.len(),
            "evidenced_tags": self.evidenced_tags(),
            "evidence_works": self.works,
            "built_at": self.built_at,
            "mirror": self.mirror,
        })
    }
}

pub fn default_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".cache/kindred-rs/owner-profile.json")
}

/// One thing the owner liked, before it is matched to the mirror.
#[derive(Debug, Clone)]
pub struct Liked {
    pub title: String,
    /// Kept for the report and future disambiguation; the match is by title alone, because
    /// AO3 titles are already distinctive and a wrong author match would invent evidence.
    pub author: String,
    /// 0..=1. A calibre rating of 10 is 1.0; a public recommendation is 1.0.
    pub weight: f64,
}

/// Parse a calibre `calibredb list` export: `id  rating  title  authors`.
///
/// Calibre pads the columns with at least two spaces, which is what makes titles containing
/// single spaces parseable at all.
pub fn parse_calibre(text: &str) -> Vec<Liked> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.is_empty() || line.starts_with("id ") || line.starts_with('\u{276f}') {
            continue;
        }
        let mut it = line.splitn(2, char::is_whitespace);
        if it.next().is_none() {
            continue;
        }
        let Some(rest) = it.next() else { continue };
        let rest = rest.trim_start();
        let mut it2 = rest.splitn(2, char::is_whitespace);
        let Some(rating) = it2.next().and_then(|r| r.trim().parse::<u32>().ok()) else {
            continue;
        };
        // The remainder still carries the padding that followed the rating, so it has to be
        // trimmed before the two-space scan — otherwise every row splits at index 0 and the
        // title comes out empty. Measured: this parser matched 73 of 218 lines before the fix.
        let Some(rest2) = it2.next().map(str::trim_start) else { continue };
        if rest2.is_empty() {
            continue;
        }

        // Title and authors are separated by a run of two or more spaces.
        let chars: Vec<char> = rest2.chars().collect();
        let mut split = None;
        for i in 0..chars.len().saturating_sub(1) {
            if chars[i] == ' ' && chars[i + 1] == ' ' {
                split = Some(i);
                break;
            }
        }
        let Some(split) = split else { continue };
        let title: String = chars[..split].iter().collect::<String>().trim().to_string();
        let author: String = chars[split..].iter().collect::<String>().trim().to_string();
        if title.is_empty() {
            continue;
        }
        // Rating → weight. Unrated (0) is evidence of READING, not of loving.
        let weight = match rating {
            0 => 0.35,
            10 => 1.0,
            9 => 0.85,
            8 => 0.70,
            7 => 0.55,
            6 => 0.45,
            _ => 0.30,
        };
        out.push(Liked { title, author, weight });
    }
    out
}

/// Parse `Title by Author` lines: the owner's public "people who enjoyed X also enjoyed Y"
/// posts, which are an explicit recommendation and therefore weight 1.0.
pub fn parse_titles_by(text: &str) -> Vec<Liked> {
    const PAT: &str = " by ";
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("---") {
            continue;
        }
        if line.contains("://") {
            continue;
        }
        let Some(ix) = line.rfind(PAT) else { continue };
        let (title, author) = line.split_at(ix);
        let title = title.trim().trim_start_matches("- ").trim();
        let author = author[PAT.len()..].trim();
        if title.is_empty() || author.is_empty() || title.len() > 300 {
            continue;
        }
        out.push(Liked {
            title: title.to_string(),
            author: author.to_string(),
            weight: 1.0,
        });
    }
    out
}

/// `size@mtime` of the mirror file — cheap, and enough to tell two mirrors apart.
fn mirror_stamp(path: &Path) -> String {
    match std::fs::metadata(path) {
        Ok(m) => {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("{}@{}", m.len(), mtime)
        }
        Err(_) => "unknown".to_string(),
    }
}

fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            gap = false;
        } else if !gap {
            out.push(' ');
            gap = true;
        }
    }
    out.trim().to_string()
}

/// Build the profile from the mirror: titles to match against, tags to count.
///
/// The mirror is read through `Corpus`, which is its only owner — this opens no connection of
/// its own to the AO3 database.
pub fn build(
    corpus: &Corpus,
    profile: &str,
    sources: &[(PathBuf, Source)],
) -> Result<OwnerProfile> {
    let mut by_title: HashMap<String, Vec<i64>> = HashMap::new();
    for (id, title) in corpus.title_index()? {
        by_title.entry(norm(&title)).or_default().push(id);
    }

    let mut offered = 0u32;
    let mut matched: BTreeMap<i64, f64> = BTreeMap::new();
    for (path, kind) in sources {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        let liked = match kind {
            Source::Calibre => parse_calibre(&text),
            Source::TitlesBy => parse_titles_by(&text),
        };
        for l in liked {
            offered += 1;
            let Some(ids) = by_title.get(&norm(&l.title)) else { continue };
            // Ambiguous titles: take the lowest id (the oldest work with that exact title).
            // Guessing past that would be inventing evidence.
            let id = ids[0];
            let e = matched.entry(id).or_insert(0.0);
            if l.weight > *e {
                *e = l.weight;
            }
        }
    }
    if matched.is_empty() {
        anyhow::bail!("no reading-list work matched the mirror's titles");
    }

    let mut sum: BTreeMap<i64, f64> = BTreeMap::new();
    let mut ev: BTreeMap<i64, u32> = BTreeMap::new();
    let mut names: BTreeMap<i64, String> = BTreeMap::new();
    for (id, weight) in &matched {
        let tags = corpus.tags_for_work(*id)?;
        let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
        for t in tags {
            if !seen.insert(t.id as i64) {
                continue;
            }
            *sum.entry(t.id as i64).or_insert(0.0) += weight;
            *ev.entry(t.id as i64).or_insert(0) += 1;
            names.entry(t.id as i64).or_insert(t.name);
        }
    }

    let max_weight = sum.values().cloned().fold(0.0f64, f64::max);
    let mut tags: Vec<ProfileTag> = sum
        .iter()
        .map(|(id, w)| ProfileTag {
            id: *id,
            name: names.get(id).cloned().unwrap_or_default(),
            weight: if max_weight > 0.0 { w / max_weight } else { 0.0 },
            evidence: ev.get(id).copied().unwrap_or(0),
        })
        .collect();
    tags.sort_by(|a, b| {
        b.evidence
            .cmp(&a.evidence)
            .then(b.weight.partial_cmp(&a.weight).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.id.cmp(&b.id))
    });

    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    let (y, m, d) = crate::model::civil_from_days(days);

    let mut p = OwnerProfile {
        profile: profile.to_string(),
        built_at: format!("{y:04}-{m:02}-{d:02}"),
        // The mirror is named from the file itself, not from `version_string()`: that method
        // runs `MAX(last_updated), COUNT(*)` over 1.9 GB, which measured 40+ minutes on this
        // host — the same scan the boot fingerprint was written to avoid. The profile only
        // needs to say WHICH mirror it was built from, and size+mtime says that.
        mirror: mirror_stamp(corpus.path()),
        works: matched.len() as u32,
        offered,
        tags,
        by_id: HashMap::new(),
    };
    p.reindex();
    Ok(p)
}

/// Which parser a source file needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `calibredb list` output: id, rating, title, authors.
    Calibre,
    /// `Title by Author` lines.
    TitlesBy,
}

/// Pick a parser from the file's own shape rather than its name, so a file moved or renamed
/// still parses: a calibre export starts with a column header.
pub fn source_kind(path: &Path) -> Source {
    let head = std::fs::read_to_string(path)
        .ok()
        .map(|t| t.lines().take(4).collect::<Vec<_>>().join("\n"));
    match head {
        Some(h) if h.contains("title") && h.contains("authors") => Source::Calibre,
        _ => Source::TitlesBy,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_needs_both_halves() {
        let mk = |works: u32, evidenced: usize| {
            let tags = (0..evidenced)
                .map(|i| ProfileTag {
                    id: i as i64,
                    name: format!("t{i}"),
                    weight: 0.5,
                    evidence: 1,
                })
                .collect::<Vec<_>>();
            let mut p = OwnerProfile {
                profile: "p".into(),
                built_at: "2026-11-09".into(),
                mirror: "m".into(),
                works,
                offered: 0,
                tags,
                by_id: HashMap::new(),
            };
            p.reindex();
            p
        };
        // Enough works, too few evidenced tags.
        assert!(!mk(50, 99).clears_gate());
        // Enough tags, too few works.
        assert!(!mk(19, 150).clears_gate());
        // Both.
        assert!(mk(20, 100).clears_gate());
        assert!(mk(20, 100).refusal().is_none());
        assert!(mk(19, 150).refusal().unwrap().contains("19 works"));
    }

    #[test]
    fn a_tag_with_no_evidence_cannot_vote() {
        let mut p = OwnerProfile {
            profile: "p".into(),
            built_at: "2026-11-09".into(),
            mirror: "m".into(),
            works: 5,
            offered: 5,
            tags: vec![
                ProfileTag { id: 1, name: "loud".into(), weight: 1.0, evidence: 0 },
                ProfileTag { id: 2, name: "quiet".into(), weight: 0.4, evidence: 10 },
            ],
            by_id: HashMap::new(),
        };
        p.reindex();
        // The zero-evidence tag contributes neither numerator nor denominator, so it cannot
        // pull a candidate down or up.
        assert_eq!(p.score(&[1]), 0.0);
        assert!((p.score(&[2]) - 0.4).abs() < 1e-12);
        // Evidence-weighted mean over both: only tag 2 counts.
        assert!((p.score(&[1, 2]) - 0.4).abs() < 1e-12);
        assert_eq!(p.score(&[]), 0.0);
        assert_eq!(p.score(&[999]), 0.0);
    }

    #[test]
    fn a_calibre_export_parses_without_the_rating_column_moving() {
        let text = concat!(
            "id    *rating title                authors\n",
            "29    10   Psycho of the Dead   Shaboobamon\n",
            "34    9    Some Other Work      Someone Else\n",
            "35    0    Unrated Thing        Another Author\n"
        );
        let rows = parse_calibre(text);
        assert_eq!(rows.len(), 3, "expected all three rows, got {rows:?}");
        assert_eq!(rows[0].title, "Psycho of the Dead");
        assert_eq!(rows[0].author, "Shaboobamon");
        assert_eq!(rows[0].weight, 1.0);
        assert_eq!(rows[1].title, "Some Other Work");
        assert_eq!(rows[1].weight, 0.85);
        // An unrated book is evidence of reading, not of loving.
        assert_eq!(rows[2].weight, 0.35);
    }

    #[test]
    fn recommended_titles_parse_and_urls_are_skipped() {
        let text = "pending\n\nA Strange Old World by Robs511\nhttps://example.org/x by nobody\n---\n";
        let rows = parse_titles_by(text);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].title, "A Strange Old World");
        assert_eq!(rows[0].author, "Robs511");
        assert_eq!(rows[0].weight, 1.0);
    }
}
