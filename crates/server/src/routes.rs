use crate::AppState;
use crate::error::{AppError, express_style_404};
use crate::providers::providers_response;
use axum::extract::{OriginalUri, Path, State};
use axum::http::{Method, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use planner_core::settings::{SettingsPatch, model_options};
use serde::Serialize;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::time::Duration;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::UnboundedReceiverStream;

pub fn api_router() -> Router<AppState> {
    Router::new()
        .route("/providers", get(get_providers))
        .route("/settings", get(get_settings).patch(patch_settings))
        .route("/wiki", get(get_wiki))
        .route("/wiki/sync", post(post_wiki_sync))
        .route("/world-map", get(get_world_map))
        .route("/player/{username}", get(get_player))
        .route(
            "/player/{username}/quests/live",
            get(get_player_quests_live),
        )
        .merge(crate::state_routes::router())
        .merge(crate::wiki_routes::router())
        .merge(crate::desktop_routes::router())
        .fallback(api_fallback)
        // Express answers a known path with the wrong method the same as an unknown path.
        .method_not_allowed_fallback(api_fallback)
}

/// Where the wiki's world map tiles are, for the in-app map; 502 when the wiki can't be asked.
async fn get_world_map(State(state): State<AppState>) -> Response {
    match state.osrs.world_map_tiles().await {
        Ok(tiles) => Json(tiles).into_response(),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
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

/// `GET /api/wiki`: how up to date the local wiki copy is, and any sync running.
async fn get_wiki(State(state): State<AppState>) -> Response {
    Json(state.wiki_sync.wiki_status().await).into_response()
}

/// `POST /api/wiki/sync`: starts a sync in the background (`{ full: true }` for a full resync).
/// A body that isn't `{ full?: boolean }` counts as an update, as `safeParse` does in index.ts.
async fn post_wiki_sync(State(state): State<AppState>, body: axum::body::Bytes) -> Response {
    let full = serde_json::from_slice::<Value>(&body)
        .ok()
        .filter(|b| b.is_object())
        .map(|b| match b.get("full") {
            None => Some(false),
            Some(Value::Bool(f)) => Some(*f),
            Some(_) => None,
        })
        .unwrap_or(Some(false))
        .unwrap_or(false);
    if !state.wiki_sync.start_sync(full) {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "A wiki sync is already running." })),
        )
            .into_response();
    }
    (
        StatusCode::ACCEPTED,
        Json(state.wiki_sync.wiki_status().await),
    )
        .into_response()
}

/// `GET /api/player/:username`: 404 when neither the Hiscores nor WikiSync (nor the Quest State
/// Exporter) have the account, 502 when neither service could be asked (`get_player` turns that
/// into a message for the player and logs the detail), 200 with the `Player` JSON otherwise,
/// including when only one of the two answered.
async fn get_player(State(state): State<AppState>, Path(username): Path<String>) -> Response {
    match state.osrs.get_player(&username).await {
        Ok(Some(player)) => Json(player).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Player not found on the Hiscores or WikiSync." })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

/// `GET /api/player/:username/quests/live`: server-sent events with the account's quests each
/// time the Quest State Exporter plugin rewrites its file, so the app follows quest progress
/// while the player is in game. A comment line (`: ping`) every 30 seconds keeps proxies from
/// closing a quiet stream, matching `index.ts`'s own keep-alive interval and text.
async fn get_player_quests_live(
    State(state): State<AppState>,
    Path(username): Path<String>,
) -> Response {
    let rx = state.osrs.watch_quest_export(&username);
    let stream = UnboundedReceiverStream::new(rx).map(|exp| {
        // `serde_json::to_string` on a plain data struct never fails.
        Ok(Event::default().data(serde_json::to_string(&exp).expect("QuestExport serializes")))
    });
    let stream: BoxStream = Box::pin(stream);
    let sse = Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(30))
            .text("ping"),
    );
    // `res.flushHeaders()` + `X-Accel-Buffering: no` in the TS route: axum's `Sse` already sets
    // `Content-Type: text/event-stream` and `Cache-Control: no-cache`, so only the extra header
    // (which keeps nginx-style proxies from buffering a long-lived stream) needs adding by hand.
    let mut res = sse.into_response();
    res.headers_mut()
        .insert("X-Accel-Buffering", "no".parse().unwrap());
    res
}

type BoxStream =
    std::pin::Pin<Box<dyn tokio_stream::Stream<Item = Result<Event, Infallible>> + Send>>;

/// Anything under `/api` that none of the routes above matched: Express 5's default 404, not the
/// SPA fallback (that's only for non-`/api` paths, same as `index.ts`'s catch-all regex route).
async fn api_fallback(method: Method, OriginalUri(uri): OriginalUri) -> Response {
    express_style_404(&method, uri.path())
}
