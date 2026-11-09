use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::engine::{card_from, Engine, RecReq};
use crate::error::{AppError, AppResult};
use crate::model::{display_tag_name, TagId, WorkCard, WorkFull, WorkId};
use crate::pages::{
    blocking, cards_to_ssr, engine, error_page, esc, page_allowed, page_charge, render,
};
use crate::AppState;

/// P1 routes. The shape is the same as `pages.rs`: build the boot payload, build
/// the server-rendered first paint, hand both to `render`.
pub fn router() -> Router<SharedState> {
    Router::new()
        .route("/neighbours", get(neighbours_page))
        .route("/disagree", get(disagree_page))
        .route("/underrated", get(underrated_page))
        .route("/surprise", get(surprise_page))
        .route("/today", get(today_page))
        .route("/room", get(room_page))
        .route("/path/{id}", get(path_page))
        .route("/path", get(path_form))
        .route("/author", get(author_page))
        .route("/authors/similar", get(similar_authors_json))
        .route("/feed/tags/{file}", get(feed_tag))
        .route("/feed/seed", get(feed_seed))
        .route("/feed/shelf/{name}", get(feed_shelf))
        .route("/feed.opml", get(feed_opml))
        .route("/stats", get(stats_page))
        .route("/opposing", get(opposing_page))
        .route("/mix", get(mix_page))
        .route("/media", get(media_index))
        .route("/media/{media}/fandoms", get(media_fandoms))
        .route("/themes", get(themes_page))
        .route("/themes/{id}", get(theme_page))
        .route("/leaderboard", get(leaderboard_page))
        .route("/rank/{id}", get(rank_page))
        .route("/eval", get(eval_page))
        .route("/mirror", get(mirror_page))
        .route("/api/v1/arena/leaderboard", get(leaderboard_json))
        .route("/api/v1/arena/rank/{id}", get(rank_json))
        .route("/api/v1/authors/similar", get(similar_authors_json))
        .route("/api/v1/taste", get(not_ported_json))
        .route("/arena/vote", get(arena_vote_page).post(arena_vote_submit))
        .route("/arena", get(arena_page))
        .route("/algo", get(not_ported))
        .route("/my-ranking", get(not_ported))
        .route("/skipped", get(not_ported))
        .route("/choose", get(not_ported))
        .route("/related", get(not_ported))
        .route("/new", get(not_ported))
        .route("/block", get(not_ported))
        .route("/profiles", get(not_ported))
        .route("/profile", get(not_ported))
        .route("/crawl", get(not_ported))
}

// ------------------------------------------------------------------ helpers

fn cards_from(corpus: &crate::corpus::Corpus, works: &[WorkFull]) -> AppResult<Vec<WorkCard>> {
    let ids: Vec<i64> = works.iter().map(|w| w.lite.id).collect();
    let tags = corpus.tags_for_works(&ids)?;
    Ok(works
        .iter()
        .map(|w| {
            card_from(
                &w.lite,
                tags.get(&w.lite.id).cloned().unwrap_or_default(),
                w.summary.clone(),
            )
        })
        .collect())
}


/// Server-rendered block list. Without it a blocks-only page has no HTML until
/// the client hydrates — which is a blank page for a reader with JS off, and a
/// link-free page for anything that reads HTML instead of running it.
fn blocks_ssr(blocks: &Value) -> String {
    let mut out = String::new();
    let Some(list) = blocks.as_array() else { return out };
    for block in list {
        out.push_str("<section class=\"list-block\">");
        if let Some(h) = block["heading"].as_str() {
            out.push_str(&format!("<h3 class=\"heading\">{}</h3>", esc(h)));
        }
        let rows = block["rows"].as_array().cloned().unwrap_or_default();
        if rows.is_empty() {
            out.push_str("<p class=\"muted\" data-empty>Nothing to list here yet.</p>");
        } else {
            out.push_str("<dl class=\"stats-list\">");
            for row in rows {
                let label = row["label"].as_str().unwrap_or("");
                out.push_str("<div class=\"stats-list__row\"><dt>");
                match row["href"].as_str() {
                    Some(href) if !href.is_empty() => {
                        out.push_str(&format!("<a href=\"{}\">{}</a>", esc(href), esc(label)))
                    }
                    _ => out.push_str(&esc(label)),
                }
                out.push_str("</dt>");
                if let Some(note) = row["note"].as_str() {
                    if !note.is_empty() {
                        out.push_str(&format!("<dd>{}</dd>", esc(note)));
                    }
                }
                out.push_str("</div>");
            }
            out.push_str("</dl>");
        }
        out.push_str("</section>");
    }
    out
}

fn list_boot(route: &str, title: &str, lede: &str) -> Value {
    json!({
        "route": "list",
        // The path itself, because every computed list shares `route: "list"` and the
        // findability policy (SPEC §6d) is per path: without this, /media and /leaderboard
        // were indistinguishable and both fell through to the conservative default.
        "page": format!("/{route}"),
        "kind": route,
        "title": title,
        "lede": lede,
        "blocks": [],
        "cards": [],
        "note": null,
    })
}

fn no_state() -> String {
    "This page reads the recommender's own state (votes, eval runs, tag families), \
     which is not configured on this server. The mirror pages still work."
        .to_string()
}


// ------------------------------------------------------------------- disagree
//
// Two algorithms, one seed, one screen: where do they disagree, and by how much.
//
// This is the honest form of "pick an algorithm": the menus say what each one is
// for, and this page shows what the choice actually costs on the work you are
// looking at. A rank gap of 30 on one work is a design decision moving; a gap of 2
// is noise with a label.
async fn disagree_page(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let seed_raw = q.get("seed").cloned().unwrap_or_default();
    let a_name = q
        .get("a")
        .cloned()
        .unwrap_or_else(|| "overlap".to_string());
    let b_name = q
        .get("b")
        .cloned()
        .unwrap_or_else(|| "canon".to_string());
    let n: usize = q.get("n").and_then(|v| v.parse().ok()).unwrap_or(40).clamp(5, 100);

    let payload = blocking(state.clone(), move |s| {
        let eng = engine(s)?;
        let mut boot = list_boot(
            "disagree",
            "Where two algorithms disagree",
            "Both lists come from the same candidate pool, so every difference here \
             is the weights doing the talking — not a different set of works.",
        );
        if seed_raw.trim().is_empty() {
            boot["note"] = json!("Name a work to compare two algorithms on it.");
            return Ok(boot);
        }
        let id = eng
            .index
            .work_for_url_or_id(&seed_raw)
            .ok_or_else(|| AppError::InvalidSeed(seed_raw.clone()))?;

        let run = |algo: &str| -> AppResult<Vec<(WorkId, String)>> {
            let req = RecReq::new(n, s.cfg.pool_cap as usize, s.cfg.tune.clone())
                .with_algo(Some(algo.to_string()))
                // /disagree compares two algorithms on one seed; both lean the same amount,
                // so the comparison stays about the algorithms.
                .with_gravity(Some(s.cfg.gravity))
                .with_embed(Some(s.cfg.embed_weight))
                .with_floors(s.cfg.parsed_floors.clone());
            let rec = eng.recommend(id, &req)?;
            Ok(rec
                .items
                .iter()
                .map(|i| (i.card.id, i.card.title.clone()))
                .collect())
        };
        let list_a = run(&a_name)?;
        let list_b = run(&b_name)?;

        let mut rank_a: HashMap<WorkId, usize> = HashMap::new();
        let mut rank_b: HashMap<WorkId, usize> = HashMap::new();
        let mut titles: HashMap<WorkId, String> = HashMap::new();
        for (i, (w, t)) in list_a.iter().enumerate() {
            rank_a.insert(*w, i + 1);
            titles.insert(*w, t.clone());
        }
        for (i, (w, t)) in list_b.iter().enumerate() {
            rank_b.insert(*w, i + 1);
            titles.insert(*w, t.clone());
        }

        // A work in one list and not the other is the strongest disagreement there
        // is: it is not a rank shift, it is a different recommendation.
        let mut rows: Vec<(i64, WorkId, usize, usize)> = Vec::new();
        let mut seen: HashSet<WorkId> = HashSet::new();
        for (w, _) in list_a.iter().chain(list_b.iter()) {
            if !seen.insert(*w) {
                continue;
            }
            let ra = rank_a.get(w).copied().unwrap_or(0);
            let rb = rank_b.get(w).copied().unwrap_or(0);
            let gap = ra as i64 - rb as i64;
            rows.push((gap.abs(), *w, ra, rb));
        }
        rows.sort_by(|x, y| y.0.cmp(&x.0).then(y.2.min(y.3).cmp(&x.2.min(x.3))));
        rows.truncate(n);

        let blocks: Vec<Value> = vec![json!({
            "heading": format!("{a_name} vs {b_name}"),
            "rows": rows.iter().map(|(_, w, ra, rb)| {
                let title = titles.get(w).cloned().unwrap_or_else(|| format!("work {w}"));
                let pos = |r: usize| if r == 0 { "absent".to_string() } else { format!("#{r}") };
                json!({
                    "label": title,
                    "href": format!("/works/{w}"),
                    "note": format!("{a_name} {} · {b_name} {} · gap {}", pos(*ra), pos(*rb), (*ra as i64 - *rb as i64).abs()),
                    "value": (*ra as i64 - *rb as i64).abs(),
                })
            }).collect::<Vec<Value>>(),
        })];
        let only_a = rank_a.keys().filter(|w| !rank_b.contains_key(*w)).count();
        let only_b = rank_b.keys().filter(|w| !rank_a.contains_key(*w)).count();
        boot["blocks"] = json!(blocks);
        boot["meta"] = json!({
            "seed": id,
            "a": a_name,
            "b": b_name,
            "n": n,
            "only_in_a": only_a,
            "only_in_b": only_b,
            "shared": rank_a.keys().filter(|w| rank_b.contains_key(*w)).count(),
        });
        Ok(boot)
    })
    .await;

    match payload {
        Ok(boot) => {
            let ssr = blocks_ssr(&boot["blocks"]);
            render(&state, "Algorithm disagreement — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

// ------------------------------------------------------------------ neighbours

async fn neighbours_page(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let tag = q.get("tag").cloned().unwrap_or_default();
    let repel = matches!(q.get("mode").map(|m| m.as_str()), Some("repel") | Some("apart"));
    let n: usize = q.get("n").and_then(|v| v.parse().ok()).unwrap_or(40).clamp(5, 200);
    let min_support: u32 = q
        .get("min")
        .and_then(|v| v.parse().ok())
        .unwrap_or(200)
        .clamp(20, 100_000);
    let tag_for_work = tag.clone();
    // The sidecar is 10 MB and loads in milliseconds; only a MISSING matrix needs
    // a build. Trying the cheap path first means the first visitor after a
    // restart sees data instead of a "computing" notice that is not true.
    if state.assoc.get().is_none() && !load_assoc_inline(&state) {
        ensure_assoc(&state);
    }
    let payload = blocking(state.clone(), move |s| {
        let index = s.index().ok_or(AppError::Warming)?;
        let mut boot = list_boot(
            "neighbours",
            "Tag neighbours",
            "Lift is how many times more often two tags share a work than chance \
             would produce: 2.0 is twice as often, 0.1 is a tenth. Sorted by the \
             statistic, never by the raw count — a raw count mostly measures how \
             popular both tags are.",
        );
        boot["query"] = json!(tag_for_work);
        boot["seed_mode"] = json!(if repel { "repel" } else { "together" });
        if tag_for_work.trim().is_empty() {
            boot["note"] = json!("Name a tag to see what it keeps company with.");
            return Ok(boot);
        }
        let Some((tag_id, name)) = s.corpus.tag_by_name(tag_for_work.trim())? else {
            boot["note"] = json!(format!("No tag named “{}” is in this mirror.", tag_for_work.trim()));
            return Ok(boot);
        };

        let n_works = index.total_works as f64;
        let a = index.df(tag_id) as f64;
        if a <= 0.0 {
            boot["note"] = json!("This tag carries no works.");
            return Ok(boot);
        }

        // Candidates: the head (tags with ≥200 works), counted over the whole
        // mirror by the prebuilt matrix. No SQL on the request path.
        let Some(matrix) = s.assoc.get() else {
            boot["title"] = json!(format!("Tags near {name}"));
            boot["note"] = json!(
                "The association matrix is being computed for the first time on this \
                 mirror. It is one pass over every tag assignment (a few minutes on a \
                 loaded host, seconds on an idle one); reload this page shortly."
            );
            boot["meta"] = json!({ "computing": true, "seed_support": a as u32 });
            return Ok(boot);
        };

        let mut scored: Vec<(f64, u32, u32, f64)> = Vec::new();
        for (other, support) in &matrix.head {
            if *other == tag_id || *support < min_support {
                continue;
            }
            let b = *support as f64;
            let expected = a * b / n_works;
            if expected < 1.0 {
                // Less than one shared work expected: the ratio would be noise.
                continue;
            }
            let co = matrix.co(tag_id, *other) as f64;
            scored.push((co / expected, co as u32, *other, expected));
        }
        if repel {
            // Zeros first, and among them the ones with the biggest expectation:
            // "popular, and never with this" is the claim worth showing.
            scored.sort_by(|x, y| {
                x.0.partial_cmp(&y.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(
                        y.3.partial_cmp(&x.3)
                            .unwrap_or(std::cmp::Ordering::Equal),
                    )
            });
        } else {
            scored.sort_by(|x, y| {
                y.0.partial_cmp(&x.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(
                        y.3.partial_cmp(&x.3)
                            .unwrap_or(std::cmp::Ordering::Equal),
                    )
            });
        }
        // A tag's kind is what separates "these are different shelves" from
        // "these repel each other". Take a wider cut in repel mode so the type
        // rule can promote a same-kind row that lift alone would have buried,
        // then order by kind first: a cross-kind zero must never outrank a
        // same-kind one.
        scored.truncate(if repel { (n * 3).min(scored.len()) } else { n.min(scored.len()) });

        let mut ids: Vec<TagId> = Vec::with_capacity(scored.len() + 1);
        ids.push(tag_id);
        ids.extend(scored.iter().map(|r| r.2));
        let types = s.corpus.tag_types(&ids)?;
        let seed_type = types
            .get(&tag_id)
            .cloned()
            .unwrap_or_else(|| "unknown".to_string());

        let seed_partners = if repel {
            top_partners(&matrix, tag_id, a, n_works, 20)
        } else {
            HashSet::new()
        };

        let mut same: Vec<(Value, u32, f64, String)> = Vec::new();
        let mut cross: Vec<Value> = Vec::new();
        for (lift, co, other, expected) in scored.iter() {
            let Some(tag_name) = index.tag_name(*other) else {
                continue;
            };
            let ty = types
                .get(other)
                .cloned()
                .unwrap_or_else(|| "unknown".to_string());
            let matches = ty == seed_type;
            // Lift stays the headline because it is the number a reader can hold
            // in their head; NPMI, G² and the shrunken lift keep it honest.
            let st = crate::assoc_stats::stats(*co, a, index.df(*other) as f64, n_works);
            let mut note = if *co > 0 {
                format!("lift {:.2}× · {co} together · {expected:.1} expected", st.lift)
            } else {
                format!("never together · {expected:.1} expected by chance")
            };
            if st.underpowered {
                note.push_str(&format!(" · under-powered (G² {:.1})", st.g2));
            } else {
                note.push_str(&format!(" · NPMI {:.2}", st.npmi));
            }
            if *co > 0 && (*co as f64) < 20.0 {
                note.push_str(&format!(" · shrunken {:.2}×", st.shrunk));
            }
            let row = json!({
                "label": display_tag_name(tag_name),
                "href": format!("/tags/{other}"),
                "type": ty,
                "note": note,
                "value": lift,
            });
            if !repel || matches {
                same.push((row, *co, *expected, ty));
            } else {
                cross.push(row);
            }
        }
        same.truncate(n);
        cross.truncate(n / 2 + 1);

        // What a zero means depends on the kind of tag, and this is the whole
        // point of W1. A fandom tag is confined to its own fandom by
        // construction: BTS never co-occurring with Batman means nobody wrote the
        // crossover, not that readers avoid one of them. A freeform like "Huge
        // Cock" never appearing on a slow burn is a different statement — those
        // are generic vocabulary used across the whole corpus, so a zero against
        // a well-supported tag is avoidance. Characters and relationships behave
        // like fandoms (their works are a fandom's cast).
        let same: Vec<Value> = same
            .into_iter()
            .map(|(mut row, co, expected, ty)| {
                if repel {
                    let other = row["href"]
                        .as_str()
                        .and_then(|h| h.rsplit('/').next())
                        .and_then(|id| id.parse::<TagId>().ok());
                    let overlap = other
                        .map(|o| {
                            top_partners(&matrix, o, index.df(o) as f64, n_works, 20)
                                .iter()
                                .any(|p| seed_partners.contains(p))
                        })
                        .unwrap_or(false);
                    let verdict = verdict_of(co, expected, overlap, &ty, &seed_type);
                    row["verdict"] = json!(verdict);
                }
                row
            })
            .collect();

        let mut blocks: Vec<Value> = Vec::new();
        if !same.is_empty() {
            blocks.push(json!({
                "heading": if repel {
                    format!("Tags that avoid {name} — same kind ({seed_type})")
                } else {
                    format!("Together with {name}")
                },
                "rows": same,
            }));
        }
        if repel && !cross.is_empty() {
            blocks.push(json!({
                "heading": "Different kind of tag — a different shelf, not opposition",
                "rows": cross,
            }));
        }
        boot["title"] = json!(if repel {
            format!("Tags that avoid {name}")
        } else {
            format!("Tags near {name}")
        });
        boot["blocks"] = json!(blocks);
        boot["meta"] = json!({
            "seed_support": a as u32,
            "seed_type": seed_type,
            "mirror_works": index.total_works,
            "min_support": min_support,
            "basis": "full mirror",
            "matrix_tags": matrix.head.len(),
            "matrix_built": matrix.built_at,
            "same_kind_rows": same.len(),
            "other_kind_rows": cross.len(),
        });
        boot["note"] = json!(format!(
            "Counted over all {} works. A tag's kind — fandom, character, relationship, \
             freeform, warning — decides what a missing co-occurrence means: two tags of \
             the same kind that never meet are opposition, two of different kinds are \
             simply different shelves. Zeros are real absences in this mirror, not \
             sampling gaps, and a row labelled “different shelf” is not evidence of \
             opposed taste.",
            index.total_works
        ));
        if rows_empty(&boot) {
            boot["note"] = json!(format!(
                "Nothing above {min_support} works has a meaningful expected overlap with this tag."
            ));
        }
        // A7: when the tag IS a fandom, the co-occurrence rows answer a corpus question. The
        // verdict below answers the taste question — do these two fandoms' readers want the
        // same kind of story — from the freeform vocabulary, which is where taste lives.
        if let Some(edges) = s.fandom_edges.as_deref() {
            if let Some(key) = edges
                .fandoms
                .keys()
                .find(|k| k.eq_ignore_ascii_case(name.trim()))
            {
                let f = &edges.fandoms[key];
                boot["fandom_verdict"] = json!({
                    "fandom": key,
                    "works": f.works,
                    "features": edges.features,
                    "tagged_works": edges.tagged_works,
                    "mirror": edges.mirror,
                    "alike": f.alike,
                    "apart": f.apart,
                });
            }
        }
        Ok(boot)
    })
    .await;

    match payload {
        Ok(boot) => {
            let mut ssr = blocks_ssr(&boot["blocks"]);
            ssr.push_str(&fandom_verdict_ssr(&boot["fandom_verdict"]));
            render(&state, "Tag neighbours — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

/// The fandom-level verdict, in two lists and one sentence that names the cosine.
///
/// Printed only when the sidecar has this fandom: a missing sidecar means "not computed", and
/// a made-up number would be worse than a missing section.
fn fandom_verdict_ssr(v: &Value) -> String {
    let Some(name) = v.get("fandom").and_then(|n| n.as_str()) else {
        return String::new();
    };
    let works = v.get("works").and_then(|w| w.as_u64()).unwrap_or(0);
    let features = v.get("features").and_then(|f| f.as_u64()).unwrap_or(0);
    let tagged = v.get("tagged_works").and_then(|t| t.as_u64()).unwrap_or(0);
    let mut out = String::new();
    out.push_str(&format!(
        "<section class=\"fandom-verdict\" data-fandom-verdict=\"{}\" aria-labelledby=\"fv-head\">",
        esc(name)
    ));
    out.push_str(&format!(
        "<h2 id=\"fv-head\">What {name} readers want</h2>\n<p class=\"note\">\
         Rolled up from the freeform tags of {works} works in {name} against {features} head \
         freeforms. Two fandoms that never meet in a single work can still want the same \
         things, and two that always meet can want opposite things — this is the second \
         question, and the rows above are the first. Coverage is honest, not complete: only \
         {tagged} works in this mirror carry a fandom tag at all, so this verdict speaks about \
         those and not about the other works on the site.</p>\n"
    ));
    for (key, heading) in [("alike", "Wants the same things"), ("apart", "Shares the vocabulary, spends it differently")] {
        let Some(rows) = v.get(key).and_then(|r| r.as_array()) else { continue };
        if rows.is_empty() {
            continue;
        }
        out.push_str(&format!("<h3>{heading}</h3>\n<ul class=\"verdict\">\n"));
        for row in rows {
            let Some(pair) = row.as_array() else { continue };
            let fname = pair.first().and_then(|n| n.as_str()).unwrap_or("");
            let cos = pair.get(1).and_then(|c| c.as_f64()).unwrap_or(0.0);
            out.push_str(&format!(
                "<li data-cosine=\"{cos:.3}\"><a href=\"/neighbours?tag={}\">{}</a> \
                 <span class=\"cos\">cosine {cos:.2} — {}</span></li>\n",
                esc(&fname.replace(' ', "%20")),
                esc(fname),
                crate::fandoms::Edges::verdict(cos)
            ));
        }
        out.push_str("</ul>\n");
    }
    out.push_str("</section>");
    out
}



/// What a missing co-occurrence means, which depends on the kind of tag.
///
/// A fandom tag is confined to its own works by construction: BTS never meeting
/// Batman means nobody wrote the crossover, not that readers avoid one of them.
/// A freeform like "Huge Cock" never appearing on a slow burn is a different
/// statement — those are generic vocabulary used across the whole corpus, so a
/// zero against a well-supported tag is avoidance. Characters and relationships
/// behave like fandoms (their works are a fandom's cast).
pub fn verdict_of(
    co: u32,
    expected: f64,
    readers_overlap: bool,
    ty: &str,
    seed_ty: &str,
) -> &'static str {
    let confined = |t: &str| matches!(t, "fandoms" | "characters" | "relationships");
    if co > 0 {
        // They do meet, just less often than chance would produce.
        "opposed"
    } else if readers_overlap {
        // No shared works, but the same neighbours keep company with both: the
        // readers overlap even though the tags do not. Repulsion with evidence.
        "opposed"
    } else if confined(ty) || confined(seed_ty) {
        "different shelf"
    } else if expected >= 5.0 {
        "opposed"
    } else {
        "different shelf"
    }
}

/// The `k` tags that most strongly keep company with `id`: lift ≥ 2 over at
/// least five shared works. Used to tell "these two repel" from "these two are
/// on different shelves" — if two tags share no partners, no reader group
/// connects them and a zero is geography, not taste.
fn top_partners(
    m: &crate::assoc::HeadMatrix,
    id: TagId,
    support: f64,
    n_works: f64,
    k: usize,
) -> HashSet<TagId> {
    let mut v: Vec<(f64, TagId)> = Vec::new();
    for (other, s) in &m.head {
        if *other == id {
            continue;
        }
        let co = m.co(id, *other) as f64;
        if co < 5.0 {
            continue;
        }
        let expected = support * (*s as f64) / n_works;
        if expected <= 0.0 {
            continue;
        }
        let lift = co / expected;
        if lift < 2.0 {
            continue;
        }
        v.push((lift, *other));
    }
    v.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    v.truncate(k);
    v.into_iter().map(|(_, t)| t).collect()
}

/// Load the sidecar in-line (10 MB, milliseconds). Returns false when it is
/// missing or stale, which is the only case that justifies a wait.
fn load_assoc_inline(state: &Arc<AppState>) -> bool {
    let Some(index) = state.index() else {
        return false;
    };
    let head = index.head_tags(crate::assoc::HEAD_MIN_SUPPORT);
    let (len, works, max_id) = (index.corpus_len, index.corpus_works, index.corpus_max_id);
    match crate::assoc::load(&state.cfg.cache_file, &head, len, works, max_id) {
        Ok(Some(m)) => {
            tracing::info!(tags = m.head.len(), "association matrix loaded from sidecar");
            state.assoc.set(m);
            true
        }
        _ => false,
    }
}

/// Start the one-time association build if nobody has. Runs on a plain thread:
/// the request that triggers it returns immediately with an explanation rather
/// than holding a connection for minutes.
fn ensure_assoc(state: &Arc<AppState>) {
    if state.assoc.get().is_some() || !state.assoc.try_start_build() {
        return;
    }
    let state = state.clone();
    std::thread::spawn(move || {
        let Some(index) = state.index() else {
            state.assoc.end_build();
            return;
        };
        let head = index.head_tags(crate::assoc::HEAD_MIN_SUPPORT);
        let (len, works, max_id) = (index.corpus_len, index.corpus_works, index.corpus_max_id);
        let loaded = crate::assoc::load(&state.cfg.cache_file, &head, len, works, max_id)
            .ok()
            .flatten();
        let built = match loaded {
            Some(m) => {
                tracing::info!(tags = m.head.len(), "association matrix loaded from sidecar");
                Some(m)
            }
            None => match crate::assoc::build(&state.corpus, &state.cfg.cache_file, head, len, works, max_id) {
                Ok(m) => Some(m),
                Err(e) => {
                    tracing::warn!(error = %e, "association build failed");
                    None
                }
            },
        };
        match built {
            Some(m) => state.assoc.set(m),
            None => state.assoc.end_build(),
        }
    });
}

fn rows_empty(boot: &Value) -> bool {
    boot["blocks"]
        .as_array()
        .and_then(|b| b.first())
        .and_then(|b| b["rows"].as_array())
        .map(|r| r.is_empty())
        .unwrap_or(true)
}

// ------------------------------------------------------------------ underrated

async fn underrated_page(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let n: usize = q.get("n").and_then(|v| v.parse().ok()).unwrap_or(50).clamp(1, 200);
    let min_words: u32 = q
        .get("min_words")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
        .min(10_000_000);
    let complete_only = q.get("complete").map(|v| v == "1" || v == "on").unwrap_or(false);
    let min_hits: u32 = q.get("min_hits").and_then(|v| v.parse().ok()).unwrap_or(2000);

    let payload = blocking(state.clone(), move |s| {
        let index = s.index().ok_or(AppError::Warming)?;
        // The rule, stated so the page can state it: a work is underrated when
        // its kudos-per-1000-hits is high, among works that had enough readers
        // for the ratio to mean anything. Sorting by kudos instead answers
        // "what is popular", which is a different page.
        let mut scored: Vec<(f64, i64)> = index
            .works
            .iter()
            .filter(|w| w.hits >= min_hits && w.kudos >= 10 && w.words >= min_words)
            .filter(|w| !complete_only || w.complete)
            .map(|w| {
                let rate = w.kudos as f64 / (w.hits as f64 / 1000.0);
                (rate, w.id)
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        scored.truncate(n);

        let ids: Vec<i64> = scored.iter().map(|(_, id)| *id).collect();
        let works = s.corpus.works_by_ids(&ids)?;
        let mut by_id: HashMap<i64, &WorkFull> = works.iter().map(|w| (w.lite.id, w)).collect();
        let ordered: Vec<WorkFull> = ids
            .iter()
            .filter_map(|id| by_id.remove(id).cloned())
            .collect();
        let cards = cards_from(&s.corpus, &ordered)?;

        let mut boot = list_boot(
            "underrated",
            "Underrated",
            &format!(
                "High kudos per thousand hits, among works with at least {min_hits} hits{}.",
                if complete_only { ", complete only" } else { "" }
            ),
        );
        boot["cards"] = json!(cards);
        boot["meta"] = json!({ "min_hits": min_hits, "min_words": min_words, "complete": complete_only });
        Ok(boot)
    })
    .await;

    match payload {
        Ok(boot) => {
            let ssr = boot["cards"]
                .as_array()
                .map(|c| cards_to_ssr(c, "Underrated on this mirror"))
                .unwrap_or_default();
            render(&state, "Underrated — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

// ------------------------------------------------------------------ surprise

async fn surprise_page(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let go = q.get("go").is_some();
    // R3: a surprise the reader can constrain. Every constraint is compiled into the same
    // query language the search box speaks, so there is one definition of what "short"
    // or "complete" means, and the constraint is honoured by the data rather than by a
    // post-filter that might leave the page empty.
    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = q.get("max_words").and_then(|v| v.trim().parse::<i64>().ok()) {
        parts.push(format!("words:<{v}"));
    }
    if let Some(v) = q.get("min_words").and_then(|v| v.trim().parse::<i64>().ok()) {
        parts.push(format!("words:>{v}"));
    }
    if let Some(v) = q.get("rating").map(|v| v.trim()).filter(|v| !v.is_empty()) {
        parts.push(format!("rating:\"{v}\""));
    }
    if let Some(v) = q.get("complete").map(|v| v.trim()) {
        if v == "true" || v == "false" {
            parts.push(format!("complete:{v}"));
        }
    }
    if let Some(v) = q.get("not_fandom").map(|v| v.trim()).filter(|v| !v.is_empty()) {
        parts.push(format!("-fandom:\"{v}\""));
    }
    // Works already seen this session. The browser sends its own list; nothing about it is
    // stored here, which is why "clear" needs no request.
    let hide: Vec<i64> = q
        .get("hide")
        .map(|raw| {
            raw.split(',')
                .filter_map(|v| v.trim().parse::<i64>().ok())
                .collect()
        })
        .unwrap_or_default();
    let query = parts.join(" ");
    let asked = !parts.is_empty();
    // The form re-renders with what was asked, so a reader can see and change one term
    // instead of retyping the whole sentence.
    let filters = json!({
        "max_words": q.get("max_words").cloned().unwrap_or_default(),
        "rating": q.get("rating").cloned().unwrap_or_default(),
        "complete": q.get("complete").cloned().unwrap_or_default(),
        "not_fandom": q.get("not_fandom").cloned().unwrap_or_default(),
    });

    let payload = blocking(state.clone(), move |s| {
        let index = s.index().ok_or(AppError::Warming)?;
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64)
            .unwrap_or(1);

        // Candidates: the search snapshot when a constraint was asked for, the whole index
        // otherwise. 400 candidates is a shelf to choose from, not a ranking to publish.
        let mut candidates: Vec<i64> = Vec::new();
        if asked {
            if !crate::search_db::available(&s.cfg.search_db) {
                let mut boot = list_boot("surprise", "Surprise me", "Pick something at random.");
                boot["note"] = json!(format!(
                    "Constraints need the search snapshot, and there is none at {}. \
                     Run `kindred-rs build-search`.",
                    s.cfg.search_db.display()
                ));
                return Ok((boot, None));
            }
            let parsed = match crate::searchq::parse(&query) {
                Ok(q) => q,
                Err(e) => {
                    let mut boot = list_boot("surprise", "Surprise me", "Pick something at random.");
                    boot["note"] = json!(format!("That constraint did not parse: {e}"));
                    return Ok((boot, None));
                }
            };
            let res = crate::search_db::search(&s.cfg.search_db, &parsed)?;
            candidates = res.ids.into_iter().take(400).collect();
        }
        candidates.retain(|id| !hide.contains(id));
        if candidates.is_empty() && !asked {
            for attempt in 0..40u64 {
                let pick = (seed.wrapping_mul(attempt + 1) % index.works.len() as u64) as usize;
                let w = &index.works[pick];
                if w.kudos < 50 || hide.contains(&w.id) {
                    continue;
                }
                let tags = s.corpus.tags_for_work(w.id)?;
                if tags.len() >= 8 {
                    candidates.push(w.id);
                    break;
                }
            }
        }
        let Some(id) = candidates.get((seed as usize) % candidates.len().max(1)).copied() else {
            let mut boot = list_boot("surprise", "Surprise me", "Pick something at random.");
            boot["filters"] = filters.clone();
            boot["note"] = json!(if asked {
                format!("No work in this mirror matches \"{query}\". Nothing is relaxed silently: change a constraint and try again.")
            } else {
                "No well-tagged work was found in this pass; try again.".to_string()
            });
            boot["query"] = json!(query);
            return Ok((boot, None));
        };
        let works = s.corpus.works_by_ids(&[id])?;
        let cards = cards_from(&s.corpus, &works)?;
        let mut boot = list_boot(
            "surprise",
            "Surprise me",
            if asked {
                "A random work from the ones that match your constraints."
            } else {
                "A random, well-tagged work. Use it as a seed, or ask for another."
            },
        );
        boot["cards"] = json!(cards);
        boot["filters"] = filters.clone();
        boot["seed"] = json!(format!("ao3_work:{id}"));
        boot["query"] = json!(query);
        boot["constraints"] = json!(parts);
        boot["hidden"] = json!(hide.len());
        Ok((boot, Some(id)))
    })
    .await;

    match payload {
        Ok((_, Some(id))) if go => Redirect::temporary(&format!("/recommend?seed=ao3_work:{id}"))
            .into_response(),
        Ok((boot, _)) => {
            // The constraints are part of the page, not of the bundle: a reader with
            // JavaScript off gets the same form, and the gate can see it in the HTML it
            // fetches (a check that needs a browser to find a form is a check that will
            // silently stop finding it).
            // Explicit `for`/`id` pairs, not a wrapping <label>: the audit reads labels
            // by association (and so does a screen reader's form mode), and a wrapping
            // label is invisible to a check that looks for `for=`.
            let form = format!(
                "<form class=\"surprise-form\" method=\"get\" action=\"/surprise\" data-surprise>\
                   <label for=\"s-max\">At most</label>\
                   <input id=\"s-max\" type=\"number\" name=\"max_words\" min=\"100\" step=\"100\" placeholder=\"words\" value=\"{}\">\
                   <label for=\"s-rating\">Rating</label>\
                   <select id=\"s-rating\" name=\"rating\"><option value=\"\">any</option>\
                     <option{gu}>General Audiences</option><option{te}>Teen And Up Audiences</option>\
                     <option{ma}>Mature</option><option{ex}>Explicit</option></select>\
                   <label for=\"s-complete\">Status</label>\
                   <select id=\"s-complete\" name=\"complete\"><option value=\"\">any</option>\
                     <option{co}>complete</option><option{ip}>in progress</option></select>\
                   <label for=\"s-fandom\">Not in fandom</label>\
                   <input id=\"s-fandom\" type=\"text\" name=\"not_fandom\" value=\"\">\
                   <button type=\"submit\">Surprise me again</button>\
                 </form>",
                boot["filters"]["max_words"].as_str().unwrap_or(""),
                gu = if boot["filters"]["rating"].as_str() == Some("General Audiences") { " selected" } else { "" },
                te = if boot["filters"]["rating"].as_str() == Some("Teen And Up Audiences") { " selected" } else { "" },
                ma = if boot["filters"]["rating"].as_str() == Some("Mature") { " selected" } else { "" },
                ex = if boot["filters"]["rating"].as_str() == Some("Explicit") { " selected" } else { "" },
                co = if boot["filters"]["complete"].as_str() == Some("true") { " selected" } else { "" },
                ip = if boot["filters"]["complete"].as_str() == Some("false") { " selected" } else { "" },
            );
            let cards = boot["cards"]
                .as_array()
                .map(|c| cards_to_ssr(c, "Your surprise"))
                .unwrap_or_default();
            render(&state, "Surprise — Kindred", &boot, &format!("{form}{cards}"))
        }
        Err(e) => error_page(&state, e),
    }
}

// ------------------------------------------------------------------ today (R23)

/// A pick that is the same for every visitor on the same day, and changes when the mirror
/// does. No state, no account, no cookie: the date and the snapshot version ARE the seed,
/// so the page is shareable and cacheable and the gate can assert it is stable.
async fn today_page(State(state): State<SharedState>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let index = s.index().ok_or(AppError::Warming)?;
        let day = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() / 86_400)
            .unwrap_or(0);
        let (y, m, d) = crate::model::civil_from_days(day as i64);
        let seed = format!("{}|{y:04}-{m:02}-{d:02}", index.mirror_version);
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in seed.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        // Walk from the hash until a work with enough kudos to recommend; the walk is
        // deterministic, so two visitors at 14:00 and 15:00 see the same work.
        let n = index.works.len().max(1);
        let mut chosen = None;
        for step in 0..64u64 {
            let i = ((h.wrapping_add(step)) % n as u64) as usize;
            let w = &index.works[i];
            if w.kudos < 50 {
                continue;
            }
            chosen = Some(w.id);
            break;
        }
        let mut boot = list_boot(
            "today",
            "Today's pick",
            "The same work for everyone today, chosen from the date and this mirror's \
             version. Tomorrow it is a different one.",
        );
        boot["day"] = json!(format!("{y:04}-{m:02}-{d:02}"));
        boot["mirror"] = json!(index.mirror_version);
        if let Some(id) = chosen {
            let works = s.corpus.works_by_ids(&[id])?;
            boot["cards"] = json!(cards_from(&s.corpus, &works)?);
            boot["seed"] = json!(format!("ao3_work:{id}"));
        } else {
            boot["note"] = json!("No well-kudosed work was found for this seed; the mirror \
                                  may be nearly empty.");
        }
        Ok(boot)
    })
    .await;

    match payload {
        Ok(boot) => {
            let cards = boot["cards"]
                .as_array()
                .map(|c| cards_to_ssr(c, "Today's pick"))
                .unwrap_or_default();
            // Visible without JavaScript, and visible to the gate: the date and the mirror
            // are the whole claim of this page, so they cannot live only in the boot JSON.
            let stamp = format!(
                "<p class=\"note\" data-today>{}</p>",
                esc(&format!(
                    "Today's pick for {} (mirror {}): the same work for every visitor until midnight, then a different one.",
                    boot["day"].as_str().unwrap_or(""),
                    boot["mirror"].as_str().unwrap_or("")
                ))
            );
            let mut resp = render(
                &state,
                "Today's pick — Kindred",
                &boot,
                &format!("{stamp}{cards}"),
            );
            // Identical for every visitor until midnight: say so, so a cache may keep it.
            resp.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("public, max-age=1800"),
            );
            resp
        }
        Err(e) => error_page(&state, e),
    }
}

// ------------------------------------------------------------------ read the room (R24)

/// The median work of a fandom: what you would find on an average page of it.
///
/// "Is this fandom for me" is a question about the middle of a distribution, and the
/// middle is exactly what a top-10-by-kudos page cannot show. Three medians (words, kudos,
/// hits) and the work nearest them, from the search snapshot: one indexed pass per column.
async fn room_page(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let fandom = q.get("fandom").cloned().unwrap_or_default();
    let payload = blocking(state.clone(), move |s| {
        let index = s.index().ok_or(AppError::Warming)?;
        let mut boot = list_boot(
            "room",
            "Read the room",
            "The median work of a fandom: how long it is, how much it is kudosed. A top-ten \
             list tells you what is famous; the median tells you what the fandom is like.",
        );
        boot["fandom"] = json!(fandom);
        if fandom.trim().is_empty() {
            boot["note"] = json!("Name a fandom: /room?fandom=Naruto");
            return Ok(boot);
        }
        if !crate::search_db::available(&s.cfg.search_db) {
            boot["note"] = json!(format!(
                "Reading a fandom's middle needs the search snapshot, and there is none at {}.",
                s.cfg.search_db.display()
            ));
            return Ok(boot);
        }
        let conn = rusqlite::Connection::open_with_flags(
            &s.cfg.search_db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|e| AppError::Internal(format!("opening search db: {e}")))?;
        let sql = "SELECT COUNT(*),
                          (SELECT word_count FROM works w2 JOIN tags t2 ON t2.work_id = w2.id
                            WHERE t2.name = ?1 COLLATE NOCASE AND t2.kind IN ('fandom','fandoms')
                            ORDER BY w2.word_count LIMIT 1
                            OFFSET (SELECT COUNT(*) FROM works w3 JOIN tags t3 ON t3.work_id = w3.id
                                     WHERE t3.name = ?1 COLLATE NOCASE AND t3.kind IN ('fandom','fandoms')) / 2),
                          (SELECT kudos FROM works w4 JOIN tags t4 ON t4.work_id = w4.id
                            WHERE t4.name = ?1 COLLATE NOCASE AND t4.kind IN ('fandom','fandoms')
                            ORDER BY w4.kudos LIMIT 1
                            OFFSET (SELECT COUNT(*) FROM works w5 JOIN tags t5 ON t5.work_id = w5.id
                                     WHERE t5.name = ?1 COLLATE NOCASE AND t5.kind IN ('fandom','fandoms')) / 2),
                          (SELECT hits FROM works w6 JOIN tags t6 ON t6.work_id = w6.id
                            WHERE t6.name = ?1 COLLATE NOCASE AND t6.kind IN ('fandom','fandoms')
                            ORDER BY w6.hits LIMIT 1
                            OFFSET (SELECT COUNT(*) FROM works w7 JOIN tags t7 ON t7.work_id = w7.id
                                     WHERE t7.name = ?1 COLLATE NOCASE AND t7.kind IN ('fandom','fandoms')) / 2)
                   FROM works w JOIN tags t ON t.work_id = w.id
                  WHERE t.name = ?1 COLLATE NOCASE AND t.kind IN ('fandom','fandoms')";
        let (n, med_words, med_kudos, med_hits): (i64, Option<i64>, Option<i64>, Option<i64>) =
            conn.query_row(sql, [fandom.trim()], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap_or((0, None, None, None));
        if n == 0 {
            boot["note"] = json!(format!(
                "No work in this mirror is tagged \"{}\". Try /media for the names it knows.",
                fandom.trim()
            ));
            return Ok(boot);
        }
        // The work closest to the medians: the "average page" of this fandom, not its star.
        let closest: Option<i64> = conn
            .query_row(
                "SELECT w.id FROM works w JOIN tags t ON t.work_id = w.id
                  WHERE t.name = ?1 COLLATE NOCASE AND t.kind IN ('fandom','fandoms')
                  ORDER BY ABS(w.word_count - ?2) + 100 * ABS(w.kudos - ?3)
                  LIMIT 1",
                rusqlite::params![fandom.trim(), med_words.unwrap_or(0), med_kudos.unwrap_or(0)],
                |r| r.get(0),
            )
            .ok();
        boot["works"] = json!(n);
        boot["median"] = json!({
            "words": med_words.unwrap_or(0),
            "kudos": med_kudos.unwrap_or(0),
            "hits": med_hits.unwrap_or(0),
        });
        boot["note"] = json!(format!(
            "{n} works tagged \"{}\". The median one is {} words, {} kudos, {} hits.",
            fandom.trim(),
            med_words.unwrap_or(0),
            med_kudos.unwrap_or(0),
            med_hits.unwrap_or(0)
        ));
        if let Some(id) = closest {
            let works = s.corpus.works_by_ids(&[id])?;
            boot["cards"] = json!(cards_from(&s.corpus, &works)?);
        }
        let _ = index;
        Ok(boot)
    })
    .await;

    match payload {
        Ok(boot) => {
            let cards = boot["cards"]
                .as_array()
                .map(|c| cards_to_ssr(c, "The median work"))
                .unwrap_or_default();
            // The median sentence IS the page; it must not depend on hydration.
            let note = boot["note"]
                .as_str()
                .map(|n| format!("<p class=\"note\" data-room>{}</p>", esc(n)))
                .unwrap_or_default();
            render(
                &state,
                "Read the room — Kindred",
                &boot,
                &format!("{note}{cards}"),
            )
        }
        Err(e) => error_page(&state, e),
    }
}

// ------------------------------------------------------------------ more like this, less like that (A10)

/// Two pools, two ranks, one difference.
///
/// The row asked for "more like this, less like that as a rank difference of two pools", and
/// that is literally what this is: build the pool around the seed you like, build the pool
/// around the seed you dislike, and answer with the works that sit high in the first list and
/// low (or absent) in the second. Ranks, not scores, because two pools are two normalisations
/// and subtracting their scores would be subtracting apples from a different scale — the rank
/// is the only comparable quantity across them.
async fn mix_page(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let like_raw = q.get("like").cloned().unwrap_or_default();
    let unlike_raw = q.get("unlike").cloned().unwrap_or_default();
    let n: usize = q.get("n").and_then(|v| v.parse().ok()).unwrap_or(12).clamp(1, 48);
    let pool: usize = q.get("pool").and_then(|v| v.parse().ok()).unwrap_or(120).clamp(20, 400);

    let payload = blocking(state.clone(), move |s| {
        let _ = s.index().ok_or(AppError::Warming)?;
        let mut boot = list_boot(
            "mix",
            "More like this, less like that",
            "Name a work you want more of and a work you want less of. The answer is ranked by \
             where each candidate sits in the two recommendation pools, because a rank is the \
             only quantity two separately normalised pools can share.",
        );
        if like_raw.trim().is_empty() || unlike_raw.trim().is_empty() {
            boot["note"] =
                json!("Name both seeds: /mix?like=ao3_work:30788489&unlike=ao3_work:59865964");
            return Ok(boot);
        }
        let parse = |v: &str| -> AppResult<i64> {
            v.trim()
                .trim_start_matches("ao3_work:")
                .parse()
                .map_err(|_| AppError::InvalidSeed(v.to_string()))
        };
        let like = parse(&like_raw)?;
        let unlike = parse(&unlike_raw)?;
        if like == unlike {
            boot["note"] = json!("The two seeds are the same work: there is nothing to subtract.");
            return Ok(boot);
        }

        let eng = engine(s)?;
        let req = RecReq::new(pool, pool.saturating_mul(2), "balanced".to_string())
            .with_gravity(Some(s.cfg.gravity))
                .with_embed(Some(s.cfg.embed_weight))
                .with_floors(s.cfg.parsed_floors.clone());
        let lp = eng.recommend(like, &req)?;
        let up = eng.recommend(unlike, &req)?;
        let lrank: HashMap<i64, usize> = lp
            .items
            .iter()
            .enumerate()
            .map(|(i, it)| (it.card.id, i + 1))
            .collect();
        let urank: HashMap<i64, usize> = up
            .items
            .iter()
            .enumerate()
            .map(|(i, it)| (it.card.id, i + 1))
            .collect();
        if lrank.is_empty() && urank.is_empty() {
            boot["note"] = json!(format!(
                "Neither {like} nor {unlike} produced a recommendation pool, so there is no \
                 difference to rank."
            ));
            return Ok(boot);
        }

        let total = pool as f64;
        let mut scored: Vec<(i64, Option<usize>, Option<usize>, f64)> = Vec::new();
        let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
        for id in lrank.keys().chain(urank.keys()) {
            if *id == like || *id == unlike || !seen.insert(*id) {
                continue;
            }
            let l = lrank.get(id).copied();
            let u = urank.get(id).copied();
            // Both halves are "how near the top of its own pool", scaled 0..1 so the two are
            // comparable, and the unlike half is SUBTRACTED. The first version of this scored
            // the unlike rank directly, which rewarded a work for being recommended to the
            // reader who likes the other seed — the exact opposite of the page's promise,
            // measured on the first request (rank 1 in both pools came out on top) and fixed
            // here. Absent from a pool scores 0 for that half: not recommended for the seed
            // you dislike is a neutral fact, not a penalty.
            let lv = l.map(|r| (total - r as f64) / total).unwrap_or(0.0);
            let uv = u.map(|r| (total - r as f64) / total).unwrap_or(0.0);
            scored.push((*id, l, u, lv - uv));
        }
        scored.sort_by(|a, b| {
            b.3.partial_cmp(&a.3)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        scored.truncate(n);
        if scored.is_empty() {
            boot["note"] = json!("The two pools share no work other than their seeds.");
            return Ok(boot);
        }

        let chosen: Vec<i64> = scored.iter().map(|(id, _, _, _)| *id).collect();
        let works = s.corpus.works_by_ids(&chosen)?;
        let produced = cards_from(&s.corpus, &works)?;
        let mut ordered: Vec<Value> = Vec::new();
        for wid in &chosen {
            if let Some(card) = produced.iter().find(|c| c.id == *wid) {
                ordered.push(json!(card));
            }
        }
        let mut cards = json!(ordered);
        if let Some(arr) = cards.as_array_mut() {
            for card in arr.iter_mut() {
                let wid = card.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                if let Some((_, l, u, _)) = scored.iter().find(|(id, _, _, _)| *id == wid) {
                    let lt = l.map(|r| format!("rank {r} of {pool}")).unwrap_or_else(|| "absent from its pool".into());
                    let ut = u.map(|r| format!("rank {r} of {pool}")).unwrap_or_else(|| "absent from its pool".into());
                    if let Some(obj) = card.as_object_mut() {
                        obj.insert(
                            "why".into(),
                            json!(format!("{lt} for the seed you like, {ut} for the one you don't")),
                        );
                    }
                }
            }
        }
        boot["like"] = json!(format!("ao3_work:{like}"));
        boot["unlike"] = json!(format!("ao3_work:{unlike}"));
        boot["pool"] = json!(pool);
        boot["note"] = json!(format!(
            "{} candidate{} across two {pool}-work pools; ranked by rank difference, not by \
             score difference.",
            scored.len(),
            if scored.len() == 1 { "" } else { "s" }
        ));
        boot["cards"] = cards;
        Ok(boot)
    })
    .await;

    match payload {
        Ok(boot) => {
            let cards = boot["cards"]
                .as_array()
                .map(|c| cards_to_ssr(c, "Ranked by difference"))
                .unwrap_or_default();
            let note = boot["note"]
                .as_str()
                .map(|t| format!("<p class=\"note\" data-mix>{}</p>", esc(t)))
                .unwrap_or_default();
            render(&state, "More like this, less like that — Kindred", &boot, &format!("{note}{cards}"))
        }
        Err(e) => error_page(&state, e),
    }
}

// ------------------------------------------------------------------ opposing works (A9)

/// Works that the same readers read and the tags say are different.
///
/// The co-reader signal already existed (`corpus.collab_pool`: readers who bookmarked the
/// seed and also bookmarked something else) and so did the tag sets; what was missing was
/// putting them side by side. A work with 16 shared readers and ONE tag in common is a much
/// more interesting answer to "what else is like this" than a work with 15 shared tags and no
/// readers, and no ranking on the site could say that before.
///
/// Deviation from the roadmap as written: the row said this needed "the tag-neighbour set per
/// work, which needs the pool cache warmed per seed". Intersecting tag sets directly gives a
/// stronger and cheaper answer — a cold pool build on this host is 40 s and would have made
/// the page unusable, while the intersection is two indexed reads.
async fn opposing_page(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let seed_raw = q.get("seed").cloned().unwrap_or_default();
    let min_shared: u32 = q
        .get("min_shared")
        .and_then(|v| v.parse().ok())
        .unwrap_or(3)
        .clamp(1, 64);
    let n: usize = q.get("n").and_then(|v| v.parse().ok()).unwrap_or(12).clamp(1, 48);

    let payload = blocking(state.clone(), move |s| {
        let _ = s.index().ok_or(AppError::Warming)?;
        let mut boot = list_boot(
            "opposing",
            "Opposing works",
            "What the same readers read, when the tags disagree. Two works nobody shares \
             readers for are not an opposition; two works shared by sixteen readers that \
             share almost no tags are.",
        );
        boot["min_shared"] = json!(min_shared);
        if seed_raw.trim().is_empty() {
            boot["note"] = json!("Name a seed: /opposing?seed=ao3_work:30788489&min_shared=3");
            return Ok(boot);
        }
        let id: i64 = seed_raw
            .trim()
            .trim_start_matches("ao3_work:")
            .parse()
            .map_err(|_| AppError::InvalidSeed(seed_raw.clone()))?;

        // Co-readers, widest first. 2000 is a scan cap, not a claim: the pairs above
        // min_shared are far fewer, and a seed with thousands of co-bookmarks would otherwise
        // build tag sets for thousands of works to answer a twelve-row page.
        let pool = s.corpus.collab_pool(id, 2000)?;
        let candidates: Vec<(i64, u32)> = pool
            .into_iter()
            .filter(|(_, shared)| *shared >= min_shared)
            .take(400)
            .collect();
        if candidates.is_empty() {
            boot["note"] = json!(format!(
                "No work shares {min_shared}+ readers with {id} in this mirror. Lower \
                 min_shared, or pick a more-bookmarked seed."
            ));
            boot["seed"] = json!(format!("ao3_work:{id}"));
            return Ok(boot);
        }

        let mut ids: Vec<i64> = vec![id];
        ids.extend(candidates.iter().map(|(w, _)| *w));
        let tags = s.corpus.tags_for_works(&ids)?;
        let seed_tags: std::collections::HashSet<u32> = tags
            .get(&id)
            .map(|t| t.iter().map(|r| r.id).collect())
            .unwrap_or_default();
        if seed_tags.is_empty() {
            boot["note"] = json!(format!(
                "{id} has no tags in this mirror, so there is nothing to compare a candidate \
                 against. Opposing works needs both halves."
            ));
            return Ok(boot);
        }

        // Rank: shared readers first (that is the signal), then FEWEST tags in common (that
        // is the opposition), then id for stability.
        let mut scored: Vec<(i64, u32, usize)> = candidates
            .iter()
            .map(|(w, shared)| {
                let overlap = tags
                    .get(w)
                    .map(|t| t.iter().filter(|r| seed_tags.contains(&r.id)).count())
                    .unwrap_or(0);
                (*w, *shared, overlap)
            })
            .collect();
        scored.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)).then(a.0.cmp(&b.0)));
        scored.truncate(n);

        let chosen: Vec<i64> = scored.iter().map(|(w, _, _)| *w).collect();
        let works = s.corpus.works_by_ids(&chosen)?;
        // Cards go through serde because `why` is a presentational sentence, not a field of
        // the work: the landing page and the shelves attach one the same way.
        let produced = cards_from(&s.corpus, &works)?;
        // Order follows the RANKING, not the database: `works_by_ids` returns rows in
        // whatever order it found them, and the first version of this page rendered a
        // 6-reader work eighth because of it (measured, then fixed here).
        let mut ordered: Vec<Value> = Vec::new();
        for wid in &chosen {
            if let Some(card) = produced.iter().find(|c| c.id == *wid) {
                ordered.push(json!(card));
            }
        }
        let mut cards = json!(ordered);
        if let Some(arr) = cards.as_array_mut() {
            for card in arr.iter_mut() {
                let wid = card.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                if let Some((_, shared, overlap)) =
                    scored.iter().find(|(w, _, _)| *w == wid)
                {
                    if let Some(obj) = card.as_object_mut() {
                        obj.insert(
                            "why".into(),
                            json!(format!(
                                "{} shared reader{}, {} tag{} in common with the seed (which has {})",
                                shared,
                                if *shared == 1 { "" } else { "s" },
                                overlap,
                                if *overlap == 1 { "" } else { "s" },
                                seed_tags.len()
                            )),
                        );
                    }
                }
            }
        }
        boot["seed"] = json!(format!("ao3_work:{id}"));
        boot["seed_tags"] = json!(seed_tags.len());
        boot["cards"] = json!(cards);
        boot["note"] = json!(format!(
            "{} works share {min_shared}+ readers with the seed; the {} below share the most \
             readers and the fewest tags.",
            candidates.len(),
            scored.len()
        ));
        Ok(boot)
    })
    .await;

    match payload {
        Ok(boot) => {
            let cards = boot["cards"]
                .as_array()
                .map(|c| cards_to_ssr(c, "Opposing works"))
                .unwrap_or_default();
            let note = boot["note"]
                .as_str()
                .map(|t| format!("<p class=\"note\" data-opposing>{}</p>", esc(t)))
                .unwrap_or_default();
            render(&state, "Opposing works — Kindred", &boot, &format!("{note}{cards}"))
        }
        Err(e) => error_page(&state, e),
    }
}

// ------------------------------------------------------------------ /stats as SVG (R22)

/// Two columns out of one grouped query, with the statement dropped before the caller's
/// connection goes out of scope (a `Statement` that borrows the connection cannot outlive
/// the `if let` that created it).
fn grouped_counts(conn: &rusqlite::Connection, sql: &str) -> Vec<(String, i64)> {
    let mut st = match conn.prepare(sql) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let rows = match st.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    }) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    rows.filter_map(|r| r.ok()).collect()
}

/// Age of the mirror in whole days, from the newest `last_updated` it carries. Zero when the
/// date cannot be read: an unreadable date is "unknown", and a negative age would be a lie
/// dressed as precision.
fn age_days_of(max_updated: &str) -> i64 {
    let parts: Vec<i64> = max_updated
        .chars()
        .take(10)
        .collect::<String>()
        .split('-')
        .filter_map(|p| p.parse::<i64>().ok())
        .collect();
    if parts.len() != 3 {
        return 0;
    }
    let today = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    (today - crate::model::days_from_civil(parts[0], parts[1], parts[2])).max(0)
}

/// The one public page that makes a 116k-work corpus legible, with no JavaScript at all.
///
/// The numbers come from the SAME sources `/api/v1/stats` reads (the index and the corpus
/// counts); the histograms come from the search snapshot, and each chart carries the sum it
/// was built from as an attribute, so the gate can assert the picture adds up rather than
/// trusting that it looks plausible.

/// The two histograms /stats draws, cached for ten minutes.
///
/// `GROUP BY word_count` and `GROUP BY kudos` over the snapshot's `works` table are full scans of
/// 583 MB — measured 162.9 s on the first request after a restart and 3.7 ms cached. Boot warms
/// this through `warm_stats` so a reader never pays for it.
#[derive(Clone, Default)]
pub struct Hist {
    pub snapshot_works: i64,
    pub words: Vec<(String, i64)>,
    pub kudos: Vec<(String, i64)>,
}

/// 0 = not warmed, 1 = warming, 2 = warm. A page that finds 0 or 1 renders without the
/// histograms instead of waiting for a scan that is already running.
pub static STATS_WARM: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn stats_hist(s: &crate::state::AppState) -> AppResult<Hist> {
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, Hist)>> = std::sync::Mutex::new(None);
    // True while the boot warm is scanning. A reader who arrives inside that window gets the page
    // without histograms rather than waiting 140 s for a scan that is already running.
    static WARMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if let Ok(g) = CACHE.lock() {
        if let Some((at, h)) = g.as_ref() {
            if at.elapsed() < std::time::Duration::from_secs(600) {
                return Ok(h.clone());
            }
        }
    }
    let out = stats_hist_uncached(s);
    let hist = out?;
    if let Ok(mut g) = CACHE.lock() {
        *g = Some((std::time::Instant::now(), hist.clone()));
    }
    Ok(hist)
}

fn stats_hist_uncached(s: &crate::state::AppState) -> AppResult<Hist> {
    let mut hist = Hist::default();
    if crate::search_db::available(&s.cfg.search_db) {
        let conn = rusqlite::Connection::open_with_flags(
            &s.cfg.search_db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|e| AppError::Internal(format!("opening search db: {e}")))?;
        hist.snapshot_works = conn
            .query_row("SELECT COUNT(*) FROM works", [], |r| r.get(0))
            .unwrap_or(0);
        let word_sql = "SELECT CASE
               WHEN word_count < 1000 THEN '<1k'
               WHEN word_count < 5000 THEN '1-5k'
               WHEN word_count < 20000 THEN '5-20k'
               WHEN word_count < 50000 THEN '20-50k'
               WHEN word_count < 200000 THEN '50-200k'
               ELSE '200k+' END AS b, COUNT(*)
             FROM works GROUP BY b";
        hist.words = grouped_counts(&conn, word_sql);
        let kudos_sql = "SELECT CASE
               WHEN kudos = 0 THEN '0'
               WHEN kudos < 10 THEN '1-9'
               WHEN kudos < 100 THEN '10-99'
               WHEN kudos < 1000 THEN '100-999'
               WHEN kudos < 10000 THEN '1k-10k'
               ELSE '10k+' END AS b, COUNT(*)
             FROM works GROUP BY b";
        hist.kudos = grouped_counts(&conn, kudos_sql);
    }
    Ok(hist)
}

/// Boot hook: pay the scan once, in the background, instead of on a reader's request.
pub fn warm_stats(s: &std::sync::Arc<crate::state::AppState>) {
    STATS_WARM.store(1, std::sync::atomic::Ordering::SeqCst);
    let _ = s.corpus.counts();
    let _ = stats_hist(s.as_ref());
    STATS_WARM.store(2, std::sync::atomic::Ordering::SeqCst);
}

async fn stats_page(State(state): State<SharedState>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let index = s.index().ok_or(AppError::Warming)?;
        let counts = if STATS_WARM.load(std::sync::atomic::Ordering::SeqCst) == 2 {
            s.corpus.counts()?
        } else {
            crate::corpus::Corpus::counts_cached().unwrap_or_default()
        };
        let mut words: Vec<(String, i64)> = Vec::new();
        let mut kudos: Vec<(String, i64)> = Vec::new();
        let hist = if STATS_WARM.load(std::sync::atomic::Ordering::SeqCst) == 2 {
            stats_hist(s)?
        } else {
            Hist::default()
        };
        let mut words = hist.words.clone();
        let mut kudos = hist.kudos.clone();
        let snapshot_works = hist.snapshot_works;
        // Empty histograms mean the boot warm is still scanning; say so instead of drawing
        // empty charts, and do not cache this rendering.
        let histogram_ready = !words.is_empty();
        let mut boot_note: Option<String> = None;
        // SQLite returns groups in whatever order the scan found them; the chart needs the
        // natural order of the buckets, not the order of the b-tree.
        let order = |v: Vec<(String, i64)>, names: &[&str]| -> Vec<(String, i64)> {
            names
                .iter()
                .filter_map(|n| v.iter().find(|(k, _)| k == n).cloned())
                .collect()
        };
        if !histogram_ready {
            // The scan is running in the background; the numbers appear within a few minutes.
            boot_note = Some("The length and kudos histograms are being computed from the snapshot; this page will show them once that scan finishes.".to_string());
        }
        words = order(words, &["<1k", "1-5k", "5-20k", "20-50k", "50-200k", "200k+"]);
        kudos = order(kudos, &["0", "1-9", "10-99", "100-999", "1k-10k", "10k+"]);
        Ok((
            index.total_works,
            index.total_tags,
            index.fandoms.len(),
            counts.interactions,
            index.mirror_version.clone(),
            age_days_of(&index.max_updated),
            snapshot_works,
            words,
            kudos,
            histogram_ready,
            boot_note,
        ))
    })
    .await;

    let (works, tags, fandoms, interactions, version, age, snapshot_works, words, kudos, histogram_ready, boot_note) =
        match payload {
            Ok(v) => v,
            Err(e) => return error_page(&state, e),
        };

    let bars = |pairs: &[(String, i64)], chart: &str| -> String {
        let max = pairs.iter().map(|(_, n)| *n).max().unwrap_or(1).max(1);
        let sum: i64 = pairs.iter().map(|(_, n)| *n).sum();
        let mut x = String::new();
        x.push_str(&format!(
            "<svg class=\"chart\" viewBox=\"0 0 640 {}\" role=\"img\" data-chart=\"{}\" data-sum=\"{}\">\n",
            pairs.len() * 26 + 10,
            chart,
            sum
        ));
        for (i, (label, n)) in pairs.iter().enumerate() {
            let y = i * 26 + 4;
            let w = ((*n as f64 / max as f64) * 520.0).round().max(1.0);
            x.push_str(&format!(
                "<text x=\"0\" y=\"{}\" font-size=\"11\">{}</text>\n\
                 <rect x=\"70\" y=\"{}\" width=\"{}\" height=\"18\" fill=\"#900\" data-label=\"{}\" data-count=\"{}\"/>\n\
                 <text x=\"{}\" y=\"{}\" font-size=\"11\">{}</text>\n",
                y + 13,
                esc(label),
                y,
                w,
                esc(label),
                n,
                76.0 + w,
                y + 13,
                n
            ));
        }
        x.push_str("</svg>\n");
        x
    };

    let body = format!(
        "<section class=\"stats\">\
           <p class=\"totals\" data-total-works=\"{works}\" data-total-tags=\"{tags}\" \
              data-total-fandoms=\"{fandoms}\" data-total-interactions=\"{interactions}\">\
             {works} works, {tags} tags, {fandoms} fandoms, {interactions} reader interactions, \
             from a mirror dated {version} ({age} days old).</p>\
           <h2>How long are the works</h2>{}\
           <h2>How many kudos do they have</h2>{}\
           <p class=\"note\">{}</p>\
         </section>",
        bars(&words, "words"),
        bars(&kudos, "kudos"),
        esc(&format!(
            "Both charts are built from the search snapshot, which covers {snapshot_works} \
             works; the totals above come from the index. Every bar is a count, so the bars \
             must add up to the snapshot's own row count — the gate asserts exactly that."
        ))
    );

    let mut boot = json!({
        "page": "/stats",
        "route": "list",
        "kind": "stats",
        "title": "Stats",
        "lede": "What is actually in this mirror, in numbers, without a single line of JavaScript.",
        "blocks": [],
        "cards": [],
        "note": null,
    });
    if let Some(note) = boot_note {
        boot["note"] = json!(note);
    }
    // The page itself is not cached: it embeds the shell, and the shell carries the asset hash.
    // Caching the rendered page served a stale build for ten minutes after a deploy — /stats kept
    // pointing at the previous bundle while every other route had moved on. The expensive part
    // (the scan) is cached in `stats_hist` and `Corpus::counts`, and rendering is microseconds.
    render(&state, "Stats — Kindred", &boot, &body)
}

// ------------------------------------------------------------------ path

async fn path_form(State(state): State<SharedState>) -> Response {
    let boot = list_boot(
        "path",
        "Reading path",
        "Start at one work and follow the strongest recommendation, step by step.",
    );
    render(&state, "Reading path — Kindred", &boot, "")
}

async fn path_page(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let steps: usize = q.get("steps").and_then(|v| v.parse().ok()).unwrap_or(8).clamp(1, 12);
    let algo = q.get("algo").map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
    let overrides = crate::tune::parse_overrides(q.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let payload = blocking(state.clone(), move |s| {
        let eng = engine(s)?;
        let mut boot = list_boot(
            "path",
            "Reading path",
            "Each step is the strongest recommendation from the one before it. \
             A work already on the path is skipped, so the chain cannot loop.",
        );
        let Some(seed) = eng.index.work(id) else {
            boot["note"] = json!("No work with that id is in this mirror.");
            return Ok(boot);
        };
        let mut visited: Vec<i64> = vec![id];
        let mut rows: Vec<Value> = vec![json!({
            "label": seed.title,
            "href": format!("/works/{id}"),
            "note": format!("Start · by {}", seed.authors),
            "value": 0,
        })];
        let mut current = id;
        for step in 1..=steps {
            let rec = match eng.recommend(
                current,
                &RecReq::new(3, 200, s.cfg.tune.clone())
                    .with_gravity(Some(s.cfg.gravity))
                .with_embed(Some(s.cfg.embed_weight))
                .with_floors(s.cfg.parsed_floors.clone())
                    .with_algo(algo.clone())
                    .with_overrides(overrides.clone()),
            ) {
                Ok(r) => r,
                Err(_) => break,
            };
            let next = rec.items.iter().find(|i| !visited.contains(&i.card.id));
            let Some(next) = next else { break };
            visited.push(next.card.id);
            rows.push(json!({
                "label": next.card.title,
                "href": format!("/works/{}", next.card.id),
                "note": format!("Step {step} · by {} · score {:.3}", next.card.authors.join(", "), next.score),
                "value": step,
            }));
            current = next.card.id;
        }
        boot["blocks"] = json!([{ "heading": "The path", "rows": rows }]);
        boot["seed"] = json!(id);
        Ok(boot)
    })
    .await;

    match payload {
        Ok(boot) => {
            let ssr = blocks_ssr(&boot["blocks"]);
            render(&state, "Reading path — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

// ------------------------------------------------------------------ author

async fn author_page(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let name = q.get("q").cloned().unwrap_or_default();
    let n: usize = q.get("n").and_then(|v| v.parse().ok()).unwrap_or(20).clamp(1, 500);
    let payload = blocking(state.clone(), move |s| {
        let index = s.index().ok_or(AppError::Warming)?;
        let mut boot = list_boot(
            "author",
            "Authors",
            "Works by one byline, and the bylines that share them. Matching is a \
             substring over the byline string, kudos-ordered — the same rule the \
             previous implementation used.",
        );
        boot["query"] = json!(name);
        if name.trim().is_empty() {
            boot["note"] = json!("Type a name to see their shelf.");
            return Ok(boot);
        }
        let ids = index.works_by_author(name.trim(), n);
        let similar = index.similar_authors(name.trim(), 10);
        let works = s.corpus.works_by_ids(&ids)?;
        let mut by_id: HashMap<i64, WorkFull> = works.into_iter().map(|w| (w.lite.id, w)).collect();
        let ordered: Vec<WorkFull> = ids.iter().filter_map(|id| by_id.remove(id)).collect();
        let cards = cards_from(&s.corpus, &ordered)?;
        boot["title"] = json!(format!("Works by {}", name.trim()));
        boot["cards"] = json!(cards);
        boot["meta"] = json!({ "shown": cards.len() });
        let rows: Vec<Value> = similar
            .iter()
            .map(|(a, shared)| {
                json!({
                    "label": a,
                    "href": format!("/author?q={}", urlencode(a)),
                    "note": format!("{shared} shared works"),
                    "value": shared,
                })
            })
            .collect();
        boot["blocks"] = json!([{ "heading": "Bylines that share works", "rows": rows }]);
        if cards.is_empty() {
            boot["note"] = json!(format!(
                "No work in this mirror carries “{}”. Matching is a substring of the \
                 byline as AO3 records it, so try a shorter form.",
                name.trim()
            ));
        }
        Ok(boot)
    })
    .await;

    match payload {
        Ok(boot) => {
            let mut ssr = boot["cards"]
                .as_array()
                .map(|c| cards_to_ssr(c, ""))
                .unwrap_or_default();
            ssr.push_str(&blocks_ssr(&boot["blocks"]));
            render(&state, "Authors — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

async fn similar_authors_json(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let name = q.get("name").or_else(|| q.get("q")).cloned().unwrap_or_default();
    let limit: usize = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(10).clamp(1, 100);
    if name.trim().is_empty() {
        return AppError::BadRequest("name is required".into()).into_response();
    }
    let payload = blocking(state.clone(), move |s| {
        let index = s.index().ok_or(AppError::Warming)?;
        Ok(index.similar_authors(name.trim(), limit))
    })
    .await;
    match payload {
        Ok(rows) => {
            let list: Vec<Value> = rows
                .into_iter()
                .map(|(author, shared)| json!({ "author": author, "shared_works": shared }))
                .collect();
            axum::Json(json!({ "authors": list })).into_response()
        }
        Err(e) => e.into_response(),
    }
}

// ------------------------------------------------------------------ feeds

fn rss(title: &str, link: &str, description: &str, items: &[WorkCard]) -> Response {
    let mut x = String::with_capacity(2048 + items.len() * 400);
    x.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\">\n<channel>\n");
    x.push_str(&format!(
        "<title>{}</title>\n<link>{}</link>\n<description>{}</description>\n<generator>kindred-rs</generator>\n",
        esc(title), esc(link), esc(description)
    ));
    for c in items {
        let url = format!("https://archiveofourown.org/works/{}", c.id);
        x.push_str("<item>\n");
        x.push_str(&format!("<title>{}</title>\n", esc(&c.title)));
        x.push_str(&format!("<link>{}</link>\n", esc(&url)));
        x.push_str(&format!("<guid isPermaLink=\"true\">{}</guid>\n", esc(&url)));
        x.push_str(&format!(
            "<description>{}</description>\n",
            esc(&format!(
                "by {} · {} words · {} kudos · {:?}",
                c.authors.join(", "),
                c.words,
                c.kudos,
                c.rating
            ))
        ));
        if !c.updated.is_empty() {
            x.push_str(&format!("<pubDate>{}</pubDate>\n", esc(&c.updated)));
        }
        x.push_str("</item>\n");
    }
    x.push_str("</channel>\n</rss>\n");
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/rss+xml; charset=utf-8")],
        x,
    )
        .into_response()
}

// ------------------------------------------------------------------ feeds for the shelves (R21)

/// The four shelves are the one list on this site that is both computed and editorial, which
/// is what makes them worth subscribing to. The feed is built from the SIDECAR, never from a
/// sort over the mirror: a request that ordered 1.9 GB to answer a poller would be the most
/// expensive thing on the site and the least urgent.
async fn feed_shelf(
    State(state): State<SharedState>,
    Path(name): Path<String>,
) -> Response {
    let shelf = name.trim_end_matches(".xml").to_string();
    let payload = blocking(state.clone(), move |s| {
        let lists = s.lists.clone().ok_or(AppError::Warming)?;
        let picks: Vec<crate::lists::Pick> = lists
            .picks
            .iter()
            .filter(|p| p.shelf == shelf)
            .cloned()
            .collect();
        if picks.is_empty() {
            // The names come from the sidecar, not from a list typed here: a shelf renamed
            // by the builder must not leave this message lying about what exists.
            let mut have: Vec<&str> = lists.picks.iter().map(|p| p.shelf.as_str()).collect();
            have.sort_unstable();
            have.dedup();
            return Err(AppError::BadRequest(format!(
                "no shelf named {shelf:?}; this mirror's shelves are {}",
                have.join(", ")
            )));
        }
        let ids: Vec<i64> = picks.iter().map(|p| p.id).collect();
        let works = s.corpus.works_by_ids(&ids)?;
        let cards = cards_from(&s.corpus, &works)?;
        Ok((shelf, cards, lists.mirror.clone()))
    })
    .await;
    match payload {
        Ok((shelf, cards, mirror)) => rss(
            &format!("Kindred — {shelf}"),
            // Absolute: a feed reader that resolves a relative <link> against the file it
            // was given works, and one that does not shows the reader a dead link.
            &format!(
                "{}/feed/shelf/{shelf}.xml",
                state.cfg.public_base.trim_end_matches('/')
            ),
            &format!(
                "The {shelf} shelf: {} works from the local mirror ({}). Every entry is a \
                 recommendation with its number attached.",
                cards.len(),
                mirror
            ),
            &cards,
        ),
        Err(e) => e.into_response(),
    }
}

/// OPML: every feed this site actually serves, in one file a reader imports once.
///
/// The tag feeds are the ones the index can name right now (the head tags, most works
/// first); listing "all 2,232 tags" would be a sitemap with a feed costume, and listing a
/// template URL with no id would be a feed that 404s on the reader's first refresh.
async fn feed_opml(State(state): State<SharedState>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let mut shelves: Vec<String> = Vec::new();
        if let Some(lists) = &s.lists {
            for p in &lists.picks {
                if !shelves.contains(&p.shelf) {
                    shelves.push(p.shelf.clone());
                }
            }
        }
        // The head tags by document frequency, named by the corpus (the index carries ids,
        // the corpus carries spellings, and the feed must carry the spelling).
        let base = s.cfg.public_base.trim_end_matches('/').to_string();
        let ids = s.index().map(|i| i.head_tags(200)).unwrap_or_default();
        let mut head: Vec<(u32, String, u32)> = Vec::new();
        for (id, count) in ids.into_iter().take(10) {
            if let Some((_, name)) = s.corpus.tag_row(id)? {
                head.push((id, display_tag_name(&name), count));
            }
        }
        Ok((shelves, head, base))
    })
    .await;
    let (shelves, head, base) = match payload {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    let mut x = String::with_capacity(1024 + shelves.len() * 200 + head.len() * 200);
    x.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n<head>\n");
    x.push_str("<title>Kindred feeds</title>\n");
    x.push_str(
        "<ownerName>Kindred</ownerName>\n<docs>https://kindred.polarisocial.xyz/about</docs>\n\
         </head>\n<body>\n",
    );
    x.push_str("<outline text=\"Kindred shelves\" title=\"Kindred shelves\">\n");
    for shelf in &shelves {
        x.push_str(&format!(
            "<outline type=\"rss\" text=\"{}\" title=\"{}\" xmlUrl=\"{}/feed/shelf/{}.xml\" htmlUrl=\"{}/\"/>\n",
            esc(shelf),
            esc(shelf),
            esc(&base),
            esc(shelf),
            esc(&base)
        ));
    }
    x.push_str("</outline>\n");
    if !head.is_empty() {
        x.push_str("<outline text=\"Tags\" title=\"Tags\">\n");
        for (id, name, _count) in &head {
            x.push_str(&format!(
                "<outline type=\"rss\" text=\"{}\" title=\"{}\" xmlUrl=\"{}/feed/tags/{}.xml\" htmlUrl=\"{}/tags/{}\"/>\n",
                esc(name),
                esc(name),
                esc(&base),
                id,
                esc(&base),
                id
            ));
        }
        x.push_str("</outline>\n");
    }
    x.push_str("</body>\n</opml>\n");
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/x-opml; charset=utf-8")],
        x,
    )
        .into_response()
}

async fn feed_tag(State(state): State<SharedState>, Path(file): Path<String>) -> Response {
    // Axum 0.8 allows one parameter per path segment, so the ".xml" suffix is
    // part of the captured value rather than of the pattern.
    let id: u32 = match file.trim_end_matches(".xml").parse() {
        Ok(id) => id,
        Err(_) => return AppError::TagNotFound(0).into_response(),
    };
    let payload = blocking(state.clone(), move |s| {
        let name = s
            .corpus
            .tag_row(id)?
            .map(|(_, n)| display_tag_name(&n))
            .unwrap_or_else(|| format!("tag {id}"));
        let works = crate::api::works_for_tag(&s, id, 50, 0)?;
        let cards = cards_from(&s.corpus, &works)?;
        Ok((name, cards))
    })
    .await;
    match payload {
        Ok((name, cards)) => rss(
            &format!("Kindred — {name}"),
            &format!("https://kindred.polarisocial.xyz/tags/{id}"),
            &format!("Works tagged {name}, from the local mirror"),
            &cards,
        ),
        Err(e) => e.into_response(),
    }
}

async fn feed_seed(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let seed_raw = q.get("seed").cloned().unwrap_or_default();
    let n: usize = q.get("n").and_then(|v| v.parse().ok()).unwrap_or(20).clamp(1, 50);
    let algo = q.get("algo").map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
    let overrides = crate::tune::parse_overrides(q.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let seed_for_work = seed_raw.clone();
    let payload = blocking(state.clone(), move |s| {
        let eng = engine(s)?;
        let id = eng
            .index
            .work_for_url_or_id(&seed_for_work)
            .ok_or_else(|| AppError::InvalidSeed(seed_for_work.clone()))?;
        let rec = eng.recommend(
            id,
            &RecReq::new(n, s.cfg.pool_cap as usize, s.cfg.tune.clone())
                .with_gravity(Some(s.cfg.gravity))
                .with_embed(Some(s.cfg.embed_weight))
                .with_floors(s.cfg.parsed_floors.clone())
                .with_algo(algo.clone())
                .with_overrides(overrides.clone()),
        )?;
        let cards: Vec<WorkCard> = rec.items.into_iter().map(|i| i.card).collect();
        Ok((rec.seed.title.clone(), cards))
    })
    .await;
    match payload {
        Ok((title, cards)) => rss(
            &format!("Kindred — like {title}"),
            &format!("https://kindred.polarisocial.xyz/recommend?seed={}", urlencode(&seed_raw)),
            &format!("Recommendations seeded from {title}"),
            &cards,
        ),
        Err(e) => e.into_response(),
    }
}

// ------------------------------------------------------------------ media

async fn media_index(State(state): State<SharedState>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let Some(cat) = s.catalog.as_ref() else {
            let mut boot = list_boot("media", "Media", "AO3's media taxonomy.");
            boot["note"] = json!("The harvest catalogue is not configured on this server.");
            return Ok(boot);
        };
        let mut boot = list_boot(
            "media",
            "Media",
            "AO3 groups fandoms under media. Counts are the catalogue's own, so they describe \
             AO3 rather than this mirror.",
        );
        let rows: Vec<Value> = cat
            .media
            .iter()
            .filter(|m| !m.fandoms.is_empty())
            .map(|m| {
                json!({
                    "label": m.name,
                    "href": format!("/media/{}/fandoms", m.path),
                    "note": format!("{} fandoms · {} works on AO3",
                                    m.fandoms.len(),
                                    m.fandoms.iter().map(|f| f.works).sum::<i64>()),
                    "value": m.fandoms.len(),
                })
            })
            .collect();
        boot["blocks"] = json!([{ "heading": "Media", "rows": rows }]);
        boot["meta"] = json!({ "catalogue_fetched_at": cat.fetched_at, "fandoms": cat.fandoms });
        Ok(boot)
    })
    .await;
    match payload {
        Ok(boot) => {
            let ssr = blocks_ssr(&boot["blocks"]);
            render(&state, "Media — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

async fn media_fandoms(
    State(state): State<SharedState>,
    Path(media): Path<String>,
) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let Some(cat) = s.catalog.as_ref() else {
            let mut boot = list_boot("media", "Media", "");
            boot["note"] = json!("The harvest catalogue is not configured on this server.");
            return Ok(boot);
        };
        let Some(entry) = cat.find(&media) else {
            let mut boot = list_boot("media", "Media", "");
            boot["note"] = json!(format!("No media called “{media}” is in the catalogue."));
            return Ok(boot);
        };
        let mut boot = list_boot(
            "media",
            &format!("Fandoms in {}", entry.name),
            "Biggest first, by the catalogue's work count. A name links to the tag page when \
             this mirror holds that tag.",
        );
        let tops: Vec<&crate::catalog::CatalogFandom> = entry.fandoms.iter().take(300).collect();
        let names: Vec<String> = tops.iter().map(|f| f.name.clone()).collect();
        let ids = s.corpus.tag_ids_by_names(&names)?;
        let rows: Vec<Value> = tops
            .iter()
            .map(|f| {
                let href = match ids.get(&f.name.to_ascii_lowercase()) {
                    Some(id) => format!("/tags/{id}"),
                    None => format!("/search?q={}", urlencode(&f.name)),
                };
                json!({
                    "label": f.name,
                    "href": href,
                    "note": format!("{} works on AO3", f.works),
                    "value": f.works,
                })
            })
            .collect();
        boot["blocks"] = json!([{ "heading": format!("{} fandoms", entry.name), "rows": rows }]);
        Ok(boot)
    })
    .await;
    match payload {
        Ok(boot) => {
            let ssr = blocks_ssr(&boot["blocks"]);
            render(&state, "Media — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

// ------------------------------------------------------------------ themes

async fn themes_page(State(state): State<SharedState>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let Some(db) = s.state_db.as_ref() else {
            let mut boot = list_boot("themes", "Themes", "");
            boot["note"] = json!(no_state());
            return Ok(boot);
        };
        let families = db.tag_families(200)?;
        let mut boot = list_boot(
            "themes",
            "Themes",
            "Tag families: tags the recommender treats as the same idea, grouped by \
             co-occurrence rather than by hand.",
        );
        let rows: Vec<Value> = families
            .iter()
            .map(|f| {
                json!({
                    "label": f.label,
                    "href": format!("/themes/{}", f.id),
                    "note": format!("{} tags", f.size),
                    "value": f.size,
                })
            })
            .collect();
        boot["blocks"] = json!([{ "heading": "Families", "rows": rows }]);
        Ok(boot)
    })
    .await;
    match payload {
        Ok(boot) => {
            let ssr = blocks_ssr(&boot["blocks"]);
            render(&state, "Themes — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

async fn theme_page(State(state): State<SharedState>, Path(id): Path<i64>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let Some(db) = s.state_db.as_ref() else {
            let mut boot = list_boot("themes", "Theme", "");
            boot["note"] = json!(no_state());
            return Ok(boot);
        };
        let Some(family) = db.tag_family(id)? else {
            // A miss is a 404, not a 200 with a sentence in it: a crawler, a monitor or a reader
            // cannot tell "this family has no tags" from "this family does not exist" otherwise.
            return Err(AppError::NotFound(format!("no theme with id {id}")));
        };
        let index = s.index().ok_or(AppError::Warming)?;
        let members = db.tag_family_members(id, 400)?;
        let rows: Vec<Value> = members
            .iter()
            .filter_map(|(tag_id, dist)| {
                let name = index.tag_name(*tag_id as u32)?;
                Some(json!({
                    "label": display_tag_name(name),
                    "href": format!("/tags/{tag_id}"),
                    "note": format!("distance {dist:.3}"),
                    "value": *dist,
                }))
            })
            .collect();
        let boot = list_boot(
            "themes",
            &family.label,
            "Every tag in this family, nearest to the family's centre first.",
        );
        // The heading used to print `family.size` — the count the archived writer stored — even
        // when the member rows were missing. /themes/255 showed "60 tags" over "Nothing to list
        // here yet", and family 24 ("potter harry malfoy", size 3560) has two rows. A page that
        // states a number it cannot show is worse than one that names the gap.
        let listed = rows.len();
        let mut boot = boot;
        if listed == 0 {
            boot["note"] = json!(format!(
                "This family was built with {} tags, but none of its members are recorded in this port: the arena that wrote them was archived on 2026-11-07 and its member table was never filled for this family.",
                family.size
            ));
            boot["blocks"] = json!([]);
        } else {
            boot["blocks"] = json!([{ "heading": format!("{listed} tags"), "rows": rows }]);
            if (family.size as usize) > listed {
                boot["note"] = json!(format!(
                    "Showing {listed} of the {} tags this family was built with — only those with a recorded distance are listed.",
                    family.size
                ));
            }
        }
        Ok(boot)
    })
    .await;
    match payload {
        Ok(boot) => {
            let ssr = blocks_ssr(&boot["blocks"]);
            render(&state, "Theme — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

// ------------------------------------------------------------------ arena reads

fn rating_rows(cards: &[WorkCard], ratings: &[crate::state_db::RatingRow]) -> Vec<Value> {
    let by_id: HashMap<i64, &WorkCard> = cards.iter().map(|c| (c.id, c)).collect();
    let mut out = Vec::with_capacity(ratings.len());
    for (pos, r) in ratings.iter().enumerate() {
        let Some(card) = by_id.get(&r.work_id) else { continue };
        out.push(json!({
            "label": format!("{}. {}", pos + 1, card.title),
            "href": format!("/works/{}", card.id),
            "note": format!("by {} · mu {:.0} φ {:.0} · {} comparisons · {}W {}L {}D",
                            card.authors.join(", "), r.mu, r.phi, r.comparisons,
                            r.wins, r.losses, r.draws),
            "value": r.mu - r.phi,
        }));
    }
    out
}

async fn leaderboard_page(State(state): State<SharedState>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let Some(db) = s.state_db.as_ref() else {
            let mut boot = list_boot("leaderboard", "Leaderboard", "");
            boot["note"] = json!(no_state());
            return Ok(boot);
        };
        let index = s.index().ok_or(AppError::Warming)?;
        let ratings = db.leaderboard(100)?;
        let ids: Vec<i64> = ratings
            .iter()
            .filter(|r| index.work(r.work_id).is_some())
            .map(|r| r.work_id)
            .collect();
        let works = s.corpus.works_by_ids(&ids)?;
        let cards = cards_from(&s.corpus, &works)?;
        let (rated, comparisons, judged) = db.arena_totals()?;
        let mut boot = list_boot(
            "leaderboard",
            "Leaderboard",
            "Ordered by the conservative bound mu − phi: a work with three lucky votes \
             does not outrank one with three hundred.",
        );
        boot["blocks"] = json!([{ "heading": "Ratings", "rows": rating_rows(&cards, &ratings) }]);
        boot["meta"] = json!({
            "rated": rated, "comparisons": comparisons, "judged": judged,
            "note": "Votes are the Go arena's; this page only reads them."
        });
        if ratings.is_empty() {
            boot["note"] = json!("No work has been judged yet.");
        }
        Ok(boot)
    })
    .await;
    match payload {
        Ok(boot) => {
            let ssr = blocks_ssr(&boot["blocks"]);
            render(&state, "Leaderboard — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

async fn leaderboard_json(State(state): State<SharedState>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let Some(db) = s.state_db.as_ref() else {
            return Err(AppError::Unavailable("the state database is not configured".into()));
        };
        let (rated, comparisons, judged) = db.arena_totals()?;
        Ok((db.leaderboard(100)?, rated, comparisons, judged))
    })
    .await;
    match payload {
        Ok((rows, rated, comparisons, judged)) => axum::Json(json!({
            "ratings": rows, "rated": rated, "comparisons": comparisons, "judged": judged
        }))
        .into_response(),
        Err(e) => e.into_response(),
    }
}

async fn rank_page(State(state): State<SharedState>, Path(id): Path<i64>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let Some(db) = s.state_db.as_ref() else {
            let mut boot = list_boot("rank", "Rating", "");
            boot["note"] = json!(no_state());
            return Ok(boot);
        };
        let index = s.index().ok_or(AppError::Warming)?;
        let Some(work) = index.work(id) else {
            let mut boot = list_boot("rank", "Rating", "");
            boot["note"] = json!("No work with that id is in this mirror.");
            return Ok(boot);
        };
        let works = s.corpus.works_by_ids(&[id])?;
        let cards = cards_from(&s.corpus, &works)?;
        let mut boot = list_boot("rank", &work.title, "How this work's arena rating moved.");
        boot["cards"] = json!(cards);
        match db.rating(id)? {
            Some(r) => {
                boot["meta"] = json!({
                    "mu": r.mu, "phi": r.phi, "comparisons": r.comparisons,
                    "wins": r.wins, "losses": r.losses, "draws": r.draws
                });
                let hist = db.rating_history(id, 20)?;
                let rows: Vec<Value> = hist
                    .iter()
                    .map(|(at, mu, phi, c)| {
                        json!({
                            "label": at,
                            "href": format!("/rank/{id}"),
                            "note": format!("mu {mu:.0} · phi {phi:.0} · period {c}"),
                            "value": mu,
                        })
                    })
                    .collect();
                boot["blocks"] = json!([{ "heading": "Rating history", "rows": rows }]);
            }
            None => {
                boot["note"] = json!(format!(
                    "This work has no arena rating. The arena has judged {id} zero times."
                ));
            }
        }
        Ok(boot)
    })
    .await;
    match payload {
        Ok(boot) => {
            let mut ssr = boot["cards"]
                .as_array()
                .map(|c| cards_to_ssr(c, ""))
                .unwrap_or_default();
            ssr.push_str(&blocks_ssr(&boot["blocks"]));
            render(&state, "Rating — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

async fn rank_json(State(state): State<SharedState>, Path(id): Path<i64>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let Some(db) = s.state_db.as_ref() else {
            return Err(AppError::Unavailable("the state database is not configured".into()));
        };
        let index = s.index().ok_or(AppError::Warming)?;
        // The work existing and the work having a rating are two different
        // facts: an unrated work is a 200 with `rated: false`, not a 404.
        let exists = index.work(id).is_some();
        Ok((exists, db.rating(id)?))
    })
    .await;
    match payload {
        Ok((true, Some(r))) => axum::Json(json!({ "rated": true, "rating": r })).into_response(),
        Ok((true, None)) => axum::Json(json!({ "rated": false, "work_id": id })).into_response(),
        Ok((false, _)) => AppError::WorkNotFound(id).into_response(),
        Err(e) => e.into_response(),
    }
}

// ------------------------------------------------------------------ eval, mirror

/// Runs written by `kindred eval`, newest first. Absent directory is a normal state
/// (nobody has measured yet), not an error.
fn offline_eval_runs(limit: usize) -> Vec<Value> {
    let dir = std::env::var("KINDRED_EVAL_RUNS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
                .join(".cache/kindred-rs/eval-runs")
        });
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "json").unwrap_or(false))
        .collect();
    files.sort();
    files.reverse();
    files
        .into_iter()
        .take(limit)
        .filter_map(|p| {
            let text = std::fs::read_to_string(&p).ok()?;
            let v: Value = serde_json::from_str(&text).ok()?;
            let name = p.file_stem()?.to_string_lossy().to_string();
            let verdict = v.get("verdict").and_then(|x| x.as_str()).unwrap_or("?");
            Some(json!({
                "label": format!("{} · {} vs {}", name, v.get("algo")?.as_str()?, v.get("against")?.as_str()?),
                "href": format!("/disagree?a={}&b={}", v.get("algo")?.as_str()?, v.get("against")?.as_str()?),
                "note": format!(
                    "recall@{} {:.3} vs {:.3} · diff {:+.4} · 95% CI [{:+.4}, {:+.4}] · {} readers · {}",
                    v.get("k")?.as_u64()?,
                    v.get("recall_a")?.as_f64()?,
                    v.get("recall_b")?.as_f64()?,
                    v.get("diff")?.as_f64()?,
                    v.get("ci_lo")?.as_f64()?,
                    v.get("ci_hi")?.as_f64()?,
                    v.get("readers")?.as_u64()?,
                    verdict.to_uppercase(),
                ),
                "value": v.get("diff")?.as_f64()?,
            }))
        })
        .collect()
}

async fn eval_page(State(state): State<SharedState>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let Some(db) = s.state_db.as_ref() else {
            let mut boot = list_boot("eval", "Evaluation", "");
            boot["note"] = json!(no_state());
            return Ok(boot);
        };
        let runs = db.eval_runs(20)?;
        let mut boot = list_boot(
            "eval",
            "Evaluation",
            "Offline numbers from the eval runs the Go build recorded. These measure the \
             recommender on held-out bookmarks, not on what readers of this site did.",
        );
        let rows: Vec<Value> = runs
            .iter()
            .map(|r| {
                json!({
                    "label": format!("run {} · {}", r.id, r.ran_at),
                    "href": format!("/eval?run={}", r.id),
                    "note": format!(
                        "recall@{} {:.3} · nDCG {:.3} · coverage {:.2} · {} readers · {} held out · mode {}",
                        r.k, r.recall_at_k, r.ndcg_at_k, r.coverage, r.readers, r.held_out, r.mode),
                    "value": r.recall_at_k,
                })
            })
            .collect();
        // Offline runs (kindred eval) are files, not rows: the server reads the
        // state DB immutable, so nothing on the request path may become a writer.
        let offline = offline_eval_runs(20);
        let mut all_rows = rows;
        all_rows.extend(offline);
        boot["blocks"] = json!([{ "heading": "Runs", "rows": all_rows }]);
        if all_rows.is_empty() {
            boot["note"] = json!("No eval run has been recorded.");
        }
        Ok(boot)
    })
    .await;
    match payload {
        Ok(boot) => {
            let ssr = blocks_ssr(&boot["blocks"]);
            render(&state, "Evaluation — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

async fn mirror_page(State(state): State<SharedState>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let index = s.index().ok_or(AppError::Warming)?;
        let mut boot = list_boot(
            "mirror",
            "Mirror",
            "What this server is reading, and what the Go build recorded about it.",
        );
        let mut blocks: Vec<Value> = vec![json!({
            "heading": "This mirror",
            "rows": [
                {"label": "works", "href": null, "note": index.total_works.to_string()},
                {"label": "tags", "href": null, "note": index.total_tags.to_string()},
                {"label": "interactions", "href": null, "note": index.interactions.to_string()},
                {"label": "newest work", "href": null, "note": index.max_updated.clone()},
                {"label": "mirror version", "href": null, "note": index.mirror_version.clone()},
                {"label": "index built", "href": null, "note": index.built_at.clone()},
            ]
        })];
        if let Some(db) = s.state_db.as_ref() {
            let embeds = db.embed_runs(5)?;
            let rows: Vec<Value> = embeds
                .iter()
                .map(|(id, rows, dim, norm, built)| {
                    json!({"label": format!("embed run {id}"),
                           "href": null,
                           "note": format!("{rows} rows · {dim}d · mean norm {norm:.3} · {built}"),
                           "value": rows})
                })
                .collect();
            blocks.push(json!({"heading": "Tag embeddings (Go build)", "rows": rows}));
            let log = db.build_log(15)?;
            let rows: Vec<Value> = log
                .iter()
                .map(|(at, step, detail)| {
                    json!({"label": format!("{step}"), "href": null,
                           "note": format!("{at} · {detail}"), "value": 0})
                })
                .collect();
            blocks.push(json!({"heading": "Build log", "rows": rows}));
        } else {
            boot["note"] = json!(format!(
                "The state database is not configured, so the build log and embedding \
                 history are unavailable. {}", no_state()
            ));
        }
        boot["blocks"] = json!(blocks);
        Ok(boot)
    })
    .await;
    match payload {
        Ok(boot) => {
            let ssr = blocks_ssr(&boot["blocks"]);
            render(&state, "Mirror — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

// ------------------------------------------------------------------ refusals

const NOT_PORTED: &str = "This page writes reader state — votes, marks, blocks, or a taste \
profile — and this port reads the mirror read-only. The implementation that used to serve it was \
archived on 2026-11-07; the vote store it wrote to is intact, and a migration of that write path \
is what would bring these pages back. Nothing was deleted to make this page answer 410.";

async fn not_ported(State(state): State<SharedState>) -> Response {
    let boot = json!({
        "route": "not-ported",
        "kind": "not-ported",
        "title": "Not available here",
        "lede": NOT_PORTED,
        "note": "Everything that reads the mirror works: search, works, tags, \
                 recommendations, neighbours, underrated, authors, media, leaderboard, \
                 evaluation, themes and the mirror report.",
        "blocks": [],
        "cards": [],
    });
    let mut resp = render(&state, "Not ported — Kindred", &boot, "");
    *resp.status_mut() = StatusCode::GONE;
    resp
}

async fn not_ported_json() -> Response {
    (
        StatusCode::GONE,
        axum::Json(json!({
            "error": { "code": "NOT_PORTED", "message": NOT_PORTED }
        })),
    )
        .into_response()
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// Keep the use of Engine visible for readers: every page above gets its engine
// from `engine(&AppState)`, never constructs one with a stale index.
#[allow(dead_code)]
fn _engine_is_required(s: &AppState) -> AppResult<Engine> {
    engine(s)
}


// ---------------------------------------------------------------------------
// Arena votes.
//
// The arena holds 16 judged comparisons against a floor of 30, so its verdict is
// refused. The owner's decision was to collect real votes rather than treat a
// calibre export as preference pairs, so this surface has one job: show two works
// and record which one the reader preferred.
//
// Votes are appended to a JSONL file beside the index cache, never to the state DB.
// The server holds that DB open read-only — that is what makes its reads sound — so a
// route writing arena_ratings would quietly break the promise the design rests on.
// ---------------------------------------------------------------------------

/// Percent-decoding for a form body. The fields are digits and three verdict
/// literals, but decoding only those is how a stray `%` becomes a silent corruption.
fn url_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Where votes land: beside the index cache, the same directory as the eval runs.
fn votes_path(state: &AppState) -> std::path::PathBuf {
    state
        .cfg
        .cache_file
        .parent()
        .map(|p| p.join("arena-votes.jsonl"))
        .unwrap_or_else(|| std::path::PathBuf::from("arena-votes.jsonl"))
}

/// Real votes only. A gate probe that is killed mid-run can leave its row behind, and a test
/// vote must never count towards the arena's floor of 30 — so probes carry `"src":"gate"` and
/// this count ignores them.
fn count_votes(path: &std::path::Path) -> usize {
    std::fs::read_to_string(path)
        .map(|t| {
            t.lines()
                .filter(|l| !l.trim().is_empty() && !l.contains("\"src\":\"gate\""))
                .count()
        })
        .unwrap_or(0)
}

/// A cheap varying number for the offset: the clock, so two page loads do not show
/// the same pair forever without pulling in a random crate.
fn seedish() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 ^ d.as_secs())
        .unwrap_or(1)
}

/// Two distinct works, chosen without scanning the mirror: `MAX(id)` bounds the range
/// and two clock-derived offsets each resolve through the primary key.
fn two_works(corpus: &crate::corpus::Corpus) -> AppResult<(WorkFull, WorkFull)> {
    let max: i64 = corpus.with(|c| c.query_row("SELECT MAX(id) FROM works", [], |r| r.get(0)))?;
    if max <= 1 {
        return Err(AppError::Internal("the mirror has no works".into()));
    }
    let mut picks: Vec<WorkId> = Vec::new();
    let mut tries = 0;
    while picks.len() < 2 && tries < 40 {
        tries += 1;
        let offset = (seedish() % max as u64) as i64;
        let id: i64 = corpus.with(|c| {
            c.query_row(
                "SELECT id FROM works WHERE id >= ?1 ORDER BY id LIMIT 1",
                [offset],
                |r| r.get(0),
            )
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(0i64),
                other => Err(other),
            })
        })?;
        if id > 0 && !picks.contains(&id) {
            picks.push(id);
        }
    }
    if picks.len() < 2 {
        return Err(AppError::Internal("cannot find two distinct works".into()));
    }
    let works = corpus.works_by_ids(&picks)?;
    if works.len() < 2 {
        return Err(AppError::Internal("cannot load two distinct works".into()));
    }
    let mut it = works.into_iter();
    Ok((it.next().unwrap(), it.next().unwrap()))
}

pub async fn arena_vote_page(State(state): State<SharedState>) -> Response {
    let picked = blocking(state.clone(), |s| two_works(&s.corpus)).await;
    let (a, b) = match picked {
        Ok(pair) => pair,
        Err(e) => return error_page(&state, e),
    };
    let votes = count_votes(&votes_path(&state));
    let card = |w: &WorkFull, side: &str| {
        format!(
            "<article class=\"arena-card\" data-work-id=\"{id}\" data-side=\"{side}\">
               <h3 class=\"arena-card__title\"><a href=\"/works/{id}\">{title}</a></h3>
               <p class=\"byline\">by {authors}</p>
               <p class=\"stats-line\">{kudos} kudos · {words} words</p>
             </article>",
            id = w.lite.id,
            side = side,
            title = esc(&w.lite.title),
            authors = esc(&w.lite.authors),
            kudos = w.lite.kudos,
            words = w.lite.words,
        )
    };
    let form = format!(
        "<form class=\"arena-form\" method=\"post\" action=\"/arena/vote\">
           <input type=\"hidden\" name=\"a\" value=\"{a}\">
           <input type=\"hidden\" name=\"b\" value=\"{b}\">
           <div class=\"arena-pair\">
             {card_a}
             <div class=\"arena-actions\">
               <button type=\"submit\" name=\"verdict\" value=\"a\">This one</button>
               <button type=\"submit\" name=\"verdict\" value=\"draw\">Too close to call</button>
               <button type=\"submit\" name=\"verdict\" value=\"b\">This one</button>
             </div>
             {card_b}
           </div>
           <p class=\"note\">Every vote is one row in a text file: {votes} so far, and the arena
             needs 30 to say anything. <a href=\"/arena/vote\">Another pair</a>.</p>
         </form>",
        a = a.lite.id,
        b = b.lite.id,
        card_a = card(&a, "a"),
        card_b = card(&b, "b"),
        votes = votes,
    );
    let boot = json!({
        "route": "arena_vote",
        "pair": [a.lite.id, b.lite.id],
        "votes": votes,
        "floor": 30,
    });
    let mut resp = render(&state, "Which is better? — Kindred", &boot, &form);
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    resp
}

/// `POST /arena/vote` with `a`, `b`, `verdict` (a|b|draw).
pub async fn arena_vote_submit(
    State(state): State<SharedState>,
    headers: axum::http::HeaderMap,
    body: String,
) -> Response {
    if let Err(e) = page_allowed(&state, &headers) {
        return error_page(&state, e);
    }
    let mut a: Option<i64> = None;
    let mut b: Option<i64> = None;
    let mut verdict = String::new();
    let mut src = String::from("web");
    for pair in body.split('&') {
        let mut it = pair.splitn(2, '=');
        let (k, v) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
        let v = url_decode(v);
        match k {
            "a" => a = v.parse().ok(),
            "b" => b = v.parse().ok(),
            "verdict" => verdict = v,
            "src" if v == "gate" || v == "web" => src = v,
            _ => {}
        }
    }
    let (Some(a), Some(b)) = (a, b) else {
        return error_page(
            &state,
            AppError::BadRequest("a vote needs both work ids".into()),
        );
    };
    if a == b {
        return error_page(
            &state,
            AppError::BadRequest("a vote needs two different works".into()),
        );
    }
    if !matches!(verdict.as_str(), "a" | "b" | "draw") {
        return error_page(
            &state,
            AppError::BadRequest("verdict must be one of a, b, draw".into()),
        );
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!(
        "{{\"at\":{stamp},\"a\":{a},\"b\":{b},\"verdict\":\"{verdict}\",\"src\":\"{src}\"}}\n"
    );
    let path = votes_path(&state);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let wrote = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| {
            use std::io::Write;
            f.write_all(line.as_bytes())
        });
    if let Err(e) = wrote {
        return error_page(
            &state,
            AppError::Internal(format!("cannot record the vote: {e}")),
        );
    }
    page_charge(&state, &headers);
    Redirect::to("/arena/vote?recorded=1").into_response()
}
/// `/arena` — the page that used to be a 410.
///
/// It said "this page writes reader state, and this port reads the mirror read-only" and 410'd,
/// which stopped being true the moment `/arena/vote` existed: the writing is a file, and the
/// page has something to offer. What is still true is that ratings are replayed offline from
/// stored comparisons, so the page says the state out loud rather than implying a live ladder.
pub async fn arena_page(State(state): State<SharedState>) -> Response {
    let votes = count_votes(&votes_path(&state));
    let rated = state
        .state_db
        .as_ref()
        .map(|db| db.leaderboard(1000).map(|rows| rows.len()).unwrap_or(0))
        .unwrap_or(0);
    let floor = 30;
    // The state DB stores a per-work comparison COUNT, not pairable rows: summing it gives a
    // number that looks like "comparisons" and is not, so the page does not use it as one.
    // What it can honestly say is how many works carry a rating and how many votes this site
    // has collected, and that the verdict waits on judged pairs counted offline.
    // "1 votes" is the kind of detail that tells a reader the page was never looked at.
    let vote_word = if votes == 1 { "vote" } else { "votes" };
    let work_word = if rated == 1 { "work" } else { "works" };
    let state_line = if votes >= floor {
        format!(
            "{votes} {vote_word} cast here. {rated} {work_word} carry a rating, recomputed offline from stored comparisons."
        )
    } else {
        format!(
            "{votes} {vote_word} cast here, {rated} {work_word} carry a rating. The arena refuses a verdict until it holds {floor} judged comparisons, which are counted offline by the replay — not estimated on this page."
        )
    };
    let ssr = format!(
        "<h2 class=\"heading\">The arena</h2>
         <p class=\"lede\">Two works, one click, no account. The arena asks which of two works you would rather read, and turns
           the answers into a rating ladder.</p>
         <p class=\"note\">{state_line}</p>
         <p><a class=\"cta\" href=\"/arena/vote\">Cast a vote</a>
            <a class=\"cta cta--plain\" href=\"/leaderboard\">The current ladder</a></p>
         <p class=\"note\">Votes are stored as one line each in a file the site can append to; ratings are recomputed
           offline from stored comparisons, so the rating database stays read-only to the running server.
           The rating API is <a href=\"/api/v1/arena/leaderboard\">/api/v1/arena/leaderboard</a>.</p>"
    );
    let boot = json!({
        "route": "arena",
        "kind": "arena",
        "title": "The arena",
        "votes": votes,
        "floor": floor,
        "rated_works": rated,
    });
    render(&state, "The arena — Kindred", &boot, &ssr)
}
