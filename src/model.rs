use serde::{Deserialize, Serialize};

pub type WorkId = i64;
pub type TagId = u32;

/// The compact row the index keeps in memory for every work.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkLite {
    pub id: WorkId,
    pub title: String,
    pub authors: String,
    pub rating: String,
    pub words: u32,
    pub kudos: u32,
    pub bookmarks: u32,
    pub hits: u32,
    pub chapters: String,
    pub language: String,
    pub complete: bool,
    /// AO3 display date, e.g. `14 Nov 2025`.
    pub updated: String,
    /// Days since the Unix epoch, parsed once at load. `None` when unparseable.
    #[serde(skip)]
    pub updated_days: Option<i64>,
}

impl WorkLite {
    pub fn url(&self) -> String {
        format!("https://archiveofourown.org/works/{}", self.id)
    }
    pub fn words(&self) -> u32 {
        self.words
    }
}

/// A work with its full text fields, fetched for a work page.
#[derive(Debug, Clone, Serialize)]
pub struct WorkFull {
    #[serde(flatten)]
    pub lite: WorkLite,
    pub summary: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagRef {
    pub id: TagId,
    pub name: String,
    /// fandom | relationship | character | warning | rating | category | freeform
    pub kind: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelatedTag {
    pub id: TagId,
    pub name: String,
    pub count: u32,
    pub association: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkCard {
    pub id: WorkId,
    pub url: String,
    pub title: String,
    pub authors: Vec<String>,
    pub rating: String,
    pub words: u32,
    pub kudos: u32,
    pub bookmarks: u32,
    pub hits: u32,
    pub chapters: String,
    pub language: String,
    pub complete: bool,
    pub updated: String,
    pub summary: Option<String>,
    pub tags: Vec<TagRef>,
    pub fandoms: Vec<TagRef>,
    pub relationships: Vec<TagRef>,
    pub characters: Vec<TagRef>,
    pub freeforms: Vec<TagRef>,
    pub warnings: Vec<TagRef>,
    pub categories: Vec<TagRef>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Evidence {
    pub signal: &'static str,
    pub raw: f64,
    pub weight: f64,
    pub contribution: f64,
}

/// One scored item in a recommendation response.
#[derive(Debug, Clone, Serialize)]
pub struct ScoredItem {
    #[serde(flatten)]
    pub card: WorkCard,
    pub score: f64,
    pub components: std::collections::BTreeMap<String, f64>,
    pub evidence: Vec<Evidence>,
    /// Position in the pre-MMR ordering, so the client can print movement.
    pub raw_rank: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecMeta {
    pub tune: String,
    pub weights: std::collections::BTreeMap<String, f64>,
    pub mirror: String,
    pub pool: PoolMeta,
    pub degraded: Vec<String>,
    pub took_ms: u64,
    /// True when this response re-ranked a cached pool: an algorithm switch on the
    /// same seed. Measured, so the claim "the second algorithm costs milliseconds"
    /// is checkable per response.
    pub pool_cached: bool,
    pub seed: WorkId,
    /// SPEC §6a: the owner prior as this response used it — `{profile, weight, tags,
    /// evidence_works, applied}` or `{applied:false, reason}`. Never a silent zero.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gravity: Option<serde_json::Value>,
    /// Soft floors as this answer used them: `{applied, requested, hits, of}` or
    /// `{applied:false, reason}` when a name matched nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub floors: Option<serde_json::Value>,
    /// The semantic axis as this answer used it: `{applied, weight, dims, works, stamp}` or
    /// `{applied:false, reason}`. Never a silent zero.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embed: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PoolMeta {
    pub tag_candidates: usize,
    pub neighbour_candidates: usize,
    pub collab_candidates: usize,
    pub scored: usize,
    pub returned: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecResponse {
    pub seed: WorkCard,
    pub items: Vec<ScoredItem>,
    pub meta: RecMeta,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RerankItem {
    pub id: WorkId,
    pub kudos: u32,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub components: std::collections::BTreeMap<String, f64>,
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

pub fn split_authors(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// AO3 display date (`07 Nov 2026`) to days since the epoch.
///
/// A lexical comparison between display dates is wrong (`31 Oct 1999` > `2020-12-12`
/// as strings), so every consumer of a date goes through this parser or through
/// `updated_days`.
pub fn parse_ao3_date(raw: &str) -> Option<i64> {
    let mut parts = raw.trim().split_whitespace();
    let day: i64 = parts.next()?.parse().ok()?;
    let month = match parts.next()?.to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    if !(1..=31).contains(&day) || !(1950..=2100).contains(&year) {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

/// Howard Hinnant's days-from-civil, so no date crate is needed.
/// The civil date for a day count — the inverse of `days_from_civil`.
///
/// Needed because the mirror stores AO3's human date (`26 Jun 2026`) while every machine
/// reader (the sitemap's `lastmod`, the mirror-version header) wants ISO. One conversion,
/// used by both.
pub fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `26 Jun 2026` or `2026-06-26T…` → `2026-06-26`. `None` when the text is not a date,
/// so a caller can say "unknown" instead of publishing a guess.
pub fn iso_date(raw: &str) -> Option<String> {
    if let Some(days) = parse_ao3_date(raw) {
        let (y, m, d) = civil_from_days(days);
        return Some(format!("{y:04}-{m:02}-{d:02}"));
    }
    let head: String = raw.chars().take(10).collect();
    let parts: Vec<&str> = head.split('-').collect();
    if parts.len() == 3
        && parts[0].len() == 4
        && parts[1].len() == 2
        && parts[2].len() == 2
        && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit()))
    {
        return Some(head);
    }
    None
}

pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn today_days() -> i64 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    secs.div_euclid(86_400)
}

/// Title-case a mirror tag for display. The mirror stores names lowercased
/// (COLLATE NOCASE uniqueness); AO3 shows canonical tags in Title Case, so the
/// reader sees `Graphic Depictions Of Violence`, not `graphic depictions of violence`.
pub fn display_tag_name(raw: &str) -> String {
    const SMALL: &[&str] = &["of", "the", "and", "a", "an", "in", "on", "to", "for", "with", "at", "by", "from", "as", "or"];
    let mut out = String::with_capacity(raw.len());
    let mut first = true;
    for word in raw.split(' ') {
        if !first {
            out.push(' ');
        }
        first = false;
        if word.is_empty() {
            continue;
        }
        // `m/m`, `f/f`, `a/b/o` — slash-separated single letters are acronyms.
        if word.contains('/') && word.split('/').all(|p| p.len() <= 1) {
            out.push_str(&word.to_ascii_uppercase());
            continue;
        }
        let lower = word.to_ascii_lowercase();
        if SMALL.contains(&lower.as_str()) && !out.is_empty() {
            out.push_str(&lower);
            continue;
        }
        let mut chars = word.chars();
        if let Some(c) = chars.next() {
            out.extend(c.to_uppercase());
            out.push_str(&chars.as_str().to_ascii_lowercase());
        }
    }
    out
}

/// AO3 tag classification.
///
/// The mirror's `work_tags.tag_type` is `freeforms` for essentially every
/// pre-existing row, so the type cannot be trusted; warnings, ratings and
/// categories are recognised by name and fandoms by shape.
pub fn classify_tag(name: &str, tag_type: &str) -> &'static str {
    let n = name.trim().to_ascii_lowercase();
    if matches!(
        n.as_str(),
        "creator chose not to use archive warnings"
            | "graphic depictions of violence"
            | "major character death"
            | "no archive warnings apply"
            | "rape/non-con"
            | "underage sex"
            | "underage"
    ) {
        return "warning";
    }
    if matches!(
        n.as_str(),
        "explicit" | "mature" | "teen and up audiences" | "general audiences" | "not rated"
    ) {
        return "rating";
    }
    if matches!(n.as_str(), "m/m" | "f/m" | "gen" | "multi" | "other" | "f/f") {
        return "category";
    }
    match tag_type {
        "fandoms" | "fandom" => return "fandom",
        "relationships" | "relationship" => return "relationship",
        "characters" | "character" => return "character",
        "warnings" | "rating" | "ratings" | "categories" | "category" => {
            return classify_tag(&n, "");
        }
        _ => {}
    }
    if n.contains(" | ") {
        return "character";
    }
    if n.contains('/') || n.contains(" & ") || n.contains(" x ") {
        // `rape/non-con` is a warning and was caught above.
        return "relationship";
    }
    if is_fandom_name(&n) {
        return "fandom";
    }
    "freeform"
}

/// A fandom tag has a `<name> - <author>` shape (or a parenthetical universe),
/// and the right-hand side is not a category marker. Measured against the live
/// mirror: `worm - fandom` is a type marker, `midoriya izuku has ptsd -
/// post-traumatic stress disorder` is a trope, and `aonung (avatar - cameron)`
/// is a character, not a fandom.
pub fn is_fandom_name(name: &str) -> bool {
    let n = name.trim();
    if n.is_empty() || n.len() > 120 {
        return false;
    }
    // character parenthetical: `name (fandom - author)`
    if let (Some(open), Some(close)) = (n.find(" ("), n.rfind(')')) {
        if close > open && n[open + 2..close].contains(" - ") {
            return false;
        }
    }
    let Some(pos) = n.rfind(" - ") else {
        return false;
    };
    let left = &n[..pos];
    let right = &n[pos + 3..];
    if left.is_empty() || right.is_empty() {
        return false;
    }
    const LEFT_NAMESPACES: &[&str] = &[
        "alternate universe",
        "post-traumatic stress disorder",
        "abandoned work",
        "complete work",
        "not rated",
    ];
    if LEFT_NAMESPACES.iter().any(|p| left.starts_with(p)) {
        return false;
    }
    const RIGHT_MARKERS: &[&str] = &["freeform", "character", "relationship", "fandom", "all media types"];
    if RIGHT_MARKERS.contains(&right) {
        return false;
    }
    if right.contains("zine") || right.contains("ptsd") || right.contains("disorder") {
        return false;
    }
    true
}

pub fn rating_class(rating: &str) -> &'static str {
    match rating.to_ascii_lowercase().as_str() {
        "general audiences" => "rating-general-audience",
        "teen and up audiences" => "rating-teen",
        "mature" => "rating-mature",
        "explicit" => "rating-explicit",
        _ => "rating-notrated",
    }
}

#[cfg(test)]
mod version_tests {
    use super::*;

    #[test]
    fn civil_from_days_round_trips_days_from_civil() {
        for (y, m, d) in [(2026, 6, 26), (1970, 1, 1), (2024, 2, 29), (1999, 12, 31)] {
            let days = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(days), (y, m, d), "{y}-{m}-{d}");
        }
    }

    #[test]
    fn a_display_date_and_an_iso_date_both_become_iso() {
        assert_eq!(iso_date("26 Jun 2026").as_deref(), Some("2026-06-26"));
        assert_eq!(iso_date("2026-06-26T12:00:00Z").as_deref(), Some("2026-06-26"));
        // Not a date: say so rather than invent one. This is what kept a space out of the
        // mirror-version header — a value HeaderValue::from_str silently rejects.
        assert_eq!(iso_date("unknown"), None);
        assert_eq!(iso_date(""), None);
    }
}
