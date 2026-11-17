use crate::AppState;
use crate::error::{AppError, express_style_404};
use crate::providers::providers_response;
use axum::extract::{OriginalUri, State};
use axum::http::Method;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use planner_core::settings::{SettingsPatch, model_options};
use serde::Serialize;
use serde_json::Value;

pub fn api_router() -> Router<AppState> {
    Router::new()
        .route("/providers", get(get_providers))
        .route("/settings", get(get_settings).patch(patch_settings))
        .fallback(api_fallback)
}

/// `{ ...settings, options: MODEL_OPTIONS }`, field order matching the TS object spread
/// (settings' own fields first, `options` last).
#[derive(Serialize)]
struct SettingsResponse {
    #[serde(flatten)]
    settings: planner_core::settings::Settings,
    options: planner_core::settings::ModelOptions,
}

async fn get_providers(State(state): State<AppState>) -> Result<Response, AppError> {
    let settings = load_settings(&state).await?;
    Ok(Json(providers_response(&state, &settings).await).into_response())
}

async fn get_settings(State(state): State<AppState>) -> Result<Response, AppError> {
    let settings = load_settings(&state).await?;
    Ok(Json(SettingsResponse {
        settings,
        options: model_options(),
    })
    .into_response())
}

async fn patch_settings(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Response, AppError> {
    let patch = SettingsPatch::parse(&body).map_err(|err| AppError::BadRequest(err.0))?;
    let settings = {
        let store = state.settings.clone();
        tokio::task::spawn_blocking(move || store.patch(patch))
            .await
            .map_err(AppError::internal)??
    };
    Ok(Json(SettingsResponse {
        settings,
        options: model_options(),
    })
    .into_response())
}

async fn load_settings(state: &AppState) -> Result<planner_core::settings::Settings, AppError> {
    let store = state.settings.clone();
    tokio::task::spawn_blocking(move || store.get())
        .await
        .map_err(AppError::internal)?
        .map_err(AppError::from)
}

/// Anything under `/api` that none of the routes above matched: Express 5's default 404, not the
/// SPA fallback (that's only for non-`/api` paths, same as `index.ts`'s catch-all regex route).
async fn api_fallback(method: Method, OriginalUri(uri): OriginalUri) -> Response {
    express_style_404(&method, uri.path())
}
