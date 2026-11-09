use std::collections::HashMap;
use std::time::Duration;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};

use crate::api::{search_payload, tag_payload, SharedState};
use crate::assets;
use crate::engine::{Engine, RecReq};
use crate::error::{AppError, AppResult};
use crate::model::{display_tag_name, rating_class, WorkCard};
use crate::AppState;

pub fn router(_state: SharedState) -> Router<SharedState> {
    Router::new()
        .route("/", get(home))
        .route("/search", get(search_page))
        .route("/works/{id}", get(work_page))
        .route("/work/{id}", get(work_redirect))
        .route("/recommend", get(recommend_page))
        .route("/tags/{id}", get(tag_page))
        .route("/tag/{id}", get(tag_redirect))
        .route("/fandoms", get(fandoms_page))
        .route("/about", get(about_page))
        .route("/assets/{*path}", get(assets::asset))
        .route("/favicon.svg", get(assets::root_asset))
        .route("/robots.txt", get(robots))
        .route("/sitemap.xml", get(sitemap))
        .merge(crate::pages_extra::router())
}

pub(crate) async fn blocking<T, F>(state: SharedState, f: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> AppResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || f(&state))
        .await
        .map_err(|e| AppError::Internal(format!("worker join: {e}")))?
}

/// SPEC §6a: how hard THIS request may lean toward the owner's taste.
///
/// The policy lives here, at the edge, so the engine never reads the environment and a
/// surface cannot invent its own ceiling. `None` raw means "use the configured value";
/// `Some("0")` is the documented way for a reader to see the neutral ranking.
pub(crate) fn resolve_gravity(state: &AppState, raw: &Option<String>) -> AppResult<f64> {
    let Some(text) = raw else {
        return Ok(state.cfg.gravity);
    };
    let g: f64 = text.trim().parse().map_err(|_| {
        AppError::BadRequest(format!(
            "gravity must be a number in 0..={}, got {:?}",
            crate::profile::MAX_GRAVITY,
            text
        ))
    })?;
    if !(0.0..=crate::profile::MAX_GRAVITY).contains(&g) {
        return Err(AppError::BadRequest(format!(
            "gravity {g} is outside 0..={} (SPEC §6a: above the cap the prior stops being a \
             lean and becomes the ranking)",
            crate::profile::MAX_GRAVITY
        )));
    }
    Ok(g)
}

/// `&embed=` as a number in 0..=MAX_EMBED; absent means the instance default; `0` means neutral.
pub(crate) fn resolve_embed(state: &AppState, raw: Option<&str>) -> AppResult<f64> {
    let Some(text) = raw else {
        return Ok(state.cfg.embed_weight);
    };
    let w: f64 = text.trim().parse().map_err(|_| {
        AppError::BadRequest(format!(
            "embed must be a number in 0..={}, got {:?}",
            crate::embed::MAX_EMBED,
            text
        ))
    })?;
    if !(0.0..=crate::embed::MAX_EMBED).contains(&w) {
        return Err(AppError::BadRequest(format!(
            "embed {w} is outside 0..={}; above the cap the similarity stops being a lean",
            crate::embed::MAX_EMBED
        )));
    }
    Ok(w)
}

/// The soft floors for one request: the instance's defaults, plus anything `&floor=` adds,
/// minus everything if `&floors=off`. Policy at the edge, the same way gravity is resolved —
/// the engine never reads the environment for this.
pub(crate) fn resolve_floors(
    state: &AppState,
    q: &std::collections::HashMap<String, String>,
) -> AppResult<Vec<crate::floor::SoftFloor>> {
    resolve_floors_raw(
        state,
        q.get("floor").map(String::as_str),
        q.get("floors")
            .map(|v| v.trim().eq_ignore_ascii_case("off"))
            .unwrap_or(false),
    )
}

pub(crate) fn resolve_floors_raw(
    state: &AppState,
    floor_raw: Option<&str>,
    off: bool,
) -> AppResult<Vec<crate::floor::SoftFloor>> {
    if off {
        return Ok(Vec::new());
    }
    let mut out = state.cfg.parsed_floors.clone();
    let Some(raw) = floor_raw else {
        return Ok(out);
    };
    let extra = crate::floor::parse_list(raw).map_err(AppError::BadRequest)?;
    for f in extra {
        // A request that names a floor the instance also sets replaces it, so the reader's knob
        // is the one that applies rather than a silent sum of two weights.
        out.retain(|p| !p.name.eq_ignore_ascii_case(&f.name));
        out.push(f);
    }
    let total: f64 = out.iter().map(|f| f.weight).sum();
    if total > crate::floor::MAX_FLOOR_TOTAL {
        return Err(AppError::BadRequest(format!(
            "floors add up to {total:.2}, above {}; together they would hide works rather than \
             rank them down",
            crate::floor::MAX_FLOOR_TOTAL
        )));
    }
    Ok(out)
}

pub(crate) fn engine(state: &AppState) -> AppResult<Engine> {
    let index = state.index().ok_or(AppError::Warming)?;
    Ok(Engine::new(state.corpus.clone(), index)
        .with_cache(state.pool_cache.clone())
        .with_profile(state.owner_profile.clone())
        .with_graph(state.tag_graph.clone())
        .with_embeddings(state.embed.clone()))
}

// ------------------------------------------------------------------ pages

async fn home(State(state): State<SharedState>) -> Response {
    let payload = blocking(state.clone(), move |s| {
        let index = s.index().ok_or(AppError::Warming)?;
        // SPEC §7.8: twelve works AND a reason each. The reason comes from the precomputed
        // shelves when the sidecar exists (ROADMAP R4), and from the index's own counters
        // when it does not — a landing page that cannot say why is a sort, and a page with
        // no list at all is worse than a page with a plain one.
        let mut chosen: Vec<(i64, String)> = Vec::new();
        if let Some(lists) = &s.lists {
            for p in lists.show(12) {
                chosen.push((p.id, p.reason));
            }
        }
        let mut top: Vec<&crate::model::WorkLite> = Vec::new();
        if chosen.len() < 12 {
            let have: std::collections::HashSet<i64> = chosen.iter().map(|(id, _)| *id).collect();
            for w in index.top_works(64) {
                if chosen.len() >= 12 {
                    break;
                }
                if have.contains(&w.id) {
                    continue;
                }
                chosen.push((w.id, reason_from_counters(w)));
                top.push(w);
            }
        }
        // One bulk read for whichever works the page will show.
        let ids: Vec<i64> = chosen.iter().map(|(id, _)| *id).collect();
        let tags = s.corpus.tags_for_works(&ids)?;
        let summaries = s.corpus.summaries(&ids)?;
        let mut cards: Vec<serde_json::Value> = Vec::new();
        for (id, why) in &chosen {
            let Some(w) = index.work(*id) else { continue };
            let card = crate::engine::card_from(
                w,
                tags.get(id).cloned().unwrap_or_default(),
                summaries.get(id).cloned().flatten(),
            );
            let mut v = serde_json::to_value(card).unwrap_or(serde_json::Value::Null);
            if let Some(o) = v.as_object_mut() {
                o.insert("why".into(), json!(why));
            }
            cards.push(v);
        }
        Ok(json!({
            "route": "home",
            "stats": {
                "works": index.total_works,
                "tags": index.total_tags,
                "interactions": index.interactions,
                "fandoms": index.fandoms.len(),
            },
            "mirror": index.mirror_version,
            "shelves": s.lists.as_ref().map(|l| l.picks.len()).unwrap_or(0),
            "examples": cards,
        }))
    })
    .await;

    match payload {
        Ok(boot) => {
            let ssr = boot["examples"]
                .as_array()
                .map(|cards| cards_to_ssr(cards, "Popular on this mirror"))
                .unwrap_or_default();
            render(&state, "Kindred — a reading companion for the Archive", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

/// A sentence for a work chosen by kudos alone, using only counters the index holds.
/// The shelf names its own caveat: this is "most kudosed", not a recommendation.
fn reason_from_counters(w: &crate::model::WorkLite) -> String {
    if w.hits > 0 && w.kudos as f64 / w.hits as f64 > 0.25 {
        return format!("{} kudos on only {} hits", w.kudos, w.hits);
    }
    if w.words >= 150_000 && w.complete {
        return format!("Longfic: {} words, complete", w.words);
    }
    format!("{} kudos, {} bookmarks", w.kudos, w.bookmarks)
}

async fn search_page(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let query = q.get("q").cloned().unwrap_or_default();
    let sort_raw = q.get("sort").cloned().unwrap_or_default();
    let page: usize = q
        .get("page")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .max(1);

    if query.trim().is_empty() {
        // An empty box is a search page, not an error: it carries the rail that explains
        // the language, which is how a reader learns that `words:>50000` exists.
        return render(
            &state,
            "Search — Kindred",
            &json!({
                "route": "search",
                "q": "",
                "sort": crate::searchq::Sort::Relevance.name(),
                "total": 0,
                "works": [],
                "facets": [],
                "understood": [],
                "fields": crate::searchq::field_hints()
                    .into_iter()
                    .map(|(f, ex)| json!({"field": f, "example": ex}))
                    .collect::<Vec<_>>(),
            }),
            "",
        );
    }

    let q_for = query.clone();
    let sort_for = sort_raw.clone();
    let payload = blocking(state.clone(), move |s| {
        let sort = if sort_for.trim().is_empty() {
            None
        } else {
            Some(crate::searchq::Sort::parse(&sort_for).map_err(crate::error::AppError::BadRequest)?)
        };
        search_payload(s, &q_for, sort, page, 25, true)
    })
    .await;

    match payload {
        Ok(mut boot) => {
            boot["route"] = json!("search");
            boot["fields"] = json!(crate::searchq::field_hints()
                .into_iter()
                .map(|(f, ex)| json!({"field": f, "example": ex}))
                .collect::<Vec<_>>());
            boot["prev"] = json!(page.saturating_sub(1));
            boot["next"] = json!(page + 1);
            let total = boot["total"].as_i64().unwrap_or(0);
            let heading = if total == 0 {
                "No works match that search".to_string()
            } else {
                format!("{total} works")
            };
            let body = if total == 0 {
                empty_state_ssr(&query)
            } else {
                boot["works"]
                    .as_array()
                    .map(|cards| cards_to_ssr(cards, &heading))
                    .unwrap_or_default()
            };
            let ssr = format!("{}{}", search_rail_ssr(), body);
            render(&state, &format!("Search: {query} — Kindred"), &boot, &ssr)
        }
        // A query the parser refuses is a page, not a 400: the reader is mid-sentence and
        // owes a correction, not an error document.
        Err(crate::error::AppError::BadRequest(msg)) => render(
            &state,
            "Search — Kindred",
            &json!({
                "route": "search",
                "q": query,
                "sort": crate::searchq::Sort::Relevance.name(),
                "total": 0,
                "works": [],
                "facets": [],
                "understood": [],
                "error": msg,
                "fields": crate::searchq::field_hints()
                    .into_iter()
                    .map(|(f, ex)| json!({"field": f, "example": ex}))
                    .collect::<Vec<_>>(),
            }),
            &format!(
                "{}<section class=\"empty\"><h2>That query needs a fix</h2><p>{}</p></section>",
                search_rail_ssr(),
                esc(&msg)
            ),
        ),
        Err(e) => error_page(&state, e),
    }
}

/// The query rail, server-rendered.
///
/// It lives in the markup rather than only in the hydrated component because the site
/// promises a no-JS reading path: a reader with JavaScript off should still learn that
/// `words:&gt;50000` exists. The list is `searchq::field_hints`, so the rail cannot drift
/// from the parser.
fn search_rail_ssr() -> String {
    let items: String = crate::searchq::field_hints()
        .into_iter()
        .map(|(field, example)| {
            format!(
                "<li><code>{}</code> <span class=\"muted\">{}</span></li>",
                esc(field),
                esc(example)
            )
        })
        .collect();
    format!(
        "<details class=\"search-help\" id=\"search-help\"><summary>What can I type?</summary>\
         <ul class=\"field-rail\">{items}</ul>\
         <p class=\"hint\">Terms are ANDed and join with <code>|</code> for OR; a leading \
         <code>-</code> excludes; <code>( … )</code> groups. A bare word searches titles, \
         authors and summaries. Quote anything with spaces: <code>fandom:&quot;Harry Potter&quot;</code>.</p>\
         </details>"
    )
}

/// The "nothing matched" body: it says what was asked, so a reader can see which term to
/// drop. A bare "no results" leaves them guessing which of three filters did it.
fn empty_state_ssr(query: &str) -> String {
    format!(
        "<section class=\"empty\" data-empty=\"search\"><h2>No works match</h2>\
         <p>Nothing in the mirror matches <code>{}</code>. Try dropping a term, \
         or widening a number: <code>words:&gt;50000</code> instead of \
         <code>words:&gt;200000</code>.</p></section>",
        esc(query)
    )
}

async fn work_page(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
    headers: axum::http::HeaderMap,
) -> Response {
    if let Err(e) = page_allowed(&state, &headers) {
        return error_page(&state, e);
    }
    let algo = q.get("algo").map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
    let overrides = crate::tune::parse_overrides(q.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    // SPEC §6a: a work page is a discovery surface, so it leans by the configured amount
    // unless the reader asks otherwise with &gravity=.
    let floors = match resolve_floors(&state, &q) {
        Ok(f) => f,
        Err(e) => return error_page(&state, e),
    };
    let gravity = match resolve_gravity(&state, &q.get("gravity").cloned()) {
        Ok(g) => g,
        Err(e) => return error_page(&state, e),
    };
    let embed = match resolve_embed(&state, q.get("embed").map(String::as_str)) {
        Ok(w) => w,
        Err(e) => return error_page(&state, e),
    };
    // Two steps, because they have different deadlines. The card is a row lookup; the
    // recommendation is a pool build, measured at 40-120 s cold and over 240 s when the
    // disk is busy (the backup drill saturates it). A page that waits four minutes for a
    // suggestion is a page that has failed, so the recommendation gets a deadline and the
    // work keeps its own page either way.
    let card_state = state.clone();
    let card = match blocking(card_state, move |s| {
        let eng = engine(s)?;
        eng.card(id)?.ok_or(AppError::WorkNotFound(id))
    })
    .await
    {
        Ok(c) => c,
        Err(e) => return error_page(&state, e),
    };

    let deadline = Duration::from_secs(state.cfg.work_deadline_secs);
    let rec_state = state.clone();
    let rec = tokio::time::timeout(
        deadline,
        blocking(rec_state, move |s| {
            let eng = engine(s)?;
            eng.recommend(
                id,
                &RecReq::new(10, s.cfg.pool_cap as usize, s.cfg.tune.clone())
                    .with_gravity(Some(gravity))
                    .with_embed(Some(embed))
                    .with_floors(floors.clone())
                    .with_algo(algo.clone())
                    .with_overrides(overrides.clone()),
            )
        }),
    )
    .await;

    let (items, meta, rec_error) = match rec {
        Ok(Ok(rec)) => (rec.items, page_meta(&rec.meta), None),
        Ok(Err(e)) => {
            tracing::warn!(work = id, error = %e, "recommendation failed; serving the work without it");
            (
                Vec::new(),
                json!({"degraded": ["recommendation"], "reason": e.to_string()}),
                Some(e.to_string()),
            )
        }
        Err(_) => {
            tracing::warn!(
                work = id,
                deadline_s = state.cfg.work_deadline_secs,
                "recommendation exceeded its deadline; serving the work without it"
            );
            (
                Vec::new(),
                json!({"degraded": ["recommendation"], "reason": "deadline"}),
                Some(format!(
                    "the recommendation did not finish within {} seconds",
                    state.cfg.work_deadline_secs
                )),
            )
        }
    };

    let boot = json!({
        "route": "work",
        "work": card,
        "recommendations": items,
        "meta": meta,
        "rec_error": rec_error,
    });
    let payload: AppResult<serde_json::Value> = Ok(boot);

    match payload {
        Ok(mut boot) => {
            let card: WorkCard = serde_json::from_value(boot["work"].clone()).unwrap();
            let mut ssr = format!(
                "<header class=\"work-page__header\"><h2 class=\"heading\">{}</h2><p class=\"byline\">by {}</p></header>",
                esc(&card.title),
                esc(&card.authors.join(", "))
            );
            ssr.push_str(&gravity_sentence(&boot["meta"]));
            ssr.push_str(&floors_sentence(&boot["meta"]));
            ssr.push_str(&embed_sentence(&boot["meta"]));
            ssr.push_str(&format!("<p class=\"datetime\">{}</p>", esc(&card.updated)));
            ssr.push_str("<h3>More like this</h3>");
            match boot["recommendations"].as_array() {
                Some(items) if !items.is_empty() => ssr.push_str(&cards_to_ssr(items, "")),
                _ => {
                    let why = boot["rec_error"]
                        .as_str()
                        .unwrap_or("no recommendation was built");
                    ssr.push_str(&format!(
                        "<p class=\"notice\">Recommendations are unavailable right now: {}. The work itself is described above.</p>",
                        esc(why)
                    ));
                }
            }
            boot["ssr"] = json!(true);
            page_charge(&state, &headers);
            render(&state, &format!("{} — Kindred", card.title), &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

/// The boot payload must be a function of the URL and the corpus, or the page is
/// uncacheable and fails its own ETag: `took_ms` and `pool_cached` differ between two
/// requests for the same URL. They stay in the API and the logs, where a client is
/// asking about *this* request rather than about the page.
fn page_meta(meta: &crate::model::RecMeta) -> serde_json::Value {
    let mut v = serde_json::to_value(meta).unwrap_or(serde_json::Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.remove("took_ms");
        o.remove("pool_cached");
    }
    v
}

async fn recommend_page(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
    headers: axum::http::HeaderMap,
) -> Response {
    if let Err(e) = page_allowed(&state, &headers) {
        return error_page(&state, e);
    }
    let seed_raw = q.get("seed").cloned().unwrap_or_default();
    if seed_raw.trim().is_empty() {
        return render(
            &state,
            "Recommend — Kindred",
            &json!({
                "route": "recommend",
                "seed": null,
                "items": [],
                "meta": null,
                "note": "Paste an AO3 work URL or a work id to start"
            }),
            "",
        );
    }
    let n: usize = q.get("n").and_then(|v| v.parse().ok()).unwrap_or(20);
    let tune = q.get("tune").cloned().unwrap_or_else(|| state.cfg.tune.clone());
    let floors = match resolve_floors(&state, &q) {
        Ok(f) => f,
        Err(e) => return error_page(&state, e),
    };
    let gravity = match resolve_gravity(&state, &q.get("gravity").cloned()) {
        Ok(g) => g,
        Err(e) => return error_page(&state, e),
    };
    let embed = match resolve_embed(&state, q.get("embed").map(String::as_str)) {
        Ok(w) => w,
        Err(e) => return error_page(&state, e),
    };
    // ?algo= names a weight profile; &w.* overrides individual weights. Both are
    // echoed in meta so a shared link is a reproducible experiment.
    let algo = q.get("algo").map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
    let overrides = crate::tune::parse_overrides(q.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let payload = blocking(state.clone(), move |s| {
        let eng = engine(s)?;
        let id = eng
            .index
            .work_for_url_or_id(&seed_raw)
            .ok_or_else(|| AppError::InvalidSeed(seed_raw.clone()))?;
        let rec = eng.recommend(
            id,
            &RecReq::new(n.min(s.cfg.max_results as usize), s.cfg.pool_cap as usize, tune)
                .with_gravity(Some(gravity))
                .with_embed(Some(embed))
                .with_floors(floors.clone())
                .with_algo(algo)
                .with_overrides(overrides),
        )?;
        // The coverage sentence (R16): what the pool actually contained, in words,
        // so "only nine results" reads as a fact about the corpus rather than a bug.
        // Every number is already in `meta.pool`; rendering it is the whole feature.
        let pool = &rec.meta.pool;
        let coverage = format!(
            "considered {} candidate works — {} sharing a seed tag, {} among neighbour tags, {} co-bookmarked — and returned {}",
            pool.scored, pool.tag_candidates, pool.neighbour_candidates, pool.collab_candidates,
            pool.returned
        );
        Ok(json!({
            "route": "recommend",
            "seed": rec.seed,
            "items": rec.items,
            "meta": page_meta(&rec.meta),
            "coverage": coverage,
        }))
    })
    .await;

    match payload {
        Ok(boot) => {
            let mut ssr = gravity_sentence(&boot["meta"]);
            ssr.push_str(&floors_sentence(&boot["meta"]));
            ssr.push_str(&embed_sentence(&boot["meta"]));
            ssr.push_str(
                &boot["items"]
                    .as_array()
                    .map(|cards| cards_to_ssr(cards, "Recommended"))
                    .unwrap_or_default(),
            );
            page_charge(&state, &headers);
            render(&state, "Recommendations — Kindred", &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

async fn tag_page(State(state): State<SharedState>, Path(id): Path<u32>) -> Response {
    let payload = blocking(state.clone(), move |s| tag_payload(s, id)).await;
    match payload {
        Ok(mut boot) => {
            boot["route"] = json!("tag");
            let ssr = boot["works"]
                .as_array()
                .map(|cards| cards_to_ssr(cards, "Works tagged"))
                .unwrap_or_default();
            let name = boot["tag"]["name"].as_str().unwrap_or("Tag").to_string();
            render(&state, &format!("{name} — Kindred"), &boot, &ssr)
        }
        Err(e) => error_page(&state, e),
    }
}

async fn fandoms_page(State(state): State<SharedState>) -> Response {
    match state.index() {
        Some(index) => {
            let boot = json!({
                "route": "fandoms",
                "fandoms": index.fandoms,
                "total": index.fandoms.len(),
            });
            let mut ssr = String::from("<h2>Fandoms</h2><ul class=\"fandom-index\">");
            for f in index.fandoms.iter().take(60) {
                ssr.push_str(&format!(
                    "<li><a href=\"/tags/{}\">{}</a> <span class=\"count\">{} works</span></li>",
                    f.id,
                    esc(&f.name),
                    f.works
                ));
            }
            ssr.push_str("</ul>");
            render(&state, "Fandoms — Kindred", &boot, &ssr)
        }
        None => error_page(&state, AppError::Warming),
    }
}

async fn about_page(State(state): State<SharedState>) -> Response {
    let boot = match state.index() {
        Some(index) => json!({
            "route": "about",
            "stats": {
                "works": index.total_works,
                "tags": index.total_tags,
                "interactions": index.interactions,
            },
            "mirror": index.mirror_version,
            "max_updated": index.max_updated,
        }),
        None => json!({"route": "about", "stats": null}),
    };
    render(
        &state,
        "About — Kindred",
        &boot,
        "<h2>About Kindred</h2><p>A reading companion over a local snapshot of the Archive of Our Own. Nothing on this site fetches from AO3 while you wait.</p>",
    )
}

async fn work_redirect(Path(id): Path<i64>) -> Response {
    redirect(format!("/works/{id}"))
}

async fn tag_redirect(Path(id): Path<u32>) -> Response {
    redirect(format!("/tags/{id}"))
}

fn redirect(to: String) -> Response {
    let mut resp = StatusCode::MOVED_PERMANENTLY.into_response();
    if let Ok(v) = HeaderValue::from_str(&to) {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    resp
}

/// The build-time sitemap, served as a file.
///
/// If it is missing the answer is a 404 with a sentence, not an empty `<urlset>`: an empty
/// sitemap tells a crawler the site has no pages, which is a worse lie than an absence.
async fn sitemap(State(state): State<SharedState>) -> Response {
    let path = state.cfg.web_dir.join("sitemap.xml");
    match std::fs::read(&path) {
        Ok(bytes) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/xml; charset=utf-8"),
            );
            resp
        }
        // No artefact? Generate it. A sitemap is a list of the pages this build already
        // knows plus one date, so refusing to serve one because a build step did not run
        // is a 404 for a document the process can spell. (It also removes the failure the
        // gate reported as "parse-failed no element found", which was an empty body from
        // a 404 — the artefact was missing on that host at that moment.)
        Err(_) => {
            let version = state
                .index()
                .map(|i| i.mirror_version.clone())
                .unwrap_or_else(|| "unknown".to_string());
            match crate::sitemap::render(&version, &state.cfg.public_base) {
                Ok(xml) => {
                    let mut resp = (StatusCode::OK, xml).into_response();
                    resp.headers_mut().insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/xml; charset=utf-8"),
                    );
                    resp
                }
                Err(_) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "sitemap.xml could not be generated\n",
                )
                    .into_response(),
            }
        }
    }
}

async fn robots() -> Response {
    let mut resp = (
        StatusCode::OK,
        "User-agent: *\nDisallow: /api/\nDisallow: /recommend\nDisallow: /eval\nDisallow: /disagree\nAllow: /\nSitemap: https://kindred.polarisocial.xyz/sitemap.xml\n",
    )
        .into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp
}

pub async fn not_found(State(state): State<SharedState>) -> Response {
    not_found_inner(&state).await
}

async fn not_found_inner(state: &Arc<AppState>) -> Response {
    let mut resp = render(
        state,
        "Not found — Kindred",
        &json!({"route": "notfound", "path": null}),
        "<h2>This page does not exist</h2><p>Check the address, or <a href=\"/\">start from the front page</a>.</p>",
    );
    *resp.status_mut() = StatusCode::NOT_FOUND;
    resp
}

/// A page-building surface's budget, checked before the pool is built.
///
/// R8: the limiter covered `/api/v1/recommend` and nothing else, while the HTML
/// `/recommend` and `/works/{id}` build the same pools and are the pages a scraper
/// would hammer. The 429 is a page, not JSON, because this is a browser surface —
/// and it carries `Retry-After` like the API's does.
pub(crate) fn page_allowed(state: &Arc<AppState>, headers: &axum::http::HeaderMap) -> AppResult<()> {
    let key = crate::api::client_key(headers);
    let limit = state.limiter.check_page(&key);
    if limit.allowed {
        Ok(())
    } else {
        Err(AppError::RateLimited(limit.retry_after))
    }
}

/// Charge the client's page budget once an answer exists.
///
/// The check happens before the work and the charge after a successful answer, the same
/// contract the API follows: a 404 seed must not eat a reader's budget, because it was
/// not a page they got to read.
pub(crate) fn page_charge(state: &Arc<AppState>, headers: &axum::http::HeaderMap) {
    state.limiter.record_page(&crate::api::client_key(headers));
}

pub(crate) fn error_page(state: &Arc<AppState>, err: AppError) -> Response {
    let status = err.status();
    let mut resp = render(
        state,
        "Something went wrong — Kindred",
        &json!({"route": "error", "code": err.code(), "message": err.to_string()}),
        &format!(
            "<h2>Something went wrong</h2><p class=\"error-code\">{}</p><p>{}</p><p><a href=\"/\">Back to the front page</a></p>",
            esc(err.code()),
            esc(&err.to_string())
        ),
    );
    *resp.status_mut() = status;
    if let AppError::RateLimited(secs) = err {
        if let Ok(v) = axum::http::HeaderValue::from_str(&secs.to_string()) {
            resp.headers_mut().insert(axum::http::header::RETRY_AFTER, v);
        }
    }
    resp
}

// ------------------------------------------------------------------ shell

pub(crate) fn render(state: &Arc<AppState>, title: &str, boot: &Value, ssr: &str) -> Response {
    let index_path = state.cfg.web_dir.join("index.html");
    let shell = match std::fs::read_to_string(&index_path) {
        Ok(s) => s,
        Err(_) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "the Svelte build is missing: run `pnpm -C web build` and point --web-dir at web/dist",
            )
                .into_response()
        }
    };
    let marker = "<div id=\"app\"></div>";
    if !shell.contains(marker) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "web/index.html has no <div id=\"app\"></div> mount point",
        )
            .into_response();
    }
    let boot_json = boot.to_string();
    let injection = format!(
        "<div id=\"app\" data-route=\"{}\" data-boot=\"{}\"><div id=\"ssr\">{}</div></div>",
        esc(boot.get("route").and_then(|r| r.as_str()).unwrap_or("unknown")),
        esc_attr(&boot_json),
        ssr
    );
    let mut html = shell.replacen(marker, &injection, 1);
    // Per-page head metadata (SPEC §6d). The shell no longer carries a site-wide
    // `noindex`: a blanket tag cannot say "index the landing page, not the mirrored work
    // pages", and that blanket tag is how R13 and R2 contradicted each other for a month.
    let meta = crate::meta::for_boot(boot, &state.cfg.public_base, title);
    let head = meta.head_tags(&state.cfg.public_base);
    if let Some(pos) = html.find("</head>") {
        html.insert_str(pos, &head);
    } else {
        html.insert_str(0, &head);
    }
    // The title is authoritative from the server so a shared link reads right
    // even before the SPA mounts.
    if let (Some(start), Some(end)) = (html.find("<title>"), html.find("</title>")) {
        if end > start {
            html.replace_range(start + 7..end, &esc(title));
        }
    } else {
        html = html.replacen("</head>", &format!("<title>{}</title></head>", esc(title)), 1);
    }
    let mut resp = (StatusCode::OK, html).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    // Pages carry a live recommendation; never let a proxy serve yesterday's.
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    resp
}

/// SPEC §6a: a prior that is invisible is a rigged recommendation presented as an objective
/// one. Where gravity applied, the page says so in words and offers the way out.
pub(crate) fn gravity_sentence(meta: &Value) -> String {
    let Some(g) = meta.get("gravity") else {
        return String::new();
    };
    let applied = g.get("applied").and_then(|v| v.as_bool()).unwrap_or(false);
    let weight = g.get("weight").and_then(|v| v.as_f64()).unwrap_or(0.0);
    if applied {
        let tags = g.get("tags").and_then(|v| v.as_u64()).unwrap_or(0);
        let works = g.get("evidence_works").and_then(|v| v.as_u64()).unwrap_or(0);
        format!(
            "<p class=\"note gravity\" data-gravity=\"applied\">Ranked with a lean of {weight:.2} \
             toward the site owner's taste — a profile of {tags} tags from {works} works they read. \
             <a href=\"?gravity=0\">Show the neutral ranking</a>.</p>"
        )
    } else {
        let reason = g
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("no owner profile");
        format!(
            "<p class=\"note gravity\" data-gravity=\"off\">No owner lean on this ranking: {}</p>",
            esc(reason)
        )
    }
}

/// The semantic axis as a sentence, in the same shape as gravity and floors: what it leaned on,
/// how hard, and the link that removes it.
pub(crate) fn embed_sentence(meta: &Value) -> String {
    let Some(e) = meta.get("embed") else {
        return String::new();
    };
    let applied = e.get("applied").and_then(|v| v.as_bool()).unwrap_or(false);
    if applied {
        let weight = e.get("weight").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let hits = e.get("hits").and_then(|v| v.as_u64()).unwrap_or(0);
        let of = e.get("of").and_then(|v| v.as_u64()).unwrap_or(0);
        // Coverage, not the size of the sidecar: "over 16,619 works" reads as a claim about the
        // ranking when 99,814 works in this pool had no vector at all.
        let cover = if of > 0 && hits == of {
            format!("text vectors on all {of} candidates")
        } else {
            format!("text vectors on {hits} of {of} candidates; the rest rank on tags alone")
        };
        format!(
            "<p class=\"note embed\" data-embed=\"applied\">Ranked with a semantic lean of \
             {weight:.2} — {cover}. \
             <a href=\"?embed=0\">Rank on tags alone</a>.</p>"
        )
    } else {
        let reason = e
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("no embeddings sidecar");
        // "weight is 0" is a choice, not a fault: the axis is off by default because it did not
        // beat tags alone on the held-out sample. Say that, and offer the knob, rather than
        // reporting a configuration value to a reader.
        if reason.contains("weight is 0") {
            format!(
                "<p class=\"note embed\" data-embed=\"off\">Ranked on tags alone — the semantic \
                 axis is off. <a href=\"?embed=0.12\">Lean on text vectors</a>.</p>"
            )
        } else {
            format!(
                "<p class=\"note embed\" data-embed=\"off\">No semantic lean on this ranking: {}</p>",
                esc(reason)
            )
        }
    }
}

/// The floors as a sentence. Same rule as gravity: the answer says what moved it, and offers the
/// link that removes the lean, or the knob is indistinguishable from a bug.
pub(crate) fn floors_sentence(meta: &Value) -> String {
    let Some(f) = meta.get("floors") else {
        return String::new();
    };
    let applied = f.get("applied").and_then(|v| v.as_bool()).unwrap_or(false);
    let hits = f.get("hits").and_then(|v| v.as_u64()).unwrap_or(0);
    let of = f.get("of").and_then(|v| v.as_u64()).unwrap_or(0);
    let names: Vec<String> = f
        .get("requested")
        .and_then(|v| v.as_array())
        .map(|rows| {
            rows.iter()
                .map(|r| {
                    let name = r.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let w = r.get("weight").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    format!("{} (−{:.0}%)", esc(name), w * 100.0)
                })
                .collect()
        })
        .unwrap_or_default();
    if applied {
        format!(
            "<p class=\"note floors\" data-floors=\"applied\">{hits} of {of} candidates carry a tag              these soft floors rank down: {}. They are still here, lower down.              <a href=\"?floors=off\">Rank without the floors</a>.</p>",
            names.join(", ")
        )
    } else {
        let reason = f
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("no floor matched");
        format!(
            "<p class=\"note floors\" data-floors=\"off\">Soft floors ({}) matched nothing: {}.</p>",
            names.join(", "),
            esc(reason)
        )
    }
}

pub(crate) fn cards_to_ssr(cards: &[Value], heading: &str) -> String {
    let mut out = String::new();
    if !heading.is_empty() {
        out.push_str(&format!("<h2>{}</h2>", esc(heading)));
    }
    out.push_str("<ul class=\"work index group\">");
    for value in cards {
        let Ok(card) = serde_json::from_value::<WorkCard>(value.clone()) else {
            continue;
        };
        let why = value.get("why").and_then(|w| w.as_str()).map(str::to_string);
        out.push_str(&blurb(&card, why.as_deref()));
    }
    out.push_str("</ul>");
    out
}

fn blurb(card: &WorkCard, why: Option<&str>) -> String {
    let mut tags = String::new();
    for tag in &card.tags {
        tags.push_str(&format!(
            "<li><a class=\"tag\" href=\"/tags/{}\">{}</a></li>",
            tag.id,
            esc(&tag.name)
        ));
    }
    let fandoms = card
        .fandoms
        .iter()
        .map(|f| {
            format!(
                "<a class=\"tag\" href=\"/tags/{}\">{}</a>",
                f.id,
                esc(&f.name)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let summary = card
        .summary
        .as_deref()
        .map(|s| {
            let trimmed: String = s.chars().take(800).collect();
            format!(
                "<h6 class=\"landmark heading\">Summary</h6><blockquote class=\"userstuff summary\">{}</blockquote>",
                esc(trimmed.trim())
            )
        })
        .unwrap_or_default();
    // SPEC §7.8: the sentence that says why this work is on the page, with its number.
    let why_html = why
        .filter(|w| !w.trim().is_empty())
        .map(|w| format!("<p class=\"why\">{}</p>", esc(w)))
        .unwrap_or_default();
    let chapters = if card.chapters.is_empty() {
        String::new()
    } else {
        format!(
            "<dt class=\"chapters\">Chapters:</dt><dd class=\"chapters\">{}</dd>",
            esc(&card.chapters)
        )
    };
    format!(
        "<li id=\"work_{id}\" class=\"work blurb group\" role=\"article\">\
           <div class=\"header module\">\
             <h4 class=\"heading\"><a href=\"/works/{id}\">{title}</a> by <span class=\"byline\">{authors}</span></h4>\
             <h5 class=\"fandoms heading\"><span class=\"landmark\">Fandoms:</span> {fandoms}</h5>\
             {why_html}\
             <p class=\"datetime\">{updated}</p>\
           </div>\
           <h6 class=\"landmark heading\">Tags</h6>\
           <ul class=\"tags commas\">{tags}</ul>\
           {summary}\
           <dl class=\"stats\">\
             <dt class=\"language\">Language:</dt><dd class=\"language\">{language}</dd>\
             <dt class=\"words\">Words:</dt><dd class=\"words\">{words}</dd>\
             {chapters}\
             <dt class=\"kudos\">Kudos:</dt><dd class=\"kudos\">{kudos}</dd>\
             <dt class=\"bookmarks\">Bookmarks:</dt><dd class=\"bookmarks\">{bookmarks}</dd>\
             <dt class=\"hits\">Hits:</dt><dd class=\"hits\">{hits}</dd>\
           </dl>\
         </li>",
        id = card.id,
        title = esc(&card.title),
        authors = esc(&card.authors.join(", ")),
        fandoms = fandoms,
        why_html = why_html,
        updated = esc(&card.updated),
        tags = tags,
        summary = summary,
        language = esc(if card.language.is_empty() { "—" } else { &card.language }),
        words = card.words,
        chapters = chapters,
        kudos = card.kudos,
        bookmarks = card.bookmarks,
        hits = card.hits,
    )
}

pub(crate) fn esc(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for c in raw.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn esc_attr(raw: &str) -> String {
    esc(raw)
}

/// Kept for the HTML that names a tag generically (e.g. a 404 body).
#[allow(dead_code)]
fn tag_label(raw: &str) -> String {
    esc(&display_tag_name(raw))
}

/// Kept for the rating badge the SPA renders; the SSR blurb omits icons.
#[allow(dead_code)]
fn rating_css(rating: &str) -> &'static str {
    rating_class(rating)
}
