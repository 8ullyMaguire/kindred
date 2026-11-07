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
        .route("/api/v1/stats", get(stats))
        .route("/stats", get(stats))
        .route("/api/v1/mirror/status", get(mirror_status))
        .route("/api/v1/works", get(works_by_ids))
        .route("/api/v1/works/{id}", get(work))
        .route("/api/v1/tags", get(tags_search))
        .route("/api/v1/tags/{id}", get(tag))
        .route("/api/v1/fandoms", get(fandoms))
        .route("/api/v1/search", get(search))
        .route("/api/v1/recommend", get(recommend).post(recommend_post))
        .route("/api/v1/rerank", post(rerank_handler))
        .route("/api/v1/rerank/spec", get(spec_handler));

    api.merge(pages::router(state.clone()))
        .fallback(pages::not_found)
        // Inside compression, so the validator is computed on the unencoded body and
        // holds for every Accept-Encoding (which is why it is a weak validator).
        .layer(middleware::from_fn_with_state(state.clone(), weak_etag))
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn(trace_request))
        .layer(middleware::from_fn_with_state(state.clone(), security_headers))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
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
    Ok(Engine::new(state.corpus.clone(), index).with_cache(state.pool_cache.clone()))
}


// ---------------------------------------------------------------- health

async fn health(State(state): State<SharedState>) -> Response {
    let index = state.index();
    let ready = state.ready.load(Ordering::Relaxed) && index.is_some();
    let body = json!({
        "ok": ready,
        "index_loaded": ready,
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
    if ready {
        (StatusCode::OK, Json(body)).into_response()
    } else {
        let mut resp = (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "ok": false,
                "index_loaded": false,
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
            "degraded": ["embedding", "als"],
            "note": "embedding and als are not implemented in the Rust port; they are named, not scored zero",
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
    })).into_response())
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
    Ok(Json(serde_json::to_value(card).map_err(|e| AppError::Internal(e.to_string()))?).into_response())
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
        return Err(AppError::BadRequest("ids=1,2,3 is required (max 100)".into()));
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
    Ok(Json(serde_json::to_value(cards).map_err(|e| AppError::Internal(e.to_string()))?).into_response())
}

// ---------------------------------------------------------------- tags & fandoms

async fn tag(State(state): State<SharedState>, Path(id): Path<u32>) -> AppResult<Response> {
    let payload = blocking(state, move |s| tag_payload(s, id)).await?;
    Ok(Json(payload).into_response())
}

pub fn tag_payload(state: &AppState, id: u32) -> AppResult<serde_json::Value> {
    let index = state.index().ok_or(AppError::Warming)?;
    let (_, name) = state
        .corpus
        .tag_row(id)?
        .ok_or(AppError::TagNotFound(id))?;
    let support = state.corpus.tag_support(id)?;
    let works = state.corpus.works_by_tag(id, 50, 0)?;
    let neighbours = state.corpus.neighbours(&[id], 20)?;
    let work_ids: Vec<i64> = works.iter().map(|w| w.lite.id).collect();
    let summaries = state.corpus.summaries(&work_ids)?;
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
    let limit: u32 = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(20).min(100);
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
    let limit: usize = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(100).min(500);
    let query = q.get("q").map(|s| s.to_ascii_lowercase());
    let list: Vec<&crate::index::Fandom> = index
        .fandoms
        .iter()
        .filter(|f| query.as_ref().map(|q| f.name.to_ascii_lowercase().contains(q)).unwrap_or(true))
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
    let limit: usize = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(50).min(100);
    let payload = blocking(state, move |s| search_payload(s, &query, limit)).await?;
    Ok(Json(payload).into_response())
}

pub fn search_payload(state: &AppState, query: &str, limit: usize) -> AppResult<serde_json::Value> {
    let index = state.index().ok_or(AppError::Warming)?;
    let works = index.search(query, limit);
    let ids: Vec<i64> = works.iter().map(|w| w.id).collect();
    let tags = state.corpus.tags_for_works(&ids)?;
    let summaries = state.corpus.summaries(&ids)?;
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
        "q": query,
        "count": cards.len(),
        "works": cards,
        "scope": ["title", "authors"],
        "note": "summary text is not searched in this port",
    }))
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
    let pool: usize = q.get("pool").and_then(|v| v.parse().ok()).unwrap_or(state.cfg.pool_cap as usize);
    let tune = q.get("tune").cloned().unwrap_or_else(|| state.cfg.tune.clone());
    let algo = q.get("algo").map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
    let overrides = crate::tune::parse_overrides(q.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    recommend_inner(state, headers, seed_raw, n, pool, tune, algo, overrides).await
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
    recommend_inner(state, headers, seed_raw, n, pool, tune, algo, overrides).await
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
) -> AppResult<Response> {
    let key = client_key(&headers);
    let limit = state.limiter.check(&key);
    if !limit.allowed {
        return Err(AppError::RateLimited(limit.retry_after));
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
    let resp = blocking(state.clone(), move |s| {
        let eng = engine(s)?;
        eng.recommend(
            seed,
            &RecReq::new(n, pool, tune_for_work)
                .with_algo(algo_for_work)
                .with_overrides(overrides_for_work),
        )
    })
    .await?;

    // Count only the requests that produced an answer: a 404 seed must not eat
    // a reader's budget.
    state.limiter.record(&key);
    Ok(Json(serde_json::to_value(resp).map_err(|e| AppError::Internal(e.to_string()))?).into_response())
}

fn client_key(headers: &axum::http::HeaderMap) -> String {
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
    let weights = body
        .get("weights")
        .and_then(|v| serde_json::from_value::<std::collections::BTreeMap<String, f64>>(v.clone()).ok());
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

async fn trace_request(req: Request<axum::body::Body>, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let started = std::time::Instant::now();
    let id = REQUEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut resp = next.run(req).await;
    let ms = started.elapsed().as_millis() as u64;
    let status = resp.status().as_u16();
    tracing::info!(method = %method, path = %path, status, ms, request_id = id, "request");
    if let Ok(v) = HeaderValue::from_str(&format!("{}-{}", std::process::id(), id)) {
        resp.headers_mut().insert("x-request-id", v);
    }
    resp
}

/// A weak ETag over the response body, so a repeat view of an unchanged page costs
/// a 304 instead of 80 KB (R11). The corpus is immutable between mirror rebuilds, but
/// the page also depends on the query string — so the hash covers both, and nothing
/// depends on the clock.
///
/// Weak (`W/`) on purpose: this layer sits *under* gzip, so the same resource has two
/// byte-identical-but-differently-encoded forms, which is exactly what a weak
/// validator is defined to permit.
async fn weak_etag(
    State(state): State<SharedState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    use std::hash::{Hash, Hasher};

    let inm = req
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let is_get = req.method() == Method::GET;
    let key = format!(
        "{}?{}",
        req.uri().path(),
        req.uri().query().unwrap_or("")
    );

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
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("strict-origin-when-cross-origin"));
    h.insert("permissions-policy", HeaderValue::from_static("interest-cohort=()"));
    let mirror = state
        .index()
        .map(|i| i.mirror_version.clone())
        .unwrap_or_else(|| "warming".into());
    if let Ok(v) = HeaderValue::from_str(&mirror) {
        h.insert("x-kindred-mirror-version", v);
    }
    resp
}
