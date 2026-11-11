use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, Method, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use tower_http::compression::CompressionLayer;
use tower_http::trace::TraceLayer;

use crate::engine::{Engine, RecReq};
use crate::error::{AppError, AppResult};
use crate::model::*;
use crate::pages;
use crate::rerank::{self, Spec};
use crate::AppState;

pub type SharedState = Arc<AppState>;

static REQUEST_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn router(state: SharedState) -> Router {
    let api = Router::new()
        .route("/api/v1/health", get(health))
        .route("/healthz", get(health))
        .route("/api/v1/meta", get(meta))
        .route("/api/v1/stats", get(stats))
        .route("/api/v1/mirror/status", get(mirror_status))
        .route("/api/v1/works", get(works_by_ids))
        .route("/api/v1/works/{id}", get(work))
        .route("/api/v1/tags", get(tags_search))
        .route("/api/v1/tags/{id}", get(tag))
        .route("/api/v1/fandoms", get(fandoms))
        .route("/api/v1/search", get(search))
        .route("/api/v1/tags/suggest", get(tag_suggest))
        .route("/api/v1/recommend", get(recommend).post(recommend_post))
        .route("/api/v1/rerank", post(rerank_handler))
        .route("/api/v1/rerank/spec", get(spec_handler));

    // CORS on the API (SPEC §6d): the corpus is public data and a tool that names itself
    // should be able to read it from another origin. The API is read-only except for
    // /api/v1/rerank, which takes a spec and computes — no state, no credentials, so an
    // open origin costs nothing. The mirror version is exposed so a client can see which
    // snapshot an answer came from.
    let cors = tower_http::cors::CorsLayer::new()
        .allow_origin(tower_http::cors::Any)
        .allow_methods([
            axum::http::Method::GET,
            axum::http::Method::POST,
            axum::http::Method::HEAD,
        ])
        .allow_headers(tower_http::cors::Any)
        .expose_headers([
            axum::http::HeaderName::from_static("x-kindred-mirror-version"),
            axum::http::HeaderName::from_static("etag"),
            axum::http::HeaderName::from_static("retry-after"),
        ])
        .max_age(std::time::Duration::from_secs(3600));
    let api = api.layer(cors);

    api.merge(pages::router(state.clone()))
        // A page for a page, JSON for an API. The product's fallback renders HTML with a 200-shaped body, which
        // is right for a reader who typed a wrong address and wrong for a client: `/api/v1/auth/me` answered
        // `200 text/html` on a product that has no accounts at all, so a client could not tell "no accounts" from
        // "signed in" (measured 2026-11-08). The path decides, not the caller.
        .fallback(not_found_any)
        // Inside compression, so the validator is computed on the unencoded body and
        // holds for every Accept-Encoding (which is why it is a weak validator).
        .layer(middleware::from_fn_with_state(state.clone(), weak_etag))
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn(trace_request))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security_headers,
        ))
        // Outermost: a refusal the framework emits before a handler (an unparseable body, a missing field, a wrong
        // content type) never passes through the handlers that render the envelope, so only a layer above them can
        // keep the status and give it a body a client can read. Measured 2026-11-08: `POST /api/v1/rerank {}`
        // answered `422 text/plain`.
        .layer(middleware::from_fn(envelope_refusals))
        .layer(TraceLayer::new_for_http())
        // Outermost, so a refused request costs a permit check and an envelope — not compression,
        // not security headers, not a handler.
        // Inside the first door: a request that got through can still be refused here, and that is the
        // point — 96 cheap permits do not justify 96 pool builds.
        .layer(middleware::from_fn_with_state(
            std::sync::Arc::new(tokio::sync::Semaphore::new(max_cold_from_env())),
            cold_bound,
        ))
        // Outermost of the two, so a flood is stopped for the price of one permit check before it can
        // occupy any pool-build slot at all.
        .layer(middleware::from_fn_with_state(
            std::sync::Arc::new(tokio::sync::Semaphore::new(max_concurrency_from_env())),
            concurrency_bound,
        ))
        .with_state(state)
}

/// How many requests may be in flight at once before the door says no.
///
/// **This is a bound, not a shield.** Measured 2026-11-10 (ROADMAP H5): a burst of connections took
/// the service down with `accept error: Too many open files` against a soft limit of 1024, and every
/// request then timed out — the process kept accepting nothing rather than refusing anything. Raising
/// the fd limit only moves the number at which that happens. A semaphore with try-acquire turns the
/// same burst into 503s while the service stays answerable.
///
/// 96 because the load test runs at concurrency 4 and a warm request is tens of milliseconds; a crawler
/// opening hundreds of sockets at once is the case this is for, and its requests are exactly what
/// should be refused. `KINDRED_MAX_CONCURRENCY` overrides it; 0 or garbage falls back with a warning.
pub const DEFAULT_MAX_CONCURRENCY: usize = 96;

fn max_concurrency_from_env() -> usize {
    match std::env::var("KINDRED_MAX_CONCURRENCY") {
        Ok(v) => match v.trim().parse::<usize>() {
            Ok(n) if n > 0 => n,
            _ => {
                tracing::warn!(value = %v, default = DEFAULT_MAX_CONCURRENCY, "KINDRED_MAX_CONCURRENCY unusable; using the default");
                DEFAULT_MAX_CONCURRENCY
            }
        },
        Err(_) => DEFAULT_MAX_CONCURRENCY,
    }
}

/// Routes that build a candidate pool on a cache miss — `engine::recommend`'s `pool_built` branch.
///
/// Every one of them costs a full pool build rather than arithmetic: a cold work page was measured at
/// 25 s and a cold `/recommend` at up to 400 s on a loaded host. ROADMAP H7 measured what that means
/// under the first bound: of 96 admitted requests in the 2026-11-10 burst, **none answered inside 15 s**,
/// because 96 concurrent pool builds on six cores is 96 requests queueing behind each other.
const POOL_PATHS: &[&str] = &[
    "/api/v1/recommend",
    "/api/v1/rerank",
    "/api/v1/strict",
    "/recommend",
    "/works/",
    "/work/",
    "/path/",
    "/feed/seed",
    "/disagree",
    // The tag page builds no candidate pool, but it is the same COST CLASS: `tag_payload` issues
    // six scattered reads over the 1.9 GB mirror and `neighbours` alone is 2.2 s cold over
    // `cooccurrence_edges`. Measured 2026-11-11: a 450-IP scraper walking 5 410 distinct
    // `/tags/{id}` in seven minutes held 900 sockets; every tag page ended past Cloudflare's 125 s
    // wall and the process reached its 512 blocking threads, because these routes were outside
    // both doors. A cheap route that a stranger can enumerate at request rate belongs behind one.
    "/tags/",
    "/feed/tags/",
];

fn builds_a_pool(path: &str) -> bool {
    POOL_PATHS.iter().any(|p| path.starts_with(p))
}

/// How many pool builds may run at once. `available_parallelism()` on the theory that a build is CPU
/// and disk, not IO: admitting more than the cores just lengthens every wait. `KINDRED_MAX_COLD`
/// overrides it.
fn max_cold_from_env() -> usize {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    match std::env::var("KINDRED_MAX_COLD") {
        Ok(v) => match v.trim().parse::<usize>() {
            Ok(n) if n > 0 => n,
            _ => {
                tracing::warn!(value = %v, default = cores, "KINDRED_MAX_COLD unusable; using the core count");
                cores
            }
        },
        Err(_) => cores,
    }
}

/// The second door: cheap requests pass, pool builds are limited to the cores.
async fn cold_bound(
    State(sem): State<std::sync::Arc<tokio::sync::Semaphore>>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    if !builds_a_pool(req.uri().path()) {
        return next.run(req).await;
    }
    match sem.clone().try_acquire_owned() {
        Ok(_permit) => next.run(req).await,
        Err(_) => {
            tracing::warn!(path = %req.uri().path(), "pool-build bound reached; refusing a cold request");
            AppError::Unavailable(
                "too many cold requests at once (each needs a candidate pool); retry shortly".into(),
            )
            .into_response()
        }
    }
}

/// The door. Health is exempt on purpose: a monitor has to be able to see the patient while the ward
/// is full, and `/api/v1/health` answers from memory without touching the corpus.
async fn concurrency_bound(
    State(sem): State<std::sync::Arc<tokio::sync::Semaphore>>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    if req.uri().path() == "/api/v1/health" {
        return next.run(req).await;
    }
    match sem.clone().try_acquire_owned() {
        // The permit lives until this future completes, which is the response being built — a
        // request that holds the door open for a cold pool build is exactly what the count is for.
        Ok(_permit) => next.run(req).await,
        Err(_) => {
            tracing::warn!(path = %req.uri().path(), "concurrency bound reached; refusing rather than queueing");
            AppError::Unavailable("too many concurrent requests; retry shortly".into()).into_response()
        }
    }
}

/// Runs a blocking corpus query off the async reactor. Every handler that touches
/// SQLite goes through here; a query on the reactor would stall every connection.
async fn blocking<T, F>(state: SharedState, f: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> AppResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || f(&state))
        .await
        .map_err(|e| AppError::Internal(format!("worker join: {e}")))?
}

fn engine(state: &AppState) -> AppResult<Engine> {
    let index = state.index().ok_or(AppError::Warming)?;
    // One constructor for pages and API alike: a pool built by a page must be
    // reusable by an API call on the same seed, and vice versa.
    Ok(Engine::new(state.corpus.clone(), index)
        .with_cache(state.pool_cache.clone())
        .with_profile(state.owner_profile.clone())
        .with_graph(state.tag_graph.clone())
        .with_embeddings(state.embed.clone()))
}

// ---------------------------------------------------------------- health

/// What this service is, in the estate's shape (M72-05).
///
/// Deliberately not folded into `/healthz`: liveness is a boolean a supervisor reads every few seconds, and a
/// document describing the product is read by a person once. Two readers, two answers, one shape each.
async fn meta(State(state): State<SharedState>) -> Json<serde_json::Value> {
    Json(json!({
        "name": "kindred",
        "version": state.version,
        "build": state.version,
        "api_version": "v1",
        "environment": state.cfg.mode,
        // Set on the host (`KINDRED_BASE_URL`); the fallback is the canonical name rather than a private
        // address, because a wrong public URL in a document is worse than a missing one.
        "base_url": std::env::var("KINDRED_BASE_URL")
            .unwrap_or_else(|_| "https://kindred.polarisocial.xyz".to_owned()),
    }))
}

async fn health(State(state): State<SharedState>) -> Response {
    let index = state.index();
    // Ready means "the corpus is answerable", not "a recommendation is already warm".
    // Conflating the two put the site into a 503 for 15+ minutes after every restart on a
    // loaded host: the warm is a cold pool build, and a cold pool build is exactly what
    // this host is slow at. The warm is reported separately (`warm`) so a monitoring probe
    // can tell "serving, first recommend will be slow" from "not loaded".
    let loaded = index.is_some();
    let warm = state.ready.load(Ordering::Relaxed) && loaded;
    let body = json!({
        // The estate contract's name for "this process is serving" (M72-05). `ok` stays: it is the older
        // name and the one this product's own gate reads.
        "status": if loaded { "ok" } else { "degraded" },
        "ok": loaded,
        "index_loaded": loaded,
        "warm": warm,
        "version": state.version,
        "uptime_s": state.started.elapsed().as_secs(),
        "mirror_version": index.as_ref().map(|i| i.mirror_version.clone()),
        "works": index.as_ref().map(|i| i.total_works),
        "tags": index.as_ref().map(|i| i.total_tags),
        "mode": state.cfg.mode,
        // Named, never implied: the state DB is a different file with a
        // different contract, and "immutable" is the promise "no writer runs".
        "state_db": state.state_db.as_ref().map(|d| d.mode()),
        // Not a pointer check: this is the startup probe's actual result, so a
        // build that loads the index but cannot rank is visible as ok:false (R18).
        // A live corpus makes "has this process looked at the file lately?" a real
        // question. `reloads` moves only on a completed rebuild; `reloading` says a
        // build is in flight, which is when latency is worth explaining rather than
        // investigating.
        // The search snapshot is a second corpus-derived artefact; a reader who asks
        // "is search working?" deserves the same answer shape as the mirror.
        "search": search_status(&state),
        // The semantic axis is a third. `loaded` with `off` means the sidecar is from a
        // different mirror and the server is refusing to lean on it — a state worth naming.
        "embed": match state.embed.as_ref() {
            Some(e) => json!({
                "loaded": true,
                "dims": e.dims,
                "works": e.works(),
                "tags": e.tags(),
                "stamp": e.stamp,
                "weight": state.cfg.embed_weight,
            }),
            None => json!({ "loaded": false, "weight": state.cfg.embed_weight }),
        },
        // B12: the per-profile ceilings this build enforces, and which profiles are disabled.
        // Published so a client (and the gate) can read them without spending API budget.
        "algo_budget": crate::tune::ALGO_BUDGET_MS
            .iter()
            .map(|(n, ms)| (n.to_string(), json!(ms)))
            .collect::<serde_json::Map<_, _>>(),
        "algo_kill": state.cfg.algo_kill,
        // R8: the two budgets the limiter enforces, so a client can plan instead of
        // discovering the ceiling by hitting it, and the gate can assert both exist.
        "limits": json!({
            "api_hour": state.cfg.rate_hour,
            "api_day": state.cfg.rate_day,
            "page_hour": state.cfg.rate_page_hour,
            "page_day": state.cfg.rate_page_day,
        }),
        "mirror_reload": json!({
            "reloads": state.reloads.load(std::sync::atomic::Ordering::Relaxed),
            "last_ms": state.last_reload_ms.load(std::sync::atomic::Ordering::Relaxed),
            "running": state.reloading.load(std::sync::atomic::Ordering::Relaxed),
        }),
        "self_test": state
            .self_test
            .read()
            .map(|t| json!({
                "seed": t.seed,
                "items": t.items,
                "took_ms": t.took_ms,
                "ok": t.ok,
            }))
            .unwrap_or_else(|_| json!(null)),
    });
    if loaded {
        (StatusCode::OK, Json(body)).into_response()
    } else {
        let mut resp = (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "status": "degraded",
                "ok": false,
                "index_loaded": false,
                "warm": false,
                "reason": "warming: the corpus index is still loading",
                "uptime_s": state.started.elapsed().as_secs(),
            })),
        )
            .into_response();
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
        resp
    }
}

async fn stats(State(state): State<SharedState>) -> AppResult<Response> {
    let index = state.index().ok_or(AppError::Warming)?;
    let counts = state.corpus.counts()?;
    let tune = crate::tune::Tune::by_name(&state.cfg.tune);
    Ok(Json(json!({
        "totals": {
            "works": index.total_works,
            "tags": index.total_tags,
            "interactions": counts.interactions,
            "fandoms": index.fandoms.len(),
        },
        "mirror": {
            "version": index.mirror_version,
            "max_updated": index.max_updated,
            "built_at_unix": index.built_at,
            "corpus_bytes": std::fs::metadata(state.cfg.corpus.clone()).map(|m| m.len()).unwrap_or(0),
        },
        "engine": {
            "tune": tune.name,
            "weights": tune.weights,
            "mmr_lambda": tune.mmr_lambda,
            "signals": crate::tune::SIGNALS,
            // `embedding` is NOT missing any more: it ships as a capped prior on `&embed=`
            // (`src/embed.rs`), which is why it is not in `signals`. The note said otherwise for a
            // release after the axis landed, and `/stats` is where a reader goes to find out what
            // this build can and cannot do.
            "degraded": ["als"],
            "note": "als is not implemented in the Rust port; text embeddings ship as a capped prior on &embed= rather than as an eighth signal, so sum(w)=1 survives",
        },
        "search": {
            "scope": ["title", "authors"],
            "note": "summary text is not indexed in this port; that is a stated limitation, not a silent miss",
        },
        "version": state.version,
        "uptime_s": state.started.elapsed().as_secs(),
    })).into_response())
}

async fn mirror_status(State(state): State<SharedState>) -> AppResult<Response> {
    let index = state.index().ok_or(AppError::Warming)?;
    Ok(Json(json!({
        "version": index.mirror_version,
        "max_updated": index.max_updated,
        "works": index.total_works,
        "tags": index.total_tags,
        "interactions": index.interactions,
        "corpus_bytes": std::fs::metadata(state.cfg.corpus.clone()).map(|m| m.len()).unwrap_or(0),
        "index_built_at_unix": index.built_at,
        "age_days": {
            "max_updated": index.max_updated
        },
    }))
    .into_response())
}

// ---------------------------------------------------------------- works

pub async fn work_payload(state: &AppState, id: i64) -> AppResult<WorkCard> {
    let eng = engine(state)?;
    eng.card(id)?.ok_or(AppError::WorkNotFound(id))
}
async fn work(State(state): State<SharedState>, Path(id): Path<i64>) -> AppResult<Response> {
    let card = blocking(state, move |s| {
        let eng = engine(s)?;
        eng.card(id)?.ok_or(AppError::WorkNotFound(id))
    })
    .await?;
    Ok(
        Json(serde_json::to_value(card).map_err(|e| AppError::Internal(e.to_string()))?)
            .into_response(),
    )
}

async fn works_by_ids(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> AppResult<Response> {
    let raw = q.get("ids").cloned().unwrap_or_default();
    let ids: Vec<i64> = raw
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .take(100)
        .collect();
    if ids.is_empty() {
        return Err(AppError::BadRequest(
            "ids=1,2,3 is required (max 100)".into(),
        ));
    }
    let cards = blocking(state, move |s| {
        let eng = engine(s)?;
        let mut out = Vec::new();
        for id in ids {
            if let Some(c) = eng.card(id)? {
                out.push(c);
            }
        }
        Ok(out)
    })
    .await?;
    Ok(
        Json(serde_json::to_value(cards).map_err(|e| AppError::Internal(e.to_string()))?)
            .into_response(),
    )
}

// ---------------------------------------------------------------- tags & fandoms

async fn tag(State(state): State<SharedState>, Path(id): Path<u32>) -> AppResult<Response> {
    let payload = blocking(state, move |s| tag_payload(s, id)).await?;
    Ok(Json(payload).into_response())
}

/// The top works carrying one tag.
///
/// The mirror answers this with a join over `work_tags` plus `ORDER BY kudos`, which measured
/// 60 s on a popular tag and 95 s under load — every /tags/{id} page, its API and its feed were
/// paying it. The snapshot carries the same columns and an index on `tag_id`, so it answers
/// first and the mirror is the fallback, not the path.
pub fn works_for_tag(state: &AppState, id: u32, limit: u32, offset: u32) -> AppResult<Vec<crate::model::WorkFull>> {
    if let Some(g) = state.tag_graph.as_ref() {
        match g.works_for_tag(id, limit, offset) {
            Ok(works) => return Ok(works),
            Err(e) => tracing::warn!(why = %e, tag = id, "snapshot tag works failed; reading the mirror"),
        }
    }
    state.corpus.works_by_tag(id, limit, offset)
}

pub fn tag_payload(state: &AppState, id: u32) -> AppResult<serde_json::Value> {
    let index = state.index().ok_or(AppError::Warming)?;
    let (_, name) = state.corpus.tag_row(id)?.ok_or(AppError::TagNotFound(id))?;
    let support = state.corpus.tag_support(id)?;
    let works = works_for_tag(state, id, 50, 0)?;
    let neighbours = state.corpus.neighbours(&[id], 20)?;
    let work_ids: Vec<i64> = works.iter().map(|w| w.lite.id).collect();
    let summaries = engine(state)?.summaries(&work_ids)?;
    let tags_by_work = state.corpus.tags_for_works(&work_ids)?;
    let cards: Vec<WorkCard> = works
        .iter()
        .map(|w| {
            crate::engine::card_from(
                &w.lite,
                tags_by_work.get(&w.lite.id).cloned().unwrap_or_default(),
                summaries.get(&w.lite.id).cloned().flatten(),
            )
        })
        .collect();
    let related: Vec<RelatedTag> = neighbours
        .into_iter()
        .filter_map(|(tid, count)| {
            let n = index.tag_name(tid)?;
            Some(RelatedTag {
                id: tid,
                name: display_tag_name(n),
                count,
                association: (count as f64) / (support.max(1) as f64),
            })
        })
        .take(20)
        .collect();
    Ok(json!({
        "tag": {
            "id": id,
            "name": display_tag_name(&name),
            "kind": classify_tag(&name, ""),
            "support": support,
        },
        "works": cards,
        "related": related,
    }))
}

async fn tags_search(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> AppResult<Response> {
    let query = q.get("q").cloned().unwrap_or_default();
    if query.trim().is_empty() {
        return Err(AppError::BadRequest("q= is required".into()));
    }
    let limit: u32 = q
        .get("limit")
        .and_then(|v| v.parse().ok())
        .unwrap_or(20)
        .min(100);
    let tags = blocking(state, move |s| s.corpus.tags_prefix(&query, limit)).await?;
    let out: Vec<serde_json::Value> = tags
        .into_iter()
        .map(|(id, name)| {
            json!({
                "id": id,
                "name": display_tag_name(&name),
                "kind": classify_tag(&name, ""),
            })
        })
        .collect();
    Ok(Json(json!({"tags": out})).into_response())
}

async fn fandoms(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> AppResult<Response> {
    let index = state.index().ok_or(AppError::Warming)?;
    let limit: usize = q
        .get("limit")
        .and_then(|v| v.parse().ok())
        .unwrap_or(100)
        .min(500);
    let query = q.get("q").map(|s| s.to_ascii_lowercase());
    let list: Vec<&crate::index::Fandom> = index
        .fandoms
        .iter()
        .filter(|f| {
            query
                .as_ref()
                .map(|q| f.name.to_ascii_lowercase().contains(q))
                .unwrap_or(true)
        })
        .take(limit)
        .collect();
    Ok(Json(json!({"fandoms": list, "total": index.fandoms.len()})).into_response())
}

// ---------------------------------------------------------------- search

async fn search(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> AppResult<Response> {
    let query = q.get("q").cloned().unwrap_or_default();
    if query.trim().is_empty() {
        return Err(AppError::BadRequest("q= is required".into()));
    }
    let sort = match q.get("sort") {
        Some(s) if !s.trim().is_empty() => {
            Some(crate::searchq::Sort::parse(s).map_err(AppError::BadRequest)?)
        }
        _ => None,
    };
    let page: usize = q
        .get("page")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .max(1);
    // A limit of zero would return an empty page and a page number that goes nowhere; a
    // limit of a million would let one request read the whole corpus.
    let limit: usize = q
        .get("limit")
        .and_then(|v| v.parse().ok())
        .unwrap_or(50)
        .clamp(1, 100);
    let want_facets = matches!(
        q.get("facets").map(String::as_str),
        Some("1") | Some("true")
    );
    let payload = blocking(state, move |s| {
        search_payload(s, &query, sort, page, limit, want_facets)
    })
    .await?;
    Ok(Json(payload).into_response())
}

/// One search, in the language `src/searchq.rs` documents.
///
/// Falls back to the index's substring scan **only** when no search snapshot exists, and
/// says so in `degraded`: a fallback that looks like the real thing is how a weaker
/// search passes for a stronger one.
/// The snapshot's `meta`, cached for a minute.
///
/// Opening a 505 MB database on every health check is how a monitoring probe becomes a
/// load source: the cached value costs nothing and can be a minute stale, which for a
/// build stamp is not stale at all.
fn search_status(state: &AppState) -> serde_json::Value {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, serde_json::Value)>> = Mutex::new(None);

    let mut guard = match CACHE.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some((at, value)) = guard.as_ref() {
        if at.elapsed() < Duration::from_secs(60) {
            return value.clone();
        }
    }
    let value = match crate::search_db::describe(&state.cfg.search_db) {
        Ok(meta) => json!({"ok": true, "meta": meta}),
        Err(_) => json!({"ok": false, "path": state.cfg.search_db.display().to_string()}),
    };
    *guard = Some((Instant::now(), value.clone()));
    value
}

pub fn search_payload(
    state: &AppState,
    raw: &str,
    sort: Option<crate::searchq::Sort>,
    page: usize,
    limit: usize,
    want_facets: bool,
) -> AppResult<serde_json::Value> {
    let index = state.index().ok_or(AppError::Warming)?;
    let mut query = crate::searchq::parse(raw).map_err(AppError::BadRequest)?;
    if let Some(sort) = sort {
        query.sort = sort;
    }
    query.limit = limit;
    query.offset = (page - 1) * limit;

    let mut degraded: Option<String> = None;
    // Whether relevance was available, and the sentence to print when it was not. A page
    // ordered by popularity because the text sat inside an OR must say so rather than
    // let its reader believe the order is meaningful.
    let mut ranking = crate::searchq::Ranking::None;
    let (ids, total, facets, took_ms) = if crate::search_db::available(&state.cfg.search_db) {
        let q = query.clone();
        let path = state.cfg.search_db.clone();
        let res = crate::search_db::search(&path, &q)?;
        ranking = res.ranking;
        let facets = if want_facets {
            crate::search_db::facets(&path, &q, 8)?
        } else {
            Vec::new()
        };
        (res.ids, res.total, facets, res.took_ms)
    } else {
        // No snapshot: substring title/author match, kudos order. Named, not hidden.
        degraded = Some(format!(
            "no search index at {} — this is a title/author substring match, not the \
             full language; run `kindred-rs build-search`",
            state.cfg.search_db.display()
        ));
        let hits = index.search(raw, limit);
        let ids: Vec<i64> = hits.iter().map(|w| w.id).collect();
        let total = ids.len() as i64;
        (ids, total, Vec::new(), 0)
    };

    // One bulk read for the page's tags and summaries, not one per work: the search
    // snapshot carries no tag text, and 50 round trips per query is how a 20 ms search
    // measures 400 ms.
    let works: Vec<&crate::model::WorkLite> = ids.iter().filter_map(|id| index.work(*id)).collect();
    let page_ids: Vec<i64> = works.iter().map(|w| w.id).collect();
    let tags = state.corpus.tags_for_works(&page_ids)?;
    let summaries = engine(state)?.summaries(&page_ids)?;
    let cards: Vec<WorkCard> = works
        .iter()
        .map(|w| {
            crate::engine::card_from(
                w,
                tags.get(&w.id).cloned().unwrap_or_default(),
                summaries.get(&w.id).cloned().flatten(),
            )
        })
        .collect();

    Ok(json!({
        "q": raw,
        "sort": query.sort.name(),
        "ranking": ranking.name(),
        "ranking_note": ranking.note(),
        "page": page,
        "limit": limit,
        "total": total,
        "count": cards.len(),
        "took_ms": took_ms,
        "understood": query.describe(),
        "facets": facets
            .iter()
            .map(|(kind, name, n)| json!({"kind": kind, "name": name, "count": n}))
            .collect::<Vec<_>>(),
        "works": cards,
        "scope": ["title", "authors", "summary", "tags", "numbers", "dates"],
        "degraded": degraded,
    }))
}

/// Tag completion for the search box. `?q=` is a prefix, not a query.
async fn tag_suggest(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
) -> AppResult<Response> {
    let prefix = q.get("q").cloned().unwrap_or_default();
    if prefix.trim().is_empty() {
        return Err(AppError::BadRequest("q= is required".into()));
    }
    let limit: usize = q
        .get("limit")
        .and_then(|v| v.parse().ok())
        .unwrap_or(8)
        .clamp(1, 25);
    let path = state.cfg.search_db.clone();
    if !crate::search_db::available(&path) {
        return Ok(Json(json!({"suggestions": [], "note": "no search index"})).into_response());
    }
    let hits = blocking(state, move |_s| {
        crate::search_db::suggest(&path, prefix.trim(), limit).map_err(|e| {
            crate::error::AppError::BadRequest(format!("tag suggestions unavailable: {e}"))
        })
    })
    .await?;
    Ok(Json(json!({
        "suggestions": hits
            .iter()
            .map(|(kind, name, n)| json!({"kind": kind, "name": name, "works": n}))
            .collect::<Vec<_>>()
    }))
    .into_response())
}

// ---------------------------------------------------------------- recommend

fn parse_seed(state: &AppState, raw: &str) -> AppResult<i64> {
    let index = state.index().ok_or(AppError::Warming)?;
    index
        .work_for_url_or_id(raw)
        .ok_or_else(|| AppError::InvalidSeed(raw.to_string()))
}

async fn recommend(
    State(state): State<SharedState>,
    Query(q): Query<HashMap<String, String>>,
    headers: axum::http::HeaderMap,
) -> AppResult<Response> {
    let seed_raw = q.get("seed").cloned().unwrap_or_default();
    if seed_raw.trim().is_empty() {
        return Err(AppError::BadRequest("seed= is required".into()));
    }
    let n: usize = q.get("n").and_then(|v| v.parse().ok()).unwrap_or(20);
    let pool: usize = q
        .get("pool")
        .and_then(|v| v.parse().ok())
        .unwrap_or(state.cfg.pool_cap as usize);
    let tune = q
        .get("tune")
        .cloned()
        .unwrap_or_else(|| state.cfg.tune.clone());
    let algo = q
        .get("algo")
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty());
    let overrides = crate::tune::parse_overrides(q.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let floor_raw = q.get("floor").cloned();
    let embed_raw = q.get("embed").cloned();
    let floors_off = q
        .get("floors")
        .map(|v| v.trim().eq_ignore_ascii_case("off"))
        .unwrap_or(false);
    recommend_inner(
        state,
        headers,
        seed_raw,
        n,
        pool,
        tune,
        algo,
        overrides,
        floor_raw,
        embed_raw,
        floors_off,
    )
    .await
}

async fn recommend_post(
    State(state): State<SharedState>,
    headers: axum::http::HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> AppResult<Response> {
    let seed_raw = body
        .get("seed")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::BadRequest("seed is required".into()))?
        .to_string();
    let n = body.get("n").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
    let pool = body
        .get("pool")
        .and_then(|v| v.as_u64())
        .unwrap_or(state.cfg.pool_cap as u64) as usize;
    let tune = body
        .get("tune")
        .and_then(|v| v.as_str())
        .unwrap_or(&state.cfg.tune)
        .to_string();
    let algo = body
        .get("algo")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let overrides: std::collections::BTreeMap<String, f64> = body
        .get("w")
        .and_then(|v| v.as_object())
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| v.as_f64().map(|x| (k.clone(), x)))
                .collect()
        })
        .unwrap_or_default();
    let floor_raw = body
        .get("floor")
        .and_then(|v| v.as_str().map(|s| s.to_string()));
    let embed_raw = body
        .get("embed")
        .and_then(|v| v.as_str().map(|s| s.to_string()).or_else(|| v.as_f64().map(|f| f.to_string())));
    let floors_off = body
        .get("floors")
        .and_then(|v| v.as_str())
        .map(|v| v.trim().eq_ignore_ascii_case("off"))
        .unwrap_or(false);
    recommend_inner(
        state,
        headers,
        seed_raw,
        n,
        pool,
        tune,
        algo,
        overrides,
        floor_raw,
        embed_raw,
        floors_off,
    )
    .await
}

async fn recommend_inner(
    state: SharedState,
    headers: axum::http::HeaderMap,
    seed_raw: String,
    n: usize,
    pool: usize,
    tune: String,
    algo: Option<String>,
    overrides: std::collections::BTreeMap<String, f64>,
    floor_raw: Option<String>,
    embed_raw: Option<String>,
    floors_off: bool,
) -> AppResult<Response> {
    let key = client_key(&headers);
    let limit = state.limiter.check(&key);
    if !limit.allowed {
        return Err(AppError::RateLimited(limit.retry_after));
    }

    // B12 kill switch: a profile named in KINDRED_ALGO_KILL is refused by name, and an
    // unknown profile is refused with the list of ones this build has, rather than being
    // silently ignored (silently ignoring an unknown algo means returning the default
    // ranking under a name the caller chose).
    if let Some(name) = algo.as_deref() {
        if state.cfg.algo_kill.iter().any(|k| k == name) {
            return Err(AppError::BadRequest(format!(
                "profile {name:?} is disabled by KINDRED_ALGO_KILL"
            )));
        }
        if crate::tune::budget_ms(name).is_none() {
            return Err(AppError::BadRequest(format!(
                "unknown algorithm {name:?}; this build has {}",
                crate::tune::algo_names().join(", ")
            )));
        }
    }

    let seed = parse_seed(&state, &seed_raw)?;
    let max_results = state.cfg.max_results as usize;
    if n == 0 || n > max_results {
        return Err(AppError::BadRequest(format!(
            "n must be between 1 and {max_results} (configured max_results)"
        )));
    }
    if pool > state.cfg.pool_cap as usize {
        return Err(AppError::BadRequest(format!(
            "pool must be <= {} (configured pool_cap)",
            state.cfg.pool_cap
        )));
    }

    let mut tune = tune;
    if !matches!(tune.as_str(), "full" | "lite" | "quality") {
        tune = state.cfg.tune.clone();
    }
    let tune_for_work = tune.clone();
    let algo_for_work = algo.clone();
    let overrides_for_work = overrides.clone();
    // SPEC §6a: /api/v1/recommend is a discovery surface, and the per-request override is
    // The prior's weight is operator configuration only: a request parameter that set it would
    // announce that the prior exists.
    // for the same reason it is a startup error in config.
    let gravity = state.cfg.gravity;
    // Same policy-at-the-edge rule as `&floor=name:weight`, which adds to the instance's
    // defaults, `&floors=off` removes them, and a bad weight is a 400 with the cap in it.
    let floors =
        crate::pages::resolve_floors_raw(&state, floor_raw.as_deref(), floors_off)?;
    // The semantic axis: same policy at the edge, same 400 above the cap.
    let embed = crate::pages::resolve_embed(&state, embed_raw.as_deref())?;
    let resp = blocking(state.clone(), move |s| {
        let eng = engine(s)?;
        eng.recommend(
            seed,
            &RecReq::new(n, pool, tune_for_work)
                .with_algo(algo_for_work)
                .with_overrides(overrides_for_work)
                .with_gravity(Some(gravity))
                .with_embed(Some(embed))
                .with_floors(floors.clone()),
        )
    })
    .await?;

    // Count only the requests that produced an answer: a 404 seed must not eat
    // a reader's budget.
    state.limiter.record(&key);
    let mut value = serde_json::to_value(resp).map_err(|e| AppError::Internal(e.to_string()))?;
    // B12: the answer carries the ceiling it was measured against, and says so when it
    // crossed it. Over budget is a DEGRADED answer, named — not a silent 3-second reply.
    if let (Some(name), Some(obj)) = (algo.as_deref(), value.as_object_mut()) {
        if let Some(budget) = crate::tune::budget_ms(name) {
            let took = obj.get("took_ms").and_then(|v| v.as_u64()).unwrap_or(0);
            obj.insert("algo".into(), serde_json::json!(name));
            obj.insert("budget_ms".into(), serde_json::json!(budget));
            if took > budget {
                obj.insert("over_budget".into(), serde_json::json!(true));
                if let Some(d) = obj.get_mut("degraded").and_then(|v| v.as_array_mut()) {
                    d.push(serde_json::json!(format!("over_budget:{name}")));
                }
            }
        }
    }
    Ok(Json(value).into_response())
}

pub(crate) fn client_key(headers: &axum::http::HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_string())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "unknown".into())
}

// ---------------------------------------------------------------- rerank

async fn spec_handler() -> Response {
    let spec = Spec::load();
    match serde_json::to_value(&spec) {
        Ok(v) => {
            let mut resp = Json(json!({
                "spec": v,
                "raw": serde_json::from_str::<serde_json::Value>(rerank::SPEC_JSON).unwrap_or_default(),
            }))
            .into_response();
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            );
            resp
        }
        Err(e) => AppError::Internal(e.to_string()).into_response(),
    }
}

async fn rerank_handler(Json(body): Json<serde_json::Value>) -> AppResult<Response> {
    let pool = body
        .get("pool")
        .and_then(|v| v.as_array())
        .ok_or_else(|| AppError::BadRequest("pool must be an array of scored items".into()))?;
    if pool.len() > 5000 {
        return Err(AppError::BadRequest("pool exceeds 5000 items".into()));
    }
    let spec = match body.get("spec") {
        Some(v) => serde_json::from_value::<Spec>(v.clone())
            .map_err(|e| AppError::BadRequest(format!("invalid spec: {e}")))?,
        None => Spec::load(),
    };
    let weights = body.get("weights").and_then(|v| {
        serde_json::from_value::<std::collections::BTreeMap<String, f64>>(v.clone()).ok()
    });
    let weights = spec.weights(weights.as_ref());
    let out = rerank::apply(pool, &spec, &weights);
    Ok(Json(json!({
        "results": out,
        "weights": weights,
        "spec_version": spec.version,
    }))
    .into_response())
}

// ---------------------------------------------------------------- middleware

/// Give a framework-level refusal the estate's envelope, keeping its status.
///
/// Only `/api` paths, only non-JSON responses: a page, an image or a stream is not a refusal. The code is derived
/// from the status rather than invented per route, because the framework is the one that chose the status.
async fn envelope_refusals(req: Request<axum::body::Body>, next: Next) -> Response {
    use axum::http::header::CONTENT_TYPE;

    let is_api = is_api_path(req.uri().path());
    let response = next.run(req).await;
    if !is_api || response.status().is_success() || response.status().is_redirection() {
        return response;
    }
    let already_json = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if already_json {
        return response;
    }

    let status = response.status();
    let code = match status.as_u16() {
        400 => "BAD_REQUEST",
        401 => "AUTH_REQUIRED",
        403 => "FORBIDDEN",
        404 => "NOT_FOUND",
        405 => "METHOD_NOT_ALLOWED",
        408 => "REQUEST_TIMEOUT",
        413 => "PAYLOAD_TOO_LARGE",
        415 => "UNSUPPORTED_MEDIA_TYPE",
        422 => "UNPROCESSABLE_ENTITY",
        429 => "RATE_LIMITED",
        503 => "UNAVAILABLE",
        _ => "INTERNAL",
    };
    let id = format!(
        "{}-{}",
        std::process::id(),
        REQUEST_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let mut shaped = (
        status,
        Json(json!({
            "error": {
                "code": code,
                "message": status.canonical_reason().unwrap_or("refused"),
                "request_id": id,
            }
        })),
    )
        .into_response();
    if let Ok(value) = HeaderValue::from_str(&id) {
        shaped.headers_mut().insert("x-request-id", value);
    }
    shaped
}

/// Whether a path is an API address. A segment, not a prefix: `/apiary` is a page.
fn is_api_path(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/")
}

/// The one fallback: a page under `/`, the estate's envelope under `/api/`.
async fn not_found_any(State(state): State<SharedState>, req: Request<axum::body::Body>) -> Response {
    if is_api_path(req.uri().path()) {
        return AppError::RouteNotFound.into_response();
    }
    pages::not_found(State(state)).await
}

async fn trace_request(req: Request<axum::body::Body>, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let started = std::time::Instant::now();
    let id = REQUEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let request_id = format!("{}-{}", std::process::id(), id);
    let mut resp = next.run(req).await;
    let ms = started.elapsed().as_millis() as u64;
    let status = resp.status().as_u16();
    tracing::info!(method = %method, path = %path, status, ms, request_id = id, "request");
    if let Ok(v) = HeaderValue::from_str(&request_id) {
        resp.headers_mut().insert("x-request-id", v);
    }
    // ── the id reaches the body, not only the header (estate M72-04) ──────────────────────────────
    //
    // `AppError::into_response` runs inside the handler, before this middleware exists, so the envelope
    // it renders has `code` and `message` and no way to know the request. A client that reports "got
    // WORK_NOT_FOUND" has no handle to quote; the header is not something a bug report carries. So a
    // refusal is re-serialised here, adding the field and nothing else — the handler's decision about
    // status, code and message is untouched, which is why this is a translation and not a second
    // implementation.
    if resp.status().is_client_error() || resp.status().is_server_error() {
        resp = attach_request_id(resp, &request_id).await;
    }
    resp
}

/// Add `error.request_id` to a JSON refusal, leaving every other byte of the answer as it was.
async fn attach_request_id(resp: Response, request_id: &str) -> Response {
    use axum::http::header::CONTENT_TYPE;

    let is_json = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if !is_json {
        return resp;
    }

    let (mut parts, body) = resp.into_parts();
    let Ok(bytes) = to_bytes(body, 64 * 1024).await else {
        // A body we cannot buffer is a body we do not reshape: an empty 500 is worse than an unlabelled one.
        return Response::from_parts(parts, Body::empty());
    };
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    if let Some(error) = value.get_mut("error").and_then(|e| e.as_object_mut()) {
        error
            .entry("request_id")
            .or_insert_with(|| serde_json::json!(request_id));
        let rendered = serde_json::to_vec(&value).unwrap_or_else(|_| bytes.to_vec());
        // The body changed, so a Content-Length that survived the handler would truncate it.
        parts.headers.remove(header::CONTENT_LENGTH);
        return Response::from_parts(parts, Body::from(rendered));
    }
    Response::from_parts(parts, Body::from(bytes))
}

/// A weak ETag over the response body, so a repeat view of an unchanged page costs
/// a 304 instead of 80 KB (R11). The corpus is immutable between mirror rebuilds, but
/// the page also depends on the query string — so the hash covers both, and nothing
/// depends on the clock.
///
/// Weak (`W/`) on purpose: this layer sits *under* gzip, so the same resource has two
/// byte-identical-but-differently-encoded forms, which is exactly what a weak
/// validator is defined to permit.
async fn weak_etag(State(state): State<SharedState>, req: Request<Body>, next: Next) -> Response {
    use std::hash::{Hash, Hasher};

    let inm = req
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let is_get = req.method() == Method::GET;
    let key = format!("{}?{}", req.uri().path(), req.uri().query().unwrap_or(""));

    // The API is a function of (mirror, path, query) — its payload carries
    // `took_ms`, which must keep varying for the client, so hashing the body would
    // make every response unique and the validator useless. Pages are the other way
    // round: their bytes ARE the contract, so they are hashed after `page_meta()`
    // removed the two per-request fields.
    let structural = key.starts_with("/api/v1/");
    let version = state
        .index
        .read()
        .ok()
        .and_then(|g| g.as_ref().map(|i| i.mirror_version.clone()))
        .unwrap_or_default();

    let resp = next.run(req).await;
    if !is_get || resp.status() != StatusCode::OK {
        return resp;
    }
    let ct = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !(ct.starts_with("text/html") || ct.starts_with("application/json")) {
        return resp;
    }

    let (mut parts, body) = resp.into_parts();
    let bytes = match to_bytes(body, 8 << 20).await {
        Ok(b) => b,
        // A body too large to buffer is served unvalidated rather than truncated.
        Err(_) => return Response::from_parts(parts, Body::empty()),
    };

    let mut h = std::collections::hash_map::DefaultHasher::new();
    version.hash(&mut h);
    key.hash(&mut h);
    if !structural {
        bytes.hash(&mut h);
    }
    let tag = format!("W/\"{:016x}\"", h.finish());

    if let Some(inm) = inm {
        if inm.split(',').any(|t| t.trim() == tag) {
            parts.status = StatusCode::NOT_MODIFIED;
            if let Ok(v) = HeaderValue::from_str(&tag) {
                parts.headers.insert(header::ETAG, v);
            }
            return Response::from_parts(parts, Body::empty());
        }
    }
    if let Ok(v) = HeaderValue::from_str(&tag) {
        parts.headers.insert(header::ETAG, v);
    }
    Response::from_parts(parts, Body::from(bytes))
}

async fn security_headers(
    State(state): State<SharedState>,
    req: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.insert(
        "content-security-policy",
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' data:; style-src 'self'; script-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
        ),
    );
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert(
        "referrer-policy",
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    h.insert(
        "permissions-policy",
        HeaderValue::from_static("interest-cohort=()"),
    );
    let mirror = state
        .index()
        .map(|i| i.mirror_version.clone())
        .unwrap_or_else(|| "warming".into());
    match HeaderValue::from_str(&mirror) {
        Ok(v) => {
            h.insert("x-kindred-mirror-version", v);
        }
        Err(_) => {
            // A header that cannot be spelled is a header the client does not get, and a
            // silent absence is how the gate found this. Say so, and still answer.
            tracing::warn!(version = %mirror, "mirror version is not a legal header value");
            h.insert(
                "x-kindred-mirror-version",
                HeaderValue::from_static("unknown"),
            );
        }
    }
    resp
}

#[cfg(test)]
mod refusal_envelope_tests {
    use super::*;
    use axum::response::IntoResponse;

    async fn body_json(resp: Response) -> serde_json::Value {
        let bytes = to_bytes(resp.into_body(), 64 * 1024).await.expect("body");
        serde_json::from_slice(&bytes).expect("json")
    }

    #[tokio::test]
    async fn adds_the_request_id_and_leaves_the_rest_alone() {
        // The real refusal, not a hand-written imitation of one: a test that invents the handler's body
        // cannot notice the handler changing it.
        let original = AppError::WorkNotFound(7).into_response();
        let status = original.status();
        let before = body_json(original).await;
        assert!(
            before["error"]["request_id"].is_null(),
            "the handler already sets an id, so this test proves nothing: {before}"
        );

        let shaped =
            attach_request_id((status, Json(before.clone())).into_response(), "1234-9").await;
        let after = body_json(shaped).await;

        assert_eq!(after["error"]["request_id"], "1234-9");
        // The handler's own decision is untouched: same code, same words.
        assert_eq!(after["error"]["code"], before["error"]["code"]);
        assert_eq!(after["error"]["message"], before["error"]["message"]);
    }

    #[tokio::test]
    async fn keeps_an_id_the_handler_already_set() {
        let response = (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"code": "BAD_REQUEST", "message": "x", "request_id": "from-handler"}})),
        )
            .into_response();
        let shaped = attach_request_id(response, "1234-9").await;
        assert_eq!(
            body_json(shaped).await["error"]["request_id"],
            "from-handler"
        );
    }

    #[tokio::test]
    async fn leaves_a_non_json_body_byte_identical() {
        let response = (StatusCode::NOT_FOUND, "no such page").into_response();
        let shaped = attach_request_id(response, "1234-9").await;
        let bytes = to_bytes(shaped.into_body(), 4096).await.expect("body");
        assert_eq!(&bytes[..], b"no such page");
    }

    /// The wiring, not the helper: a middleware that is called with the wrong status gate, or not called at
    /// all, is what a client experiences — and two mutants survived when only the helper was under test.
    #[tokio::test]
    async fn the_middleware_puts_the_id_in_a_refusal_body() {
        use tower::ServiceExt;

        let app = axum::Router::new()
            .route(
                "/boom",
                axum::routing::get(|| async { AppError::WorkNotFound(7) }),
            )
            .layer(middleware::from_fn(trace_request));

        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/boom")
                    .body(axum::body::Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let header = resp
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let body = body_json(resp).await;
        // The same id in both places, or a report cannot be joined to a log line.
        assert_eq!(body["error"]["request_id"], header);
        assert_eq!(body["error"]["code"], "WORK_NOT_FOUND");
    }

    /// A success response is not an envelope, and must not be reshaped into one.
    #[tokio::test]
    async fn a_successful_body_keeps_its_shape() {
        use tower::ServiceExt;

        let app = axum::Router::new()
            .route(
                "/ok",
                axum::routing::get(|| async { Json(json!({"works": 3})) }),
            )
            .layer(middleware::from_fn(trace_request));

        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/ok")
                    .body(axum::body::Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(body_json(resp).await, json!({"works": 3}));
    }

    /// The fallback has to tell a page from an API: a wrong address typed by a reader gets the product's page, a
    /// wrong address called by a client gets the estate's envelope. Before this, `/api/v1/auth/me` answered
    /// `200 text/html` on a product with no accounts, which a client cannot distinguish from being signed in.
    ///
    /// Two halves, tested apart because a full `AppState` needs a corpus: the decision (which paths are API) and
    /// the rendering (what an API 404 looks like). The wiring between them is asserted live —
    /// `curl http://127.0.0.1:8030/api/v1/auth/me` in the deploy check.
    #[test]
    fn api_paths_are_told_apart_from_pages() {
        assert!(is_api_path("/api/v1/auth/me"));
        assert!(is_api_path("/api/works/1"));
        assert!(!is_api_path("/works/1"));
        assert!(!is_api_path("/"));
        // `/apiary` is a page a product might serve; only the segment counts.
        assert!(!is_api_path("/apiary"));
    }

    #[tokio::test]
    async fn an_unknown_api_path_renders_the_envelope() {
        let body = body_json(AppError::RouteNotFound.into_response()).await;
        assert_eq!(body["error"]["code"], "NOT_FOUND");
        assert!(body["error"]["message"].as_str().is_some_and(|m| !m.is_empty()));
    }

    /// A refusal the framework emits before a handler — here axum's own `Json` rejection — must still answer the
    /// estate's envelope, keeping its status. Measured 2026-11-08: this answered `422 text/plain`.
    #[tokio::test]
    async fn a_framework_refusal_gets_the_envelope() {
        use tower::ServiceExt;

        #[derive(serde::Deserialize)]
        struct NeedsField {
            #[allow(dead_code)]
            value: String,
        }
        async fn takes_json(axum::Json(_body): axum::Json<NeedsField>) -> &'static str {
            "ok"
        }

        let app = axum::Router::new()
            .route("/api/v1/strict", axum::routing::post(takes_json))
            .layer(middleware::from_fn(envelope_refusals));

        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/v1/strict")
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from("{}"))
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        assert!(
            content_type.starts_with("application/json"),
            "a framework refusal answered {content_type:?}"
        );
        let body = body_json(resp).await;
        assert_eq!(body["error"]["code"], "UNPROCESSABLE_ENTITY");
        assert!(body["error"]["request_id"].as_str().is_some_and(|id| !id.is_empty()));
        // The framework's own words are kept: it knows which field was missing and this layer does not.
        assert!(body["error"]["message"].as_str().is_some_and(|m| !m.is_empty()));
    }

    /// A page keeps its own answer: the layer is for `/api`, and a 404 page is not a refusal a client parses.
    #[tokio::test]
    async fn a_page_refusal_is_left_alone() {
        use tower::ServiceExt;

        let app = axum::Router::new()
            .route("/works/1", axum::routing::get(|| async { (StatusCode::NOT_FOUND, "no such work") }))
            .layer(middleware::from_fn(envelope_refusals));

        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/works/1")
                    .body(axum::body::Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let bytes = to_bytes(resp.into_body(), 4096).await.expect("body");
        assert_eq!(&bytes[..], b"no such work");
    }

    /// An envelope the handler already produced is not replaced: two envelopes would mean the layer had decided
    /// better than the handler which code to send.
    #[tokio::test]
    async fn an_existing_envelope_survives() {
        use tower::ServiceExt;

        async fn refuses() -> AppError {
            AppError::WorkNotFound(7)
        }
        let app = axum::Router::new()
            .route("/api/v1/works/7", axum::routing::get(refuses))
            .layer(middleware::from_fn(envelope_refusals));

        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/v1/works/7")
                    .body(axum::body::Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let body = body_json(resp).await;
        assert_eq!(body["error"]["code"], "WORK_NOT_FOUND");
    }
}

#[cfg(test)]
mod door_tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    /// A hand-written HTTP/1.1 GET. No client crate in the server binary (that is a property SPEC §2
    /// protects), so the test speaks the protocol itself.
    async fn http_get(addr: std::net::SocketAddr, path: &str) -> (u16, String) {
        let mut sock = TcpStream::connect(addr).await.expect("connect");
        let req = format!("GET {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n");
        sock.write_all(req.as_bytes()).await.expect("write");
        let mut buf = Vec::new();
        sock.read_to_end(&mut buf).await.expect("read");
        let text = String::from_utf8_lossy(&buf).to_string();
        let status = text
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse::<u16>().ok())
            .expect("status line");
        (status, text)
    }

    fn door_app(limit: usize, hold: Duration) -> Router {
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(limit));
        Router::new()
            .route(
                "/slow",
                get(move || async move {
                    tokio::time::sleep(hold).await;
                    Json(json!({"ok": true}))
                }),
            )
            .route("/api/v1/health", get(|| async { Json(json!({"ok": true})) }))
            .layer(middleware::from_fn_with_state(sem, concurrency_bound))
    }

    /// The arm that can fail. Three requests, room for two: without the bound all three answer 200
    /// after the same delay, so this test passing on a build with no middleware is impossible.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_door_refuses_the_third_request_instead_of_queueing_it() {
        let app = door_app(2, Duration::from_millis(400));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });

        let a = tokio::spawn(http_get(addr, "/slow"));
        let b = tokio::spawn(http_get(addr, "/slow"));
        // The two permits are taken a moment after the connections land; a request sent into an empty
        // semaphore would be an accident of scheduling rather than a test of the bound.
        tokio::time::sleep(Duration::from_millis(120)).await;
        let c = tokio::spawn(http_get(addr, "/slow"));

        let (sa, _) = a.await.expect("a");
        let (sb, _) = b.await.expect("b");
        let (sc, body) = c.await.expect("c");

        assert_eq!((sa, sb), (200, 200), "the first two must be served");
        assert_eq!(sc, 503, "the third must be refused, not queued: body={body}");
        assert!(
            body.contains("UNAVAILABLE"),
            "a refusal has to be the estate envelope, not an empty 503: {body}"
        );
        assert!(
            body.to_lowercase().contains("retry-after"),
            "a client needs to be told when to come back: {body}"
        );

        // And the patient is still visible while the ward is full.
        let (sh, _) = http_get(addr, "/api/v1/health").await;
        assert_eq!(sh, 200, "health is exempt: a monitor must see the service during a flood");
    }


    fn cold_app(limit: usize, hold: Duration) -> Router {
        let general = std::sync::Arc::new(tokio::sync::Semaphore::new(64));
        let cold = std::sync::Arc::new(tokio::sync::Semaphore::new(limit));
        Router::new()
            .route(
                "/recommend",
                get(move || async move {
                    tokio::time::sleep(hold).await;
                    Json(json!({"ok": true}))
                }),
            )
            .route(
                "/search",
                get(|| async { Json(json!({"ok": true})) }),
            )
            .layer(middleware::from_fn_with_state(general, concurrency_bound))
            .layer(middleware::from_fn_with_state(cold, cold_bound))
    }

    /// H7's arm: two pool-building requests at once with room for one. The second must be refused with
    /// the envelope, not queued behind a build that takes a quarter of a minute. Without `cold_bound`
    /// both answer 200, so this cannot pass on a build missing the layer.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_second_pool_build_is_refused_even_when_the_door_is_open() {
        let app = cold_app(1, Duration::from_millis(400));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });

        let a = tokio::spawn(http_get(addr, "/recommend"));
        tokio::time::sleep(Duration::from_millis(120)).await;
        let b = tokio::spawn(http_get(addr, "/recommend"));
        let (sa, _) = a.await.expect("a");
        let (sb, body) = b.await.expect("b");

        assert_eq!(sa, 200, "the first pool build must be served");
        assert_eq!(sb, 503, "the second must be refused: body={body}");
        assert!(body.contains("UNAVAILABLE"), "the refusal must be the envelope: {body}");
    }

    /// And a cheap route must not be collateral damage: the bound is on pool builds, not on the site.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_cheap_route_still_answers_while_the_pool_builds_are_full() {
        let app = cold_app(1, Duration::from_millis(400));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });

        let held = tokio::spawn(http_get(addr, "/recommend"));
        tokio::time::sleep(Duration::from_millis(120)).await;
        let (s, _) = http_get(addr, "/search").await;
        assert_eq!(s, 200, "search does not build a pool and must not be refused for one");
        let _ = held.await;
    }

    /// A bound that never opens again is a bound that becomes an outage. The permit must be released
    /// when the response finishes, or the second burst finds a dead door.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_door_opens_again_after_the_burst() {
        let app = door_app(1, Duration::from_millis(50));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });

        for round in 0..5 {
            let (s, _) = http_get(addr, "/slow").await;
            assert_eq!(s, 200, "round {round} found the door shut after a released permit");
        }
    }
}
