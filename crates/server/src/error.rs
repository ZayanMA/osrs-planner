//! Maps failures to responses the way index.ts's `/api` error handler does: known messages
//! ("Invalid chat id"/"Invalid plan id") are 400s, everything else is a logged 500 with
//! `{"error":"Internal error"}`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

#[derive(Debug)]
pub enum AppError {
    /// A message the TS error handler special-cases into a 400 (`Invalid chat id`/`Invalid plan
    /// id` today; later issues may add more).
    BadRequest(String),
    Internal(String),
}

impl AppError {
    pub fn internal(err: impl std::fmt::Display) -> Self {
        AppError::Internal(err.to_string())
    }
}

impl From<planner_core::error::Error> for AppError {
    fn from(err: planner_core::error::Error) -> Self {
        AppError::Internal(err.to_string())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        match self {
            AppError::BadRequest(message) => {
                (StatusCode::BAD_REQUEST, Json(json!({ "error": message }))).into_response()
            }
            AppError::Internal(message) => {
                tracing::error!("{message}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "Internal error" })),
                )
                    .into_response()
            }
        }
    }
}

/// Express 5's default 404 for a path nothing matched: `text/html`, `Cannot <METHOD> <path>` in
/// a `<pre>`. Used for unmatched routes under `/api` (everything else falls through to the SPA
/// fallback instead, as `index.ts`'s catch-all regex route does for non-`/api` paths).
pub fn express_style_404(method: &axum::http::Method, path: &str) -> Response {
    let body = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>Error</title>\n</head>\n<body>\n<pre>Cannot {method} {path}</pre>\n</body>\n</html>\n"
    );
    (
        StatusCode::NOT_FOUND,
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        body,
    )
        .into_response()
}
