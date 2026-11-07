use std::path::Path;

use serde::Serialize;

/// AO3's own media taxonomy, from the harvest catalogue.
///
/// The mirror's `work_tags.tag_type` is flat, so the fandom list on /fandoms is
/// derived from tag shape. This is the other half: the catalogue knows which
/// media a fandom belongs to and how many works AO3 says it holds, which is what
/// /media needs and what the shape rule cannot reconstruct.
#[derive(Debug, Clone, Serialize)]
pub struct Catalog {
    pub media: Vec<MediaEntry>,
    pub fetched_at: String,
    pub fandoms: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MediaEntry {
    pub name: String,
    pub path: String,
    pub fandoms: Vec<CatalogFandom>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CatalogFandom {
    pub name: String,
    pub path: String,
    pub works: i64,
}

impl Catalog {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path)?;
        let doc: serde_json::Value = serde_json::from_slice(&bytes)?;

        let paths: std::collections::HashMap<String, String> = doc["media_paths"]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default();

        let mut by_media: std::collections::HashMap<String, Vec<CatalogFandom>> = Default::default();
        let mut count = 0usize;
        if let Some(list) = doc["fandoms"].as_array() {
            for f in list {
                let Some(name) = f["name"].as_str() else { continue };
                let media = f["media"].as_str().unwrap_or("").to_string();
                let works = f["works"].as_i64().unwrap_or(0);
                let path = f["path"].as_str().unwrap_or("").to_string();
                // The catalogue is ~10 MB of JSON; keeping every fandom of the
                // long tail costs memory no page ever reads. The per-media cap
                // keeps the biggest media (Anime, Books) useful and bounded.
                let bucket = by_media.entry(media).or_default();
                if bucket.len() >= 2500 {
                    continue;
                }
                bucket.push(CatalogFandom { name: name.to_string(), works, path });
                count += 1;
            }
        }

        let order: Vec<String> = doc["media"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default();

        let mut media: Vec<MediaEntry> = Vec::with_capacity(order.len());
        for name in order {
            let mut fandoms = by_media.remove(&name).unwrap_or_default();
            fandoms.sort_by(|a, b| b.works.cmp(&a.works).then(a.name.cmp(&b.name)));
            let path = paths.get(&name).cloned().unwrap_or_else(|| slug(&name));
            media.push(MediaEntry { name, path, fandoms });
        }
        // Any media the order list did not name still gets a page.
        let mut rest: Vec<(String, Vec<CatalogFandom>)> = by_media.into_iter().collect();
        rest.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, mut fandoms) in rest {
            if name.is_empty() {
                continue;
            }
            fandoms.sort_by(|a, b| b.works.cmp(&a.works).then(a.name.cmp(&b.name)));
            let path = paths.get(&name).cloned().unwrap_or_else(|| slug(&name));
            media.push(MediaEntry { name, path, fandoms });
        }

        Ok(Self {
            fetched_at: doc["fetched_at"].as_str().unwrap_or("").to_string(),
            fandoms: count,
            media,
        })
    }

    pub fn find(&self, slug_or_name: &str) -> Option<&MediaEntry> {
        let needle = slug_or_name.trim();
        let needle_slug = slug(needle);
        self.media
            .iter()
            .find(|m| m.path == needle || m.name == needle)
            .or_else(|| self.media.iter().find(|m| slug(&m.name) == needle_slug))
    }

    pub fn total_works(&self) -> i64 {
        self.media.iter().flat_map(|m| m.fandoms.iter()).map(|f| f.works).sum()
    }
}

fn slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}
