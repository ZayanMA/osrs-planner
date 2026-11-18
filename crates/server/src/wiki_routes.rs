//! `/api/wiki/graph`, `/api/wiki/quest-tree`, `/api/wiki/search`, `/api/wiki/map`,
//! `/api/wiki/links-between` and `/api/wiki/hubs` (#88) — the Explore, Overview and quest tree
//! views over the local wiki copy. Ports the matching routes in `backend/src/index.ts` (lines
//! 50-112): same query parsing, status codes and error bodies.
//!
//! `GET /api/wiki` and `POST /api/wiki/sync` (#91), and `wiki_read`/`local.ts` (#86), are out of
//! scope here.

use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use planner_wiki::{
    DEFAULT_GRAPH_KINDS, EDGE_KINDS, EdgeKind, MAX_NODES, QuestTreeOutcome, SubgraphOptions,
    SubgraphOutcome,
};
use serde_json::json;

use crate::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/wiki/graph", get(get_graph))
        .route("/wiki/quest-tree", get(get_quest_tree))
        .route("/wiki/search", get(get_search))
        .route("/wiki/map", get(get_map))
        .route("/wiki/links-between", get(get_links_between))
        .route("/wiki/hubs", get(get_hubs))
}

/// `NO_DB` in `index.ts`: 404 with `code: "no-db"` when there's no current database to read.
fn no_db() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({
            "error": "There's no local wiki copy yet, or it's from an older version of the app. Download or resync it in Settings → Local wiki copy.",
            "code": "no-db",
        })),
    )
        .into_response()
}

fn bad_request(message: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
        .into_response()
}

/// A `WikiDbError` reaching a route handler mirrors a `DatabaseSync` call throwing synchronously
/// in the TS route: Express's default error handler would turn that into a 500. There's no
/// `{"error": "Internal error"}` body shape to match exactly here (the TS routes never define
/// one for the wiki routes specifically), so this uses the same generic 500 the rest of the
/// server falls back to.
fn internal_error(err: planner_wiki::WikiDbError) -> Response {
    tracing::error!("wiki route: {err}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "Internal error" })),
    )
        .into_response()
}

/// `list` in `index.ts`: splits on commas, trims each part, drops empty ones. `None` (the query
/// key was absent) is kept distinct from `Some("")` (the key was present but empty) — they parse
/// to the same `[]` here, but callers like the graph query's `kinds` use the distinction to tell
/// "use the default" from "explicitly none".
fn split_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// `z.coerce.number()`-like parsing of a query string: trims, then parses as `f64` the way JS's
/// `Number(str)` would (empty/whitespace-only is `0`, matching `Number("")`).
fn js_number(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(0.0);
    }
    trimmed.parse::<f64>().ok()
}

/// A `z.coerce.number().int().min(min).max(max).default(default)` field: `None` (key absent)
/// becomes `default`; present-but-invalid or out-of-range is a validation error naming `field`
/// (shape, not the exact wording, of the zod message — see `planner_core::settings` for the same
/// approach).
fn coerced_int(
    params: &HashMap<String, String>,
    field: &str,
    default: i64,
    min: i64,
    max: i64,
) -> Result<i64, String> {
    let raw = match params.get(field) {
        Some(r) => r,
        None => return Ok(default),
    };
    let n =
        js_number(raw).ok_or_else(|| format!("{field}: expected number, received \"{raw}\""))?;
    if n.fract() != 0.0 {
        return Err(format!("{field}: expected integer"));
    }
    let n = n as i64;
    if n < min || n > max {
        return Err(format!("{field}: must be between {min} and {max}"));
    }
    Ok(n)
}

fn trimmed_required(
    params: &HashMap<String, String>,
    field: &str,
    max_len: usize,
) -> Result<String, String> {
    let raw = params.get(field).map(|s| s.trim()).unwrap_or("");
    if raw.is_empty() {
        return Err(format!("{field}: required"));
    }
    if raw.chars().count() > max_len {
        return Err(format!("{field}: must be at most {max_len} characters"));
    }
    Ok(raw.to_string())
}

fn parse_kind(raw: &str) -> Result<EdgeKind, String> {
    EdgeKind::parse(raw)
        .ok_or_else(|| format!("kinds: invalid value \"{raw}\", expected one of {EDGE_KINDS:?}"))
}

struct GraphQuery {
    focus: String,
    depth: u32,
    kinds: Vec<EdgeKind>,
    folders: Vec<String>,
    limit: i64,
}

fn parse_graph_query(params: &HashMap<String, String>) -> Result<GraphQuery, String> {
    let focus = trimmed_required(params, "focus", 200)?;
    let depth = coerced_int(params, "depth", 1, 1, 3)? as u32;
    // Only an absent `kinds` key falls back to the default four; an explicitly empty one (e.g.
    // `kinds=`) parses to no kinds at all, same as `list("")` in the TS route.
    let kinds = match params.get("kinds") {
        None => DEFAULT_GRAPH_KINDS.to_vec(),
        Some(s) => split_list(s)
            .iter()
            .map(|k| parse_kind(k))
            .collect::<Result<Vec<_>, _>>()?,
    };
    let folders = params
        .get("folders")
        .map(|s| split_list(s))
        .unwrap_or_default();
    let limit = coerced_int(params, "limit", 500, 1, MAX_NODES)?;
    Ok(GraphQuery {
        focus,
        depth,
        kinds,
        folders,
        limit,
    })
}

async fn get_graph(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let q = match parse_graph_query(&params) {
        Ok(q) => q,
        Err(message) => return bad_request(message),
    };
    let wiki = state.wiki.clone();
    let focus_for_error = q.focus.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        wiki.subgraph(&SubgraphOptions {
            focus: q.focus,
            depth: q.depth,
            kinds: q.kinds,
            folders: q.folders,
            limit: q.limit,
        })
    })
    .await;
    match outcome {
        Ok(Ok(SubgraphOutcome::Found(graph))) => Json(graph).into_response(),
        Ok(Ok(SubgraphOutcome::NoDb)) => no_db(),
        Ok(Ok(SubgraphOutcome::NotFound)) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("No page called \"{focus_for_error}\" in the local wiki copy.") })),
        )
            .into_response(),
        Ok(Err(err)) => internal_error(err),
        Err(join_err) => internal_error(planner_wiki::WikiDbError::Io(std::io::Error::other(join_err))),
    }
}

async fn get_quest_tree(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let focus = params
        .get("focus")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let wiki = state.wiki.clone();
    let focus_for_error = focus.clone();
    let outcome = tokio::task::spawn_blocking(move || wiki.quest_tree(focus.as_deref())).await;
    match outcome {
        Ok(Ok(QuestTreeOutcome::Found(graph))) => Json(graph).into_response(),
        Ok(Ok(QuestTreeOutcome::NoDb)) => no_db(),
        Ok(Ok(QuestTreeOutcome::NotFound)) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("\"{}\" isn't a quest in the local wiki copy.", focus_for_error.unwrap_or_default()) })),
        )
            .into_response(),
        Ok(Err(err)) => internal_error(err),
        Err(join_err) => internal_error(planner_wiki::WikiDbError::Io(std::io::Error::other(join_err))),
    }
}

async fn get_search(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    // `String(req.query.q ?? "").slice(0, 200)`: the first 200 UTF-16 code units. Page titles are
    // effectively all BMP characters, so truncating by `char` here reads the same in practice.
    let q: String = params
        .get("q")
        .map(|s| s.chars().take(200).collect())
        .unwrap_or_default();
    let wiki = state.wiki.clone();
    let outcome = tokio::task::spawn_blocking(move || wiki.search_titles(&q, 12)).await;
    match outcome {
        Ok(Ok(Some(hits))) => Json(hits).into_response(),
        Ok(Ok(None)) => no_db(),
        Ok(Err(err)) => internal_error(err),
        Err(join_err) => internal_error(planner_wiki::WikiDbError::Io(std::io::Error::other(
            join_err,
        ))),
    }
}

async fn get_map(State(state): State<AppState>) -> Response {
    let wiki = state.wiki.clone();
    let map = tokio::task::spawn_blocking(move || wiki.wiki_map()).await;
    match map {
        Ok(Some(map)) => Json(map).into_response(),
        Ok(None) => no_db(),
        Err(join_err) => internal_error(planner_wiki::WikiDbError::Io(std::io::Error::other(
            join_err,
        ))),
    }
}

struct LinksBetweenQuery {
    from: String,
    to: String,
    kinds: Vec<EdgeKind>,
    limit: i64,
}

fn parse_links_between_query(
    params: &HashMap<String, String>,
) -> Result<LinksBetweenQuery, String> {
    let from = trimmed_required(params, "from", 100)?;
    let to = trimmed_required(params, "to", 100)?;
    let kinds: Vec<EdgeKind> = params
        .get("kinds")
        .map(|s| split_list(s))
        .unwrap_or_default()
        .iter()
        .map(|k| parse_kind(k))
        .collect::<Result<Vec<_>, _>>()?;
    if kinds.is_empty() {
        return Err("kinds: at least one kind is required".to_string());
    }
    let limit = coerced_int(params, "limit", 12, 1, 50)?;
    Ok(LinksBetweenQuery {
        from,
        to,
        kinds,
        limit,
    })
}

async fn get_links_between(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let q = match parse_links_between_query(&params) {
        Ok(q) => q,
        Err(message) => return bad_request(message),
    };
    let wiki = state.wiki.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        wiki.links_between(&q.from, &q.to, &q.kinds, q.limit as usize)
    })
    .await;
    match outcome {
        Ok(Ok(Some(links))) => Json(links).into_response(),
        Ok(Ok(None)) => no_db(),
        Ok(Err(err)) => internal_error(err),
        Err(join_err) => internal_error(planner_wiki::WikiDbError::Io(std::io::Error::other(
            join_err,
        ))),
    }
}

/// `Math.min(Math.max(Number(req.query.limit) || 50, 1), 200)`: an unparsable *or* zero limit
/// (`Number(x) || 50` treats `0` as falsy too) falls back to 50, then the result is clamped to
/// 1..=200.
fn hubs_limit(raw: Option<&String>) -> i64 {
    let n = raw
        .and_then(|s| js_number(s))
        .filter(|n| *n != 0.0)
        .unwrap_or(50.0);
    n.clamp(1.0, 200.0) as i64
}

async fn get_hubs(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let limit = hubs_limit(params.get("limit"));
    let folder = params.get("folder").cloned().unwrap_or_default();
    let wiki = state.wiki.clone();
    let pages = tokio::task::spawn_blocking(move || wiki.hub_pages(&folder, limit as usize)).await;
    match pages {
        Ok(Some(pages)) => Json(pages).into_response(),
        Ok(None) => no_db(),
        Err(join_err) => internal_error(planner_wiki::WikiDbError::Io(std::io::Error::other(
            join_err,
        ))),
    }
}
