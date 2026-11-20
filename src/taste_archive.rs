//! Private, local-only AO3 taste extraction from a browser bookmarks export.
//!
//! This module is a data repair/archive helper, not part of the recommender.
//! It never writes to the mirror or to a reader-facing table.

use std::fs;
use std::path::Path;

use anyhow::{anyhow, Result};
use chrono::Utc;
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};

pub const PREFERENCE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Signal {
    pub value: String,
    pub source: String,
    pub confidence: f64,
}

impl Signal {
    fn new(value: impl Into<String>, folder: &str, confidence: f64) -> Self {
        Self {
            value: value.into().trim().to_owned(),
            source: format!("bookmarks:{folder}"),
            confidence,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BookmarkProfile {
    pub liked_authors: Vec<Signal>,
    pub liked_searches: Vec<Signal>,
    pub liked_tags: Vec<Signal>,
    pub liked_fandoms: Vec<Signal>,
    pub liked_characters: Vec<Signal>,
    pub liked_relationships: Vec<Signal>,
    pub disliked_tags: Vec<Signal>,
    pub exclusions: Vec<Signal>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrivatePreferences {
    pub version: u32,
    pub updated_at: String,
    pub liked_authors: Vec<Signal>,
    pub liked_searches: Vec<Signal>,
    pub liked_tags: Vec<Signal>,
    pub liked_fandoms: Vec<Signal>,
    pub liked_characters: Vec<Signal>,
    pub liked_relationships: Vec<Signal>,
    pub disliked_tags: Vec<Signal>,
    pub exclusions: Vec<Signal>,
}

impl From<&BookmarkProfile> for PrivatePreferences {
    fn from(profile: &BookmarkProfile) -> Self {
        Self {
            version: PREFERENCE_VERSION,
            updated_at: Utc::now().to_rfc3339(),
            liked_authors: profile.liked_authors.clone(),
            liked_searches: profile.liked_searches.clone(),
            liked_tags: profile.liked_tags.clone(),
            liked_fandoms: profile.liked_fandoms.clone(),
            liked_characters: profile.liked_characters.clone(),
            liked_relationships: profile.liked_relationships.clone(),
            disliked_tags: profile.disliked_tags.clone(),
            exclusions: profile.exclusions.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderKind {
    Authors,
    Searches,
    Tags,
    Fandoms,
    Characters,
    Relationships,
    Dislikes,
    Exclusions,
}

fn classify_folder(folder: &str) -> Option<FolderKind> {
    let f = folder.to_ascii_lowercase();
    if f.contains("dislike") || f.contains("negative") {
        Some(FolderKind::Dislikes)
    } else if f.contains("exclu") {
        Some(FolderKind::Exclusions)
    } else if f.contains("author") || f.contains("writer") {
        Some(FolderKind::Authors)
    } else if f.contains("search") {
        Some(FolderKind::Searches)
    } else if f.contains("relationship") || f.contains("ship") {
        Some(FolderKind::Relationships)
    } else if f.contains("character") {
        Some(FolderKind::Characters)
    } else if f.contains("fandom") {
        Some(FolderKind::Fandoms)
    } else if f.contains("tag") {
        Some(FolderKind::Tags)
    } else {
        None
    }
}

fn fragment_text(fragment: &str) -> String {
    Html::parse_fragment(fragment)
        .root_element()
        .text()
        .map(|text| text.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn folder_sections(html: &str) -> Vec<(String, String)> {
    let lower = html.to_ascii_lowercase();
    let starts: Vec<usize> = lower.match_indices("<h3").map(|(index, _)| index).collect();
    let mut sections = Vec::new();
    for (position, start) in starts.iter().copied().enumerate() {
        let Some(offset) = lower[start..].find("</h3>") else {
            continue;
        };
        let heading_end = start + offset + "</h3>".len();
        let body_end = starts.get(position + 1).copied().unwrap_or(html.len());
        let heading = fragment_text(&html[start..heading_end]);
        if !heading.is_empty() {
            sections.push((heading, html[heading_end..body_end].to_owned()));
        }
    }
    sections
}

fn anchors(section: &str) -> Result<Vec<(String, String)>> {
    let selector = Selector::parse("a[href]").map_err(|error| anyhow!("bad anchor selector: {error}"))?;
    Ok(Html::parse_fragment(section)
        .select(&selector)
        .filter_map(|element| {
            let href = element.value().attr("href")?.to_owned();
            let text = fragment_text(&element.html());
            (!text.is_empty()).then_some((href, text))
        })
        .collect())
}

/// Parse a Netscape bookmarks export into taste signals. Local use only.
pub fn parse_bookmarks(html: &str) -> Result<BookmarkProfile> {
    let mut profile = BookmarkProfile::default();
    for (folder, section) in folder_sections(html) {
        let Some(kind) = classify_folder(&folder) else {
            continue;
        };
        let confidence = if folder.to_ascii_lowercase().contains("low confidence") {
            0.4
        } else {
            1.0
        };
        for (href, text) in anchors(&section)? {
            match kind {
                FolderKind::Authors => {
                    if href.contains("/users/") {
                        profile.liked_authors.push(Signal::new(text, &folder, confidence));
                    }
                }
                FolderKind::Searches => {
                    if href.contains("search") {
                        profile.liked_searches.push(Signal::new(href, &folder, confidence));
                    }
                }
                FolderKind::Tags => profile.liked_tags.push(Signal::new(text, &folder, confidence)),
                FolderKind::Fandoms => profile
                    .liked_fandoms
                    .push(Signal::new(text, &folder, confidence)),
                FolderKind::Characters => profile
                    .liked_characters
                    .push(Signal::new(text, &folder, confidence)),
                FolderKind::Relationships => profile
                    .liked_relationships
                    .push(Signal::new(text, &folder, confidence)),
                FolderKind::Dislikes => profile
                    .disliked_tags
                    .push(Signal::new(text, &folder, confidence)),
                FolderKind::Exclusions => profile.exclusions.push(Signal::new(text, &folder, confidence)),
            }
        }
    }
    Ok(profile)
}

fn merge_signals(existing: &mut Vec<Signal>, incoming: &[Signal]) {
    for signal in incoming {
        let key = signal.value.to_ascii_lowercase();
        if let Some(found) = existing.iter_mut().find(|item| item.value.to_ascii_lowercase() == key) {
            found.confidence = found.confidence.max(signal.confidence);
            if !found.source.split(';').any(|part| part == signal.source) {
                found.source.push(';');
                found.source.push_str(&signal.source);
            }
        } else {
            existing.push(signal.clone());
        }
    }
}

/// Merge parsed bookmarks into an existing private file, or create it.
///
/// The file is mode 0600 and gitignored by the repository. Existing signals are
/// never removed; the highest confidence and all provenance sources win.
pub fn load_or_create(path: &Path, parsed: &BookmarkProfile) -> Result<PrivatePreferences> {
    let mut preferences = if path.exists() {
        let text = fs::read_to_string(path)?;
        serde_json::from_str::<PrivatePreferences>(&text)?
    } else {
        PrivatePreferences::from(parsed)
    };
    if preferences.version != PREFERENCE_VERSION {
        return Err(anyhow!(
            "unsupported taste preference version {} (expected {})",
            preferences.version,
            PREFERENCE_VERSION
        ));
    }
    merge_signals(&mut preferences.liked_authors, &parsed.liked_authors);
    merge_signals(&mut preferences.liked_searches, &parsed.liked_searches);
    merge_signals(&mut preferences.liked_tags, &parsed.liked_tags);
    merge_signals(&mut preferences.liked_fandoms, &parsed.liked_fandoms);
    merge_signals(&mut preferences.liked_characters, &parsed.liked_characters);
    merge_signals(&mut preferences.liked_relationships, &parsed.liked_relationships);
    merge_signals(&mut preferences.disliked_tags, &parsed.disliked_tags);
    merge_signals(&mut preferences.exclusions, &parsed.exclusions);
    preferences.updated_at = Utc::now().to_rfc3339();

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_vec_pretty(&preferences)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(preferences)
}
