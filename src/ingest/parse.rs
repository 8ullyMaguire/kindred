//! HTML → `WorkMeta`, against the AO3 grammar the project already committed to.
//!
//! The selectors are the ones the mission names, because they are the ones AO3 has used
//! for years and the ones the archived harvester used:
//! `li.work.blurb`, `h4.heading`, `ul.tags.commas`, `blockquote.userstuff.summary`,
//! `dl.stats`. A work *page* has a different shape (`h2.title`, `h3.byline`,
//! `dd.<type>.tags`, `dl.stats`) and both are parsed here, because the two callers want
//! different things: a listing walk is how new works arrive over time, and a single-work
//! fetch is how a known work's stats refresh.
//!
//! ## The rule that keeps this honest
//!
//! A selector that stops matching must produce **no row**, not a row full of empty
//! strings. AO3 changing its markup is a fact this code has to survive; silently writing
//! `title: ""` over a real title would be the corpus quietly rotting. Every parse returns
//! `None` when the mandatory fields are absent, and the caller counts that as a failure.

use scraper::{ElementRef, Html, Selector};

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
    /// `(name, tag_type)` with the mirror's plural type names:
    /// `warnings`, `relationships`, `characters`, `fandoms`, `freeforms`,
    /// `categories`, `ratings`.
    pub tags: Vec<(String, &'static str)>,
}

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("static selector")
}

fn text_of(el: &ElementRef) -> String {
    el.text().collect::<String>().trim().to_string()
}

/// `1,234` → `1234`. AO3 writes thousands separators in every stat.
fn number(s: &str) -> i64 {
    let cleaned: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    cleaned.parse().unwrap_or(0)
}

/// The id out of `/works/123456` or `/works/123456/chapters/789`.
fn work_id_from_href(href: &str) -> Option<i64> {
    let rest = href.split("/works/").nth(1)?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Parse a listing page (`/tags/<tag>/works?page=N`, `/works?…`), returning every blurb.
pub fn parse_listing(html: &str) -> Vec<WorkMeta> {
    let doc = Html::parse_document(html);
    let blurb = sel("li.work.blurb");
    doc.select(&blurb)
        .filter_map(|el| parse_blurb(&el))
        .collect()
}

fn parse_blurb(el: &ElementRef) -> Option<WorkMeta> {
    let link = el.select(&sel("h4.heading a")).next()?;
    let href = link.value().attr("href").unwrap_or_default();
    let id = work_id_from_href(href)?;
    let title = text_of(&link);
    if title.is_empty() {
        return None;
    }

    // `<h4 class="heading"><a …>Title</a> by <a rel="author">Name</a>, …</h4>`
    let authors: Vec<String> = el
        .select(&sel("h4.heading a[rel=author]"))
        .map(|a| text_of(&a))
        .filter(|s| !s.is_empty())
        .collect();
    let authors = if authors.is_empty() {
        // Anonymous works carry no author link at all; the mirror stores the literal
        // word rather than an empty string so the author filter has something to match.
        "Anonymous".to_string()
    } else {
        authors.join(", ")
    };

    let summary = el
        .select(&sel("blockquote.userstuff.summary"))
        .next()
        .map(|b| b.inner_html().trim().to_string())
        .filter(|s| !s.is_empty());

    let rating = el
        .select(&sel("ul.required-tags li span.text"))
        .next()
        .map(|s| text_of(&s))
        .filter(|s| !s.is_empty());

    let complete = el
        .select(&sel("ul.required-tags li a.complete-yes"))
        .next()
        .is_some();

    let update_date = el
        .select(&sel("p.datetime"))
        .next()
        .map(|p| text_of(&p))
        .filter(|s| !s.is_empty());

    let mut meta = WorkMeta {
        id,
        url: format!("https://archiveofourown.org/works/{id}"),
        title,
        authors,
        summary,
        rating,
        complete,
        update_date,
        ..Default::default()
    };
    fill_stats(el, &mut meta);
    meta.tags = collect_tags(el, "ul.tags.commas li");
    if meta.tags.is_empty() {
        // A blurb with no tags at all is the shape of a throttled or partial page.
        return None;
    }
    Some(meta)
}

/// Parse a single work page (`/works/<id>`).
pub fn parse_work(html: &str, id: i64) -> Option<WorkMeta> {
    let doc = Html::parse_document(html);

    let title = doc
        .select(&sel("h2.title"))
        .next()
        .map(|e| text_of(&e))
        .filter(|s| !s.is_empty())?;

    let authors: Vec<String> = doc
        .select(&sel("h3.byline a[rel=author]"))
        .map(|a| text_of(&a))
        .filter(|s| !s.is_empty())
        .collect();
    let authors = if authors.is_empty() {
        "Anonymous".to_string()
    } else {
        authors.join(", ")
    };

    let summary = doc
        .select(&sel("div.summary blockquote.userstuff"))
        .next()
        .map(|b| b.inner_html().trim().to_string())
        .filter(|s| !s.is_empty());

    // The work page groups tags by type in `dd.<type>.tags`, which is cleaner than the
    // blurb's one flat list and is the reason both parsers exist.
    let mut tags: Vec<(String, &'static str)> = Vec::new();
    for (class, kind) in [
        ("warning", "warnings"),
        ("relationship", "relationships"),
        ("character", "characters"),
        ("fandom", "fandoms"),
        ("freeform", "freeforms"),
    ] {
        let s = sel(&format!("dd.{class}.tags a.tag"));
        for a in doc.select(&s) {
            let name = text_of(&a);
            if !name.is_empty() {
                tags.push((name, kind));
            }
        }
    }
    if tags.is_empty() {
        return None;
    }

    // Rating and category live in `dd.rating.tags` / `dd.category.tags`.
    let mut rating = None;
    for (class, kind) in [("rating", "ratings"), ("category", "categories")] {
        let s = sel(&format!("dd.{class}.tags a.tag"));
        for a in doc.select(&s) {
            let name = text_of(&a);
            if name.is_empty() {
                continue;
            }
            if kind == "ratings" && rating.is_none() {
                rating = Some(name.clone());
            }
            tags.push((name, kind));
        }
    }

    let complete = doc
        .select(&sel("dd.chapters"))
        .next()
        .map(|dd| {
            let t = text_of(&dd);
            let (posted, total) = t.split_once('/').unwrap_or((t.as_str(), "?"));
            total.trim() != "?" && posted.trim() == total.trim()
        })
        .unwrap_or(false);

    let update_date = doc
        .select(&sel("dd.status"))
        .next()
        .map(|dd| text_of(&dd))
        .and_then(|t| {
            // "Updated: 2025-11-14" / "Published: 2024-01-02"
            t.split_once(':').map(|(_, d)| d.trim().to_string())
        })
        .filter(|s| !s.is_empty());

    let mut meta = WorkMeta {
        id,
        url: format!("https://archiveofourown.org/works/{id}"),
        title,
        authors,
        summary,
        rating,
        complete,
        update_date,
        tags,
        ..Default::default()
    };
    fill_stats_doc(&doc, &mut meta);
    Some(meta)
}

const STAT_CLASSES: [(&str, Slot); 6] = [
    ("language", Slot::Language),
    ("words", Slot::Words),
    ("chapters", Slot::Chapters),
    ("kudos", Slot::Kudos),
    ("bookmarks", Slot::Bookmarks),
    ("hits", Slot::Hits),
];

/// Pull the `dl.stats` block out of a blurb element.
fn fill_stats(el: &ElementRef, meta: &mut WorkMeta) {
    for (class, slot) in STAT_CLASSES {
        let s = sel(&format!("dl.stats dd.{class}"));
        if let Some(dd) = el.select(&s).next() {
            apply_stat(slot, &text_of(&dd), meta);
        }
    }
}

/// The same block out of a whole document (a work page).
fn fill_stats_doc(doc: &Html, meta: &mut WorkMeta) {
    for (class, slot) in STAT_CLASSES {
        let s = sel(&format!("dl.stats dd.{class}"));
        if let Some(dd) = doc.select(&s).next() {
            apply_stat(slot, &text_of(&dd), meta);
        }
    }
}

/// An absent `<dd>` leaves the field alone rather than zeroing it — a page without a
/// kudos cell is a page that did not render one, not a work with no kudos.
fn apply_stat(slot: Slot, text: &str, meta: &mut WorkMeta) {
    if text.is_empty() {
        return;
    }
    match slot {
        Slot::Language => meta.language = Some(text.to_string()),
        Slot::Words => meta.word_count = number(text),
        Slot::Chapters => meta.chapters = Some(text.to_string()),
        Slot::Kudos => meta.kudos = number(text),
        Slot::Bookmarks => meta.bookmarks = number(text),
        Slot::Hits => meta.hits = number(text),
    }
}

#[derive(Clone, Copy)]
enum Slot {
    Language,
    Words,
    Chapters,
    Kudos,
    Bookmarks,
    Hits,
}

fn collect_tags(el: &ElementRef, scope: &str) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    for li in el.select(&sel(scope)) {
        let class = li.value().attr("class").unwrap_or_default();
        let kind = if class.contains("warnings") {
            "warnings"
        } else if class.contains("relationships") {
            "relationships"
        } else if class.contains("characters") {
            "characters"
        } else if class.contains("fandoms") {
            "fandoms"
        } else if class.contains("freeforms") {
            "freeforms"
        } else {
            continue;
        };
        for a in li.select(&sel("a.tag")) {
            let name = text_of(&a);
            if !name.is_empty() {
                out.push((name, kind));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLURB: &str = r#"
<ul class="work index group">
<li id="work_1" class="work blurb group" role="article">
  <div class="header module">
    <h4 class="heading">
      <a href="/works/1">A Title, With a Comma</a> by
      <a rel="author" href="/users/Someone">Someone</a>,
      <a rel="author" href="/users/Else">Else</a>
    </h4>
    <h5 class="fandoms heading"><a class="tag" href="/tags/F">Fandom</a></h5>
    <p class="datetime">14 Nov 2025</p>
    <ul class="required-tags">
      <li><a class="rating-mature"><span class="text">Mature</span></a></li>
      <li><a class="complete-no"><span class="text">Work in Progress</span></a></li>
    </ul>
  </div>
  <ul class="tags commas">
    <li class="warnings"><a class="tag" href="/tags/W">Graphic Depictions Of Violence</a></li>
    <li class="relationships"><a class="tag" href="/tags/R">A/B</a></li>
    <li class="characters"><a class="tag" href="/tags/C">Someone</a></li>
    <li class="freeforms"><a class="tag" href="/tags/T">Slow Burn</a></li>
  </ul>
  <blockquote class="userstuff summary"><p>It begins.</p></blockquote>
  <dl class="stats">
    <dt class="language">Language:</dt><dd class="language">English</dd>
    <dt class="words">Words:</dt><dd class="words">1,234</dd>
    <dt class="chapters">Chapters:</dt><dd class="chapters">3/?</dd>
    <dt class="kudos">Kudos:</dt><dd class="kudos">45</dd>
    <dt class="bookmarks">Bookmarks:</dt><dd class="bookmarks">6</dd>
    <dt class="hits">Hits:</dt><dd class="hits">789</dd>
  </dl>
</li>
</ul>"#;

    #[test]
    fn parses_a_blurb_into_the_mirror_shape() {
        let rows = parse_listing(BLURB);
        assert_eq!(rows.len(), 1, "one blurb");
        let w = &rows[0];
        assert_eq!(w.id, 1);
        assert_eq!(w.title, "A Title, With a Comma");
        assert_eq!(w.authors, "Someone, Else");
        assert_eq!(w.word_count, 1234);
        assert_eq!(w.kudos, 45);
        assert_eq!(w.bookmarks, 6);
        assert_eq!(w.hits, 789);
        assert_eq!(w.chapters.as_deref(), Some("3/?"));
        assert_eq!(w.language.as_deref(), Some("English"));
        assert_eq!(w.rating.as_deref(), Some("Mature"));
        assert!(!w.complete, "complete-no");
        assert_eq!(w.update_date.as_deref(), Some("14 Nov 2025"));
        assert!(w.summary.as_deref().unwrap_or("").contains("It begins"));
        assert_eq!(w.tags.len(), 4);
        assert!(w.tags.contains(&("Slow Burn".to_string(), "freeforms")));
        assert!(w.tags.contains(&("A/B".to_string(), "relationships")));
    }

    #[test]
    fn a_page_without_blurbs_yields_no_rows_rather_than_empty_ones() {
        assert!(parse_listing("<html><body><p>Error</p></body></html>").is_empty());
        assert!(parse_work("<html></html>", 5).is_none());
    }

    #[test]
    fn numbers_survive_thousands_separators_and_junk() {
        assert_eq!(number("1,234,567"), 1234567);
        assert_eq!(number(" 42 "), 42);
        assert_eq!(number("—"), 0);
    }

    #[test]
    fn ids_come_out_of_work_and_chapter_urls() {
        assert_eq!(work_id_from_href("/works/123456"), Some(123456));
        assert_eq!(work_id_from_href("/works/123456/chapters/9"), Some(123456));
        assert_eq!(work_id_from_href("/tags/foo"), None);
    }

    #[test]
    fn an_anonymous_work_keeps_the_word_rather_than_an_empty_author() {
        let html = BLURB.replace(
            r#"<a rel="author" href="/users/Someone">Someone</a>,
      <a rel="author" href="/users/Else">Else</a>"#,
            "",
        );
        let rows = parse_listing(&html);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].authors, "Anonymous");
    }
}
