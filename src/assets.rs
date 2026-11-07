use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::AppState;

/// Static files from the Svelte build.
///
/// Vite fingerprints every file under `assets/`, so those are immutable for a
/// year. Everything else (`favicon.svg`, `robots.txt`) is short-lived.
pub async fn asset(
    State(state): State<Arc<AppState>>,
    Path(path): Path<String>,
) -> Response {
    let rel = path.trim_start_matches('/');
    if rel.contains("..") || rel.starts_with('/') {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    let file = state.cfg.web_dir.join("assets").join(rel);
    serve(file, true)
}

pub async fn root_asset(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Response {
    if name.contains("..") || name.contains('/') {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    let file = state.cfg.web_dir.join(&name);
    serve(file, false)
}

fn serve(path: std::path::PathBuf, immutable: bool) -> Response {
    match std::fs::read(&path) {
        Ok(bytes) => {
            let mime = mime_for(&path);
            let mut resp = (StatusCode::OK, bytes).into_response();
            let h = resp.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
            h.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static(if immutable {
                    "public, max-age=31536000, immutable"
                } else {
                    "public, max-age=3600"
                }),
            );
            resp
        }
        Err(_) => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

fn mime_for(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        _ => "application/octet-stream",
    }
}
