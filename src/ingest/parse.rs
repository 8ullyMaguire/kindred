//! AO3 parse facade for Kindred.
//!
//! The HTML grammar now lives in the family `fanfic-scrapers` library as
//! `sites::ao3_detail`. This module keeps only Kindred's own row shape and the
//! two URL builders the ingest binary needs; there is no second selector set
//! here. A drifted copy of the selectors would be the failure mode this
//! adoption exists to remove.

use fanfic_scrapers::sites::ao3_detail::{parse_listing_details, parse_work_detail, Ao3Detail};

/// One work as the mirror stores it. Field names and formats follow `works` in
/// `ao3_metadata.db` — `update_date` is AO3's display format (`14 Nov 2025`), not ISO,
/// because that is what every existing row carries and the port parses it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorkMeta {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub authors: String,
    pub summary: Option<String>,
    pub rating: Option<String>,
    pub word_count: i64,
    pub hits: i64,
    pub kudos: i64,
    pub bookmarks: i64,
    pub chapters: Option<String>,
    pub language: Option<String>,
    pub complete: bool,
    pub update_date: Option<String>,
    /// `(name, tag_type)` with the mirror's plural type names.
    pub tags: Vec<(String, &'static str)>,
}

impl From<Ao3Detail> for WorkMeta {
    fn from(d: Ao3Detail) -> Self {
        Self {
            id: d.id,
            url: d.url,
            title: d.title,
            authors: d.authors,
            summary: d.summary,
            rating: d.rating,
            word_count: d.word_count,
            hits: d.hits,
            kudos: d.kudos,
            bookmarks: d.bookmarks,
            chapters: d.chapters,
            language: d.language,
            complete: d.complete,
            update_date: d.update_date,
            tags: d.tags,
        }
    }
}

/// AO3 paginates with `?page=N` and shows 20 works per page.
pub fn tag_listing_url(tag: &str, page: i64) -> String {
    let slug = tag.replace(' ', "%20");
    format!("https://archiveofourown.org/tags/{slug}/works?page={page}")
}

pub fn work_url(id: i64) -> String {
    format!("https://archiveofourown.org/works/{id}?view_adult=true")
}

pub fn parse_listing(html: &str) -> Vec<WorkMeta> {
    parse_listing_details(html).into_iter().map(Into::into).collect()
}

pub fn parse_work(html: &str, id: i64) -> Option<WorkMeta> {
    parse_work_detail(html, id).map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_keeps_the_mirror_shape() {
        let detail = Ao3Detail {
            id: 7,
            title: "A Title".into(),
            authors: "Someone".into(),
            kudos: 42,
            ..Ao3Detail::default()
        };
        let mapped: WorkMeta = detail.into();
        assert_eq!(mapped.id, 7);
        assert_eq!(mapped.kudos, 42);
        assert_eq!(
            work_url(7),
            "https://archiveofourown.org/works/7?view_adult=true"
        );
    }
}
