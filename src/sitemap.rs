//! The sitemap, generated at build time from the corpus.
//!
//! It lists exactly `meta::INDEXABLE_PATHS` — the surfaces this site owns (SPEC §6d) —
//! and nothing else. A sitemap that lists `noindex` URLs is a contradiction a crawler
//! resolves by trusting neither, and one that lists 116 433 mirrored work pages is an
//! invitation to be judged a scraper.
//!
//! `lastmod` is the mirror's own version, so a reader (and the gate) can tell which
//! snapshot the file describes.

use anyhow::{Context, Result};
use std::path::Path;

/// Write `<base><path>` for every indexable path.
///
/// `version` is the mirror's name (`<iso-date>@<count>`) as the index cache has it. The
/// first version of this read it from the corpus with `SELECT COUNT(*)`, which is a scan
/// of 1.9 GB — measured at 4 minutes and 29 seconds on a busy host, for a file that
/// changes only when the mirror does. Reading the snapshot's own name from the index
/// cache is the same fact in a second.
pub fn render(version: &str, base: &str) -> Result<String> {
    let base = base.trim_end_matches('/');
    // The mirror's version is `max(last_updated)@count`, the same string the index
    // advertises and the X-Kindred-Mirror-Version header carries — one definition, so a
    // sitemap cannot describe a snapshot the server is not serving.
    let version = version.to_string();
    // AO3's mirror version is ISO (`2026-10-27T12:42:37Z`); sitemap lastmod wants a date
    // or a full timestamp. A version that is not a date becomes absent rather than wrong.
    // `<iso-date>@<count>` — the date half is what a sitemap wants, and it is ISO because
    // `model::iso_date` normalised it at index build time.
    let lastmod = version
        .split('@')
        .next()
        .filter(|d| d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-')
        .map(|d| d.to_string());

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    for path in crate::meta::INDEXABLE_PATHS {
        xml.push_str("  <url>");
        xml.push_str(&format!("<loc>{base}{path}</loc>"));
        if let Some(d) = &lastmod {
            xml.push_str(&format!("<lastmod>{d}</lastmod>"));
        }
        xml.push_str("</url>\n");
    }
    xml.push_str("</urlset>\n");
    Ok(xml)
}

/// Write the same document `render` produces.
pub fn build(version: &str, base: &str, out: &Path) -> Result<usize> {
    let xml = render(version, base)?;
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    let tmp = out.with_extension("xml.tmp");
    std::fs::write(&tmp, &xml).with_context(|| format!("writing {}", tmp.display()))?;
    // Rename, so a server reading the file never sees half of it.
    std::fs::rename(&tmp, out).with_context(|| format!("renaming into {}", out.display()))?;
    Ok(crate::meta::INDEXABLE_PATHS.len())
}
