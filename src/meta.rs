//! Per-page head metadata: robots, canonical, Open Graph, Twitter card.
//!
//! SPEC §6d is the policy. This module is the policy in code, in one place, so a page
//! cannot disagree with the sitemap about whether it is indexable: `robots_for` is what
//! the sitemap generator asks too.
//!
//! The site-wide `noindex` that used to live in `web/index.html` was both R13 and the
//! contradiction with R2 — a blanket tag cannot say "index the landing page and not the
//! 116 433 mirrored work pages". The rule is now per route, and the route is a fact in the
//! boot payload, which is what `render` already has.

use serde_json::Value;

/// What a head says about a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageMeta {
    pub robots: &'static str,
    pub canonical: Option<String>,
    pub og_title: String,
    pub og_description: String,
    pub og_type: &'static str,
}

/// The routes that are this site's own content (SPEC §6d table).
///
/// Returned as paths so the sitemap generator and the robots policy cannot drift: one
/// list, two readers.
pub const INDEXABLE_PATHS: [&str; 10] = [
    "/",
    "/about",
    "/fandoms",
    "/media",
    "/leaderboard",
    "/underrated",
    "/surprise",
    "/mirror",
    // R23: one page that changes once a day and is identical for every visitor — the only
    // computed surface whose address is stable enough to be worth a crawler's visit.
    "/today",
    // R22: /stats is a rendered page now (it was JSON). The JSON still lives at
    // /api/v1/stats; the human page is the one worth indexing.
    "/stats",
];

/// robots for a path. This is the whole policy: anything not indexable is `noindex`.
pub fn robots_for_path(path: &str) -> &'static str {
    let bare = path.split('?').next().unwrap_or(path);
    if INDEXABLE_PATHS.contains(&bare) {
        "index,follow"
    } else if bare == "/recommend" || bare == "/eval" || bare == "/disagree" {
        "noindex,nofollow"
    } else {
        "noindex,follow"
    }
}

/// Build the head for one rendered page from its boot payload.
///
/// `base` is the public origin, so a canonical is absolute — a relative canonical is
/// ignored by some crawlers, and a wrong absolute one attributes the page to another site,
/// so the value comes from config rather than from the `Host` header a proxy could rewrite.
pub fn for_boot(boot: &Value, base: &str, title: &str) -> PageMeta {
    let route = boot.get("route").and_then(|r| r.as_str()).unwrap_or("unknown");
    let base = base.trim_end_matches('/');

    // A page that names its own path wins: the computed lists all share `route: "list"`
    // and only their path says which policy applies.
    if let Some(page) = boot.get("page").and_then(|p| p.as_str()) {
        let robots = robots_for_path(page);
        return PageMeta {
            robots,
            canonical: Some(format!("{base}{page}")),
            og_title: title.to_string(),
            og_description: description_for(route, boot),
            og_type: "website",
        };
    }

    let (path, og_type) = match route {
        "home" => ("/".to_string(), "website"),
        "search" => {
            let q = boot
                .get("q")
                .or_else(|| boot.get("query"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if q.is_empty() {
                ("/search".to_string(), "website")
            } else {
                (format!("/search?q={}", urlencode(q)), "website")
            }
        }
        "work" => {
            let id = boot
                .get("work")
                .and_then(|w| w.get("id"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            (format!("/works/{id}"), "article")
        }
        "tag" => {
            let id = boot
                .get("tag_id")
                .or_else(|| boot.get("tag").and_then(|t| t.get("id")))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            (format!("/tags/{id}"), "website")
        }
        "recommend" => {
            let seed = boot.get("seed").and_then(|v| v.as_str()).unwrap_or("");
            (format!("/recommend?seed={}", urlencode(seed)), "website")
        }
        other => (format!("/{other}"), "website"),
    };

    let robots = robots_for_path(&path);
    PageMeta {
        robots,
        canonical: Some(format!("{base}{path}")),
        og_title: title.to_string(),
        og_description: description_for(route, boot),
        og_type,
    }
}

/// A description that says something about *this* page. A site-wide description on 116 433
/// URLs is how a search result looks like four hundred other search results.
fn description_for(route: &str, boot: &Value) -> String {
    match route {
        "work" => {
            let w = boot.get("work");
            let title = w.and_then(|w| w.get("title")).and_then(|v| v.as_str()).unwrap_or("A work");
            let fandoms: Vec<&str> = w
                .and_then(|w| w.get("fandoms"))
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|f| f.get("name")).filter_map(|n| n.as_str()).collect())
                .unwrap_or_default();
            let words = w.and_then(|w| w.get("words")).and_then(|v| v.as_i64()).unwrap_or(0);
            if fandoms.is_empty() {
                format!("{title} — recommendations from a local snapshot of the Archive of Our Own")
            } else {
                format!(
                    "{title} in {} — {} words. Recommendations from a local snapshot of the Archive of Our Own.",
                    fandoms.join(", "),
                    words
                )
            }
        }
        "search" => {
            let q = boot
                .get("q")
                .or_else(|| boot.get("query"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let n = boot.get("total").and_then(|v| v.as_i64()).unwrap_or(0);
            format!("{n} works matching {q} in Kindred's snapshot of the Archive of Our Own")
        }
        "home" => "A reading companion over a local snapshot of the Archive of Our Own: \
                   recommendations from what readers actually read together."
            .to_string(),
        _ => "Kindred — a reading companion over a local snapshot of the Archive of Our Own"
            .to_string(),
    }
}

/// Percent-encode a query value for a canonical URL. Minimal on purpose: only the
/// characters that would change the URL's meaning.
fn urlencode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The tags themselves, ready to splice into `<head>`.
impl PageMeta {
    pub fn head_tags(&self, base: &str) -> String {
        let base = base.trim_end_matches('/');
        let mut out = String::new();
        out.push_str(&format!("<meta name=\"robots\" content=\"{}\">", self.robots));
        if let Some(c) = &self.canonical {
            out.push_str(&format!("<link rel=\"canonical\" href=\"{}\">", html(c)));
        }
        out.push_str(&format!(
            "<meta property=\"og:site_name\" content=\"Kindred\">\
             <meta property=\"og:type\" content=\"{}\">\
             <meta property=\"og:title\" content=\"{}\">\
             <meta property=\"og:description\" content=\"{}\">",
            self.og_type,
            html(&self.og_title),
            html(&self.og_description)
        ));
        if let Some(c) = &self.canonical {
            out.push_str(&format!("<meta property=\"og:url\" content=\"{}\">", html(c)));
        }
        out.push_str(&format!(
            "<meta name=\"twitter:card\" content=\"summary\">\
             <meta name=\"twitter:title\" content=\"{}\">\
             <meta name=\"twitter:description\" content=\"{}\">",
            html(&self.og_title),
            html(&self.og_description)
        ));
        let _ = base;
        out
    }
}

fn html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_policy_indexes_its_own_surfaces_and_not_the_mirror() {
        for path in INDEXABLE_PATHS {
            assert_eq!(robots_for_path(path), "index,follow", "{path}");
        }
        assert_eq!(robots_for_path("/works/123"), "noindex,follow");
        assert_eq!(robots_for_path("/tags/9"), "noindex,follow");
        assert_eq!(robots_for_path("/search?q=x"), "noindex,follow");
        assert_eq!(robots_for_path("/recommend?seed=ao3_work:1"), "noindex,nofollow");
        // /stats used to be a JSON endpoint and was deliberately left out of the sitemap.
        // R22 made it a rendered page, so the policy followed the page: it is indexable now,
        // and the JSON kept its own address (/api/v1/stats) rather than dragging the human
        // URL out of the policy.
        assert_eq!(robots_for_path("/stats"), "index,follow");
        assert!(INDEXABLE_PATHS.contains(&"/stats"));
        // The per-fandom query surface stays out: a fandom is a query, not a page.
        assert_eq!(robots_for_path("/room?fandom=Naruto"), "noindex,follow");
    }

    #[test]
    fn a_work_page_describes_itself_with_its_fandom_and_length() {
        let boot = json!({
            "route": "work",
            "work": {"id": 7, "title": "A Work", "words": 4200, "fandoms": [{"name": "Naruto"}]}
        });
        let m = for_boot(&boot, "https://kindred.example/", "A Work — Kindred");
        assert!(m.og_description.contains("Naruto"), "{}", m.og_description);
        assert!(m.og_description.contains("4200"), "{}", m.og_description);
        assert_eq!(m.canonical.as_deref(), Some("https://kindred.example/works/7"));
        let tags = m.head_tags("https://kindred.example");
        assert!(tags.contains("rel=\"canonical\""), "{tags}");
        assert!(tags.contains("twitter:card"), "{tags}");
        assert!(tags.contains("og:type\" content=\"article"), "{tags}");
    }

    #[test]
    fn a_query_canonical_is_encoded_so_it_round_trips() {
        let boot = json!({"route": "search", "q": "slow burn & coffee", "total": 3});
        let m = for_boot(&boot, "https://k.example", "Search");
        let c = m.canonical.unwrap();
        assert!(c.contains("slow%20burn%20%26%20coffee"), "{c}");
        assert_eq!(robots_for_path(&c), "noindex,follow");
        assert!(m.og_description.contains('3'), "{}", m.og_description);
    }
}
