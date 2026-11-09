use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// A typed API error. The code is part of the contract: a client can branch on
/// `INVALID_SEED` without parsing English.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("work {0} is not in the mirror")]
    WorkNotFound(i64),
    #[error("tag {0} is not in the mirror")]
    TagNotFound(u32),
    /// A page or record the client named that has no row: a theme id, a shelf, a vanity path.
    /// Distinct from TagNotFound/WorkNotFound because the answer is a page-level 404.
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid seed {0:?}; expected ao3_work:<id> or a bare numeric id")]
    InvalidSeed(String),
    #[error("{0}")]
    BadRequest(String),
    #[error("rate limited; retry after {0}s")]
    RateLimited(u64),
    #[error("the index is still loading")]
    Warming,
    #[error("{0}")]
    Unavailable(String),
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("internal error: {0}")]
    Internal(String),
    /// No such endpoint under `/api/`. Its own variant because the path is not a resource that is missing — it
    /// is a client asking for something this product never had, and the answer must be JSON even though this
    /// product's fallback renders a page (M72-08: the account door has to answer the same shape everywhere).
    #[error("no such endpoint")]
    RouteNotFound,
}

impl AppError {
    pub fn code(&self) -> &'static str {
        match self {
            AppError::WorkNotFound(_) => "WORK_NOT_FOUND",
            AppError::TagNotFound(_) => "TAG_NOT_FOUND",
            AppError::NotFound(_) => "NOT_FOUND",
            AppError::InvalidSeed(_) => "INVALID_SEED",
            AppError::BadRequest(_) => "BAD_REQUEST",
            AppError::RateLimited(_) => "RATE_LIMITED",
            AppError::Warming => "WARMING",
            AppError::Unavailable(_) => "UNAVAILABLE",
            AppError::Db(_) => "DB_ERROR",
            AppError::Internal(_) => "INTERNAL",
            AppError::RouteNotFound => "NOT_FOUND",
        }
    }

    pub fn status(&self) -> StatusCode {
        match self {
            AppError::WorkNotFound(_)
            | AppError::TagNotFound(_)
            | AppError::RouteNotFound
            | AppError::NotFound(_) => StatusCode::NOT_FOUND,
            AppError::InvalidSeed(_) | AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
            AppError::Warming | AppError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            AppError::Db(_) | AppError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status();
        let mut resp = (
            status,
            Json(json!({
                "error": {
                    "code": self.code(),
                    "message": self.to_string(),
                }
            })),
        )
            .into_response();
        if let AppError::RateLimited(secs) = self {
            if let Ok(v) = axum::http::HeaderValue::from_str(&secs.to_string()) {
                resp.headers_mut().insert(axum::http::header::RETRY_AFTER, v);
            }
        }
        if status == StatusCode::SERVICE_UNAVAILABLE {
            resp.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from_static("5"),
            );
        }
        resp
    }
}

pub type AppResult<T> = Result<T, AppError>;

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        AppError::Internal(e.to_string())
    }
}
