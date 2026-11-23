//! Actions only the desktop app can carry out (#100): opening its App settings window, or a file
//! or folder on the player's computer. They used to be in a native menu bar; the planner's own
//! Settings dialog shows them instead, and asks for them here.
//!
//! `GET /api/desktop` answers 404 outside the desktop app (run from source, or opened in a
//! browser), which is how the frontend knows to leave the section out.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::{AppState, DesktopAction};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/desktop", get(actions))
        .route("/desktop/{action}", post(run))
}

fn not_desktop() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": "Only the desktop app has these." })),
    )
        .into_response()
}

async fn actions(State(state): State<AppState>) -> Response {
    if state.desktop.is_none() {
        return not_desktop();
    }
    let ids: Vec<&str> = DesktopAction::ALL.iter().map(|a| a.id()).collect();
    Json(json!({ "actions": ids })).into_response()
}

async fn run(
    State(state): State<AppState>,
    Path(action): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(desktop) = state.desktop.clone() else {
        return not_desktop();
    };
    // A page on another site can POST to localhost, but not with a JSON content type without a
    // CORS preflight, which this server never answers; so requiring it keeps other sites from
    // opening windows on the player's computer.
    let json_body = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if !json_body {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({ "error": "Send these as JSON." })),
        )
            .into_response();
    }
    let Some(action) = DesktopAction::from_id(&action) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "No such desktop action." })),
        )
            .into_response();
    };
    desktop.run(action);
    StatusCode::NO_CONTENT.into_response()
}
