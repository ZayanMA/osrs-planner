//! The chats, plans and quest routes from `index.ts` (#87), over `planner-state`. Same status
//! codes, bodies and error texts as the TS routes; bodies are checked with the same zod schemas
//! (`planner_state::zod`), read the way `express.json()` reads them.

use crate::AppState;
use crate::chat;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{FromRequest, Path, RawQuery, Request, State};
use axum::http::{StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use planner_state::js;
use planner_state::quests::{self, ChatTarget, GroupChange, GroupInput, TrackOptions};
use planner_state::zod::{self, Z, object, string};
use planner_state::{StateError, chats, plans};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::convert::Infallible;
use std::time::Duration;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/quest-guides", get(quest_guides))
        .route("/quest-guide/{quest}", get(quest_guide))
        .route("/quest-guide/{quest}/requirements", get(requirements))
        .route("/quest-guide/{quest}/prices", get(prices))
        .route("/quest-guide/{quest}/images/{file}", get(image))
        .route("/quests/{username}", get(overview))
        .route("/quests/{username}/readiness", get(readiness))
        .route("/quests/{username}/live", get(live))
        .route("/quests/{username}/chat", post(docked_chat))
        .route("/quests/{username}/tracked", put(track))
        .route(
            "/quests/{username}/tracked/{quest}",
            axum::routing::delete(untrack),
        )
        .route("/quests/{username}/tracked/{quest}/move", post(move_quest))
        .route("/quests/{username}/steps", post(tick))
        .route("/quests/{username}/groups", post(create_group))
        .route(
            "/quests/{username}/groups/{id}",
            patch(update_group).delete(remove_group),
        )
        .route("/quests/{username}/groups/{id}/move", post(move_group))
        .route("/chats", get(list_chats).post(create_chat))
        .route(
            "/chats/{id}",
            get(get_chat).patch(rename_chat).delete(delete_chat),
        )
        .route("/chats/{id}/messages", post(chat::send_message))
        .route("/plans", get(list_plans))
        .route(
            "/plans/{id}",
            get(get_plan).patch(patch_plan).delete(delete_plan),
        )
        .route("/plans/{id}/steps/{step}", patch(tick_plan_step))
        .route("/plans/{id}/edit", post(edit_plan))
        .route("/plans/{id}/track-quests", post(track_plan_quests))
        .route("/plans/{id}/seen", post(seen))
}

// --- Request and response helpers ----------------------------------------------------------------

/// The body as `express.json()` leaves `req.body`: the parsed JSON for a JSON request (`{}` when
/// it's empty), `None` (undefined) for anything else. A body that isn't JSON, or is too big, goes
/// to index.ts's error handler, which answers every such error with a 500.
pub struct JsBody(pub Option<Value>);

impl<S: Send + Sync> FromRequest<S> for JsBody {
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let is_json = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            })
            .is_some_and(|t| t == "application/json");
        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(|_| internal("Request body too large"))?;
        if !is_json {
            return Ok(JsBody(None));
        }
        let text = String::from_utf8_lossy(&bytes);
        if text.trim().is_empty() {
            return Ok(JsBody(Some(json!({}))));
        }
        // body-parser's strict mode: only objects and arrays.
        if !matches!(text.trim_start().chars().next(), Some('{' | '[')) {
            return Err(internal("Unexpected JSON body"));
        }
        match serde_json::from_str(&text) {
            Ok(v) => Ok(JsBody(Some(v))),
            Err(err) => Err(internal(err)),
        }
    }
}

/// `req.query[name]` when it's a single string (Express's simple parser makes repeats an array).
pub fn query_param(query: &Option<String>, name: &str) -> Option<String> {
    let mut found: Vec<String> =
        url::form_urlencoded::parse(query.as_deref().unwrap_or("").as_bytes())
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .collect();
    (found.len() == 1).then(|| found.remove(0))
}

/// `res.json(value)`, with whole numbers printed the way JavaScript does.
pub fn send_json(status: StatusCode, value: &Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        js::stringify(value),
    )
        .into_response()
}

pub fn ok(value: &Value) -> Response {
    send_json(StatusCode::OK, value)
}

pub fn error(status: StatusCode, message: impl Into<String>) -> Response {
    send_json(status, &json!({ "error": message.into() }))
}

pub fn internal(err: impl std::fmt::Display) -> Response {
    tracing::error!("{err}");
    error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error")
}

/// index.ts's `/api` error handler: the id errors are 400s, anything else a logged 500. A
/// `QuestError` that reaches it (a route that doesn't catch it) is a 500 too.
pub fn fail(err: StateError) -> Response {
    match err {
        StateError::InvalidId(message) => error(StatusCode::BAD_REQUEST, message),
        other => internal(other),
    }
}

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

fn parse(schema: &Z, body: &Option<Value>) -> Option<Value> {
    zod::parse(schema, body.as_ref()).ok()
}

fn quest_name() -> Z {
    string().trim().min(1).max(200).z()
}

fn by_schema() -> Z {
    object(vec![(
        "by",
        Z::Union(vec![Z::Literal(json!(-1)), Z::Literal(json!(1))]),
    )])
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

// --- Quest guides --------------------------------------------------------------------------------

/// The quests with a quick guide, so the app can offer "Open guide" wherever one is named.
async fn quest_guides(State(app): State<AppState>) -> Response {
    match quests::guide_titles(&app.state) {
        Ok(titles) => ok(&json!(*titles)),
        Err(err) => fail(err),
    }
}

async fn quest_guide(
    State(app): State<AppState>,
    Path(quest): Path<String>,
    RawQuery(q): RawQuery,
) -> Response {
    // With a username: ticked as far as that player has got.
    let username = query_param(&q, "username").filter(|u| !u.is_empty());
    let guide = match &username {
        Some(u) => quests::player_guide(&app.state, u, &quest),
        None => quests::quest_guide(&app.state, &quest, &HashSet::new()),
    };
    match guide {
        Ok(Some(g)) => ok(&Value::Object(g)),
        Ok(None) => {
            let message = if app.state.wiki().mirror_available() {
                format!("There's no quick guide for \"{quest}\" in the local wiki copy.")
            } else {
                "Quest guides come from the local wiki copy, which hasn't been downloaded yet. Download it from Settings → Local wiki copy.".into()
            };
            error(StatusCode::NOT_FOUND, message)
        }
        Err(err) => fail(err),
    }
}

async fn requirements(
    State(app): State<AppState>,
    Path(quest): Path<String>,
    RawQuery(q): RawQuery,
) -> Response {
    let username = query_param(&q, "username").filter(|u| !u.is_empty());
    match quests::quest_requirements(&app.state, &quest, username.as_deref()).await {
        Ok(Some(reqs)) => ok(&Value::Array(reqs)),
        Ok(None) => error(
            StatusCode::NOT_FOUND,
            format!("There's no quick guide for \"{quest}\" in the local wiki copy."),
        ),
        Err(err) => fail(err),
    }
}

async fn prices(State(app): State<AppState>, Path(quest): Path<String>) -> Response {
    match quests::quest_item_prices(&app.state, &quest).await {
        Ok(Some(p)) => ok(&p),
        Ok(None) => error(
            StatusCode::NOT_FOUND,
            format!("There's no quick guide for \"{quest}\" in the local wiki copy."),
        ),
        Err(message) => error(
            StatusCode::BAD_GATEWAY,
            format!("Couldn't get GE prices: {message}"),
        ),
    }
}

async fn image(
    State(app): State<AppState>,
    Path((quest, file)): Path<(String, String)>,
) -> Response {
    let path = match quests::quest_image(&app.state, &quest, &file) {
        Ok(Some(p)) => p,
        Ok(None) => return error(StatusCode::NOT_FOUND, "Image not found"),
        Err(err) => return fail(err),
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let mime = mime_guess::from_path(&path).first_or_octet_stream();
            (
                [
                    (header::CONTENT_TYPE, mime.to_string()),
                    (header::CACHE_CONTROL, "public, max-age=86400".to_string()),
                ],
                Body::from(bytes),
            )
                .into_response()
        }
        Err(err) => internal(err),
    }
}

// --- Quest tracking ------------------------------------------------------------------------------

// The player's tracked quests and groups. Every change answers with the whole overview, so the view just redraws.
async fn overview(State(app): State<AppState>, Path(username): Path<String>) -> Response {
    match quests::tracking_overview(&app.state, &username, None).await {
        Ok(o) => ok(&Value::Object(o)),
        Err(err) => fail(err),
    }
}

async fn readiness(State(app): State<AppState>, Path(username): Path<String>) -> Response {
    match quests::quest_readiness(&app.state, &username).await {
        Ok(r) => ok(&r),
        Err(err) => fail(err),
    }
}

/// Server-sent events with the overview each time the player's tracking changes (a tick in the
/// guide, the AI's track_quest, a plan step), so an open guide and Tracked box follow straight
/// away; and each time the Quest State Exporter rewrites its file, since that changes the quests'
/// status in game.
async fn live(State(app): State<AppState>, Path(username): Path<String>) -> Response {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
    let mut changes = app.state.on_tracking_change(&username);
    let mut exports = app.osrs.watch_quest_export(&username);
    let ctx = app.state.clone();
    tokio::spawn(async move {
        let mut exports_open = true;
        loop {
            tokio::select! {
                _ = tx.closed() => break,
                heard = changes.recv() => {
                    if let Err(tokio::sync::broadcast::error::RecvError::Closed) = heard {
                        break;
                    }
                }
                exp = exports.recv(), if exports_open => {
                    if exp.is_none() {
                        exports_open = false;
                        continue;
                    }
                }
            }
            // One overview at a time, in order, however fast the changes come.
            if let Ok(overview) = quests::tracking_overview(&ctx, &username, None).await
                && tx
                    .send(Event::default().data(js::stringify(&Value::Object(overview))))
                    .is_err()
            {
                break;
            }
        }
    });
    let stream = tokio_stream::wrappers::UnboundedReceiverStream::new(rx);
    let stream = tokio_stream::StreamExt::map(stream, Ok::<_, Infallible>);
    // A comment line now and then keeps proxies from closing a quiet stream.
    let mut res = Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(30))
                .text("ping"),
        )
        .into_response();
    res.headers_mut()
        .insert("X-Accel-Buffering", "no".parse().unwrap());
    res
}

/// The chat docked beside a quest's guide or a group, made the first time.
async fn docked_chat(
    State(app): State<AppState>,
    Path(username): Path<String>,
    JsBody(body): JsBody,
) -> Response {
    let schema = Z::Union(vec![
        object(vec![("quest", quest_name())]),
        object(vec![("group", string().max(80).z())]),
    ]);
    let Some(parsed) = parse(&schema, &body) else {
        return error(StatusCode::BAD_REQUEST, "Send { quest } or { group }");
    };
    let target = match str_field(&parsed, "quest") {
        Some(q) => ChatTarget::Quest(q),
        None => ChatTarget::Group(str_field(&parsed, "group").unwrap_or_default()),
    };
    match quests::guide_chat(&app.state, &username, &target).await {
        Ok(id) => ok(&json!({ "chatId": id })),
        Err(StateError::Quest(message)) => error(StatusCode::NOT_FOUND, message),
        Err(err) => fail(err),
    }
}

/// Runs a tracking change, then answers with the overview; a QuestError (unknown quest or group) is a 404.
async fn change_tracking<T>(
    app: &AppState,
    username: &str,
    change: impl Future<Output = planner_state::Result<T>>,
) -> Response {
    match change.await {
        Ok(_) => {}
        Err(StateError::Quest(message)) => return error(StatusCode::NOT_FOUND, message),
        Err(err) => return fail(err),
    }
    overview(State(app.clone()), Path(username.to_string())).await
}

async fn track(
    State(app): State<AppState>,
    Path(username): Path<String>,
    JsBody(body): JsBody,
) -> Response {
    let schema = object(vec![
        ("quest", quest_name()),
        ("group", string().max(80).z().nullable().optional()),
        ("before", quest_name().optional()),
    ]);
    let Some(b) = parse(&schema, &body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Send { quest, group?: id | null, before?: quest }",
        );
    };
    let opts = TrackOptions {
        group: b.get("group").map(|g| g.as_str().map(str::to_string)),
        before: str_field(&b, "before"),
        plan: None,
    };
    let quest = str_field(&b, "quest").unwrap_or_default();
    change_tracking(
        &app,
        &username,
        quests::track_quest(&app.state, &username, &quest, opts),
    )
    .await
}

async fn untrack(
    State(app): State<AppState>,
    Path((username, quest)): Path<(String, String)>,
) -> Response {
    change_tracking(
        &app,
        &username,
        quests::untrack_quest(&app.state, &username, &quest),
    )
    .await
}

async fn move_quest(
    State(app): State<AppState>,
    Path((username, quest)): Path<(String, String)>,
    JsBody(body): JsBody,
) -> Response {
    let Some(b) = parse(&by_schema(), &body) else {
        return error(StatusCode::BAD_REQUEST, "Send { by: -1 | 1 }");
    };
    let by = b["by"].as_i64().unwrap_or(1) as i32;
    change_tracking(
        &app,
        &username,
        quests::move_quest(&app.state, &username, &quest, by),
    )
    .await
}

async fn tick(
    State(app): State<AppState>,
    Path(username): Path<String>,
    JsBody(body): JsBody,
) -> Response {
    let schema = object(vec![
        ("quest", quest_name()),
        ("steps", string().max(10).z().array().min(1).max(500).z()),
        ("done", Z::Bool),
    ]);
    let Some(b) = parse(&schema, &body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Send { quest, steps: [ids], done: true | false }",
        );
    };
    let quest = str_field(&b, "quest").unwrap_or_default();
    let steps = strings(b.get("steps"));
    let done = b["done"] == true;
    change_tracking(
        &app,
        &username,
        quests::tick_steps(&app.state, &username, &quest, &steps, done),
    )
    .await
}

async fn create_group(
    State(app): State<AppState>,
    Path(username): Path<String>,
    JsBody(body): JsBody,
) -> Response {
    let schema = object(vec![
        ("name", string().trim().min(1).max(80).z()),
        ("parent", string().max(80).z().optional()),
        (
            "conditions",
            plans::check_schema().array().max(6).z().optional(),
        ),
        ("quests", quest_name().array().max(50).z().optional()),
    ]);
    let Some(b) = parse(&schema, &body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Send { name, parent?, conditions?, quests? }",
        );
    };
    let input = GroupInput {
        name: str_field(&b, "name").unwrap_or_default(),
        parent: str_field(&b, "parent"),
        conditions: b.get("conditions").and_then(Value::as_array).cloned(),
        plan: None,
    };
    let list = strings(b.get("quests"));
    change_tracking(
        &app,
        &username,
        quests::create_group(&app.state, &username, input, &list),
    )
    .await
}

async fn update_group(
    State(app): State<AppState>,
    Path((username, id)): Path<(String, String)>,
    JsBody(body): JsBody,
) -> Response {
    let schema = object(vec![
        ("name", string().trim().min(1).max(80).z().optional()),
        (
            "conditions",
            plans::check_schema()
                .array()
                .max(6)
                .z()
                .nullable()
                .optional(),
        ),
    ]);
    let parsed = parse(&schema, &body);
    let (Some(b), true) = (parsed, quests::is_group_id(&id)) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Send { name?, conditions?: [checks] | null }",
        );
    };
    let change = GroupChange {
        name: str_field(&b, "name"),
        conditions: b.get("conditions").map(|c| c.as_array().cloned()),
    };
    change_tracking(
        &app,
        &username,
        quests::update_group(&app.state, &username, &id, change),
    )
    .await
}

async fn remove_group(
    State(app): State<AppState>,
    Path((username, id)): Path<(String, String)>,
    RawQuery(q): RawQuery,
) -> Response {
    if !quests::is_group_id(&id) {
        return error(StatusCode::BAD_REQUEST, "Invalid group id");
    }
    let untrack = query_param(&q, "untrack").as_deref() == Some("1");
    change_tracking(
        &app,
        &username,
        quests::remove_group(&app.state, &username, &id, untrack),
    )
    .await
}

async fn move_group(
    State(app): State<AppState>,
    Path((username, id)): Path<(String, String)>,
    JsBody(body): JsBody,
) -> Response {
    let parsed = parse(&by_schema(), &body);
    let (Some(b), true) = (parsed, quests::is_group_id(&id)) else {
        return error(StatusCode::BAD_REQUEST, "Send { by: -1 | 1 }");
    };
    let by = b["by"].as_i64().unwrap_or(1) as i32;
    change_tracking(
        &app,
        &username,
        quests::move_group(&app.state, &username, &id, by),
    )
    .await
}

// --- Chats ---------------------------------------------------------------------------------------

async fn list_chats(State(app): State<AppState>) -> Response {
    match chats::list_chats(&app.state) {
        Ok(list) => ok(&json!(list)),
        Err(err) => fail(err),
    }
}

async fn create_chat(State(app): State<AppState>, JsBody(body): JsBody) -> Response {
    let schema = object(vec![("username", string().max(12).z().optional())]);
    let body = body.unwrap_or_else(|| json!({}));
    let username = zod::parse(&schema, Some(&body))
        .ok()
        .and_then(|b| str_field(&b, "username"))
        .filter(|u| !u.is_empty());
    match chats::create_chat(&app.state, username.as_deref()) {
        Ok(chat) => send_json(StatusCode::CREATED, &Value::Object(chat)),
        Err(err) => fail(err),
    }
}

fn chat_not_found() -> Response {
    error(StatusCode::NOT_FOUND, "Chat not found")
}

async fn get_chat(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    match chats::get_chat(&app.state, &id) {
        Ok(Some(chat)) => ok(&Value::Object(chat)),
        Ok(None) => chat_not_found(),
        Err(err) => fail(err),
    }
}

async fn rename_chat(
    State(app): State<AppState>,
    Path(id): Path<String>,
    JsBody(body): JsBody,
) -> Response {
    let schema = object(vec![("title", string().trim().min(1).max(80).z())]);
    let Some(b) = parse(&schema, &body) else {
        return error(StatusCode::BAD_REQUEST, "Title must be 1-80 characters");
    };
    let mut chat = match chats::get_chat(&app.state, &id) {
        Ok(Some(chat)) => chat,
        Ok(None) => return chat_not_found(),
        Err(err) => return fail(err),
    };
    chat.insert("title".into(), b["title"].clone());
    if let Err(err) = chats::save_chat(&app.state, &chat) {
        return fail(err);
    }
    ok(&Value::Object(chat))
}

async fn delete_chat(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    let session = match chats::get_chat(&app.state, &id) {
        Ok(chat) => chat.as_ref().and_then(chats::session_of),
        Err(err) => return fail(err),
    };
    match chats::delete_chat(&app.state, &id) {
        Ok(true) => {}
        Ok(false) => return chat_not_found(),
        Err(err) => return fail(err),
    }
    if let Some(s) = session
        && let Some(provider) = app.chat.provider(&s.provider)
        && let Err(err) = provider.forget_session(&s.id).await
    {
        return internal(err);
    }
    no_content()
}

// --- Plans ---------------------------------------------------------------------------------------

fn plan_not_found() -> Response {
    error(StatusCode::NOT_FOUND, "Plan not found")
}

async fn view(app: &AppState, plan: &plans::Plan) -> Response {
    ok(&Value::Object(
        plans::view_plan(&app.state, plan, None).await,
    ))
}

/// Reads a plan for a route: the plan, or the response to send instead.
#[allow(clippy::result_large_err)]
fn load_plan(app: &AppState, id: &str) -> Result<plans::Plan, Response> {
    match plans::get_plan(&app.state, id) {
        Ok(Some(p)) => Ok(p),
        Ok(None) => Err(plan_not_found()),
        Err(err) => Err(fail(err)),
    }
}

async fn list_plans(State(app): State<AppState>) -> Response {
    match plans::list_plan_views(&app.state).await {
        Ok(views) => ok(&Value::Array(
            views
                .iter()
                .map(|v| Value::Object(plans::summarise(v)))
                .collect(),
        )),
        Err(err) => fail(err),
    }
}

async fn get_plan(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    match load_plan(&app, &id) {
        Ok(plan) => view(&app, &plan).await,
        Err(res) => res,
    }
}

async fn patch_plan(
    State(app): State<AppState>,
    Path(id): Path<String>,
    JsBody(body): JsBody,
) -> Response {
    let schema = object(vec![
        ("title", string().trim().min(1).max(80).z().optional()),
        ("username", string().trim().min(1).max(12).z().optional()),
    ]);
    let Some(b) = parse(&schema, &body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Title must be 1-80 characters and username 1-12",
        );
    };
    let mut plan = match load_plan(&app, &id) {
        Ok(p) => p,
        Err(res) => return res,
    };
    for key in ["title", "username"] {
        if let Some(v) = b.get(key) {
            plan.insert(key.into(), v.clone());
        }
    }
    plan.insert("updatedAt".into(), json!(js::now_iso()));
    if let Err(err) = plans::save_plan(&app.state, &plan) {
        return fail(err);
    }
    view(&app, &plan).await
}

async fn tick_plan_step(
    State(app): State<AppState>,
    Path((id, step_id)): Path<(String, String)>,
    JsBody(body): JsBody,
) -> Response {
    let Some(b) = parse(&object(vec![("done", Z::Bool)]), &body) else {
        return error(StatusCode::BAD_REQUEST, "Send { done: true | false }");
    };
    let mut plan = match load_plan(&app, &id) {
        Ok(p) => p,
        Err(res) => return res,
    };
    let before = plans::done_steps(&plan);
    let found = plans::is_step_id(&step_id)
        && plan
            .get_mut("steps")
            .and_then(Value::as_array_mut)
            .and_then(|steps| {
                steps
                    .iter_mut()
                    .find(|s| s.get("id").and_then(Value::as_str) == Some(step_id.as_str()))
            })
            .map(|s| s["done"] = b["done"].clone())
            .is_some();
    if !found {
        return error(StatusCode::NOT_FOUND, "Step not found");
    }
    plan.insert("updatedAt".into(), json!(js::now_iso()));
    if let Err(err) = plans::save_plan(&app.state, &plan) {
        return fail(err);
    }
    // A quest step ticked here finishes the quest in the guide too.
    if let Err(err) = quests::plan_steps_changed(&app.state, &plan, &before).await {
        return fail(err);
    }
    view(&app, &plan).await
}

/// Edits made by hand in the plan view: add, edit, remove and reorder steps. Same shape as the model's update_plan.
async fn edit_plan(
    State(app): State<AppState>,
    Path(id): Path<String>,
    JsBody(body): JsBody,
) -> Response {
    let edit = match zod::parse(&plans::plan_edit_schema(), body.as_ref()) {
        Ok(e) => e,
        Err(err) => {
            return error(
                StatusCode::BAD_REQUEST,
                err.first_message().unwrap_or_else(|| "Invalid edit".into()),
            );
        }
    };
    let mut plan = match load_plan(&app, &id) {
        Ok(p) => p,
        Err(res) => return res,
    };
    let before = plans::done_steps(&plan);
    let warnings = plans::edit_plan(&app.state, &mut plan, &edit).await;
    if let Err(err) = plans::save_plan(&app.state, &plan) {
        return fail(err);
    }
    if let Err(err) = quests::plan_steps_changed(&app.state, &plan, &before).await {
        return fail(err);
    }
    let mut v = plans::view_plan(&app.state, &plan, None).await;
    v.insert("warnings".into(), json!(warnings));
    ok(&Value::Object(v))
}

/// Tracks the plan's quests in the quest guide, as a group named after the plan with a sub-group per stage.
async fn track_plan_quests(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    let plan = match load_plan(&app, &id) {
        Ok(p) => p,
        Err(res) => return res,
    };
    let Some(username) = js::get_str(&plan, "username")
        .filter(|u| !u.is_empty())
        .map(str::to_string)
    else {
        return error(
            StatusCode::BAD_REQUEST,
            "The plan doesn't track an account, so there's nobody to track its quests for.",
        );
    };
    match quests::group_from_plan(&app.state, &username, &plan, None).await {
        Ok(made) => ok(&made.to_value()),
        Err(StateError::Quest(message)) => error(StatusCode::BAD_REQUEST, message),
        Err(err) => fail(err),
    }
}

/// The player has seen these auto-done steps, so they stop counting as news.
async fn seen(
    State(app): State<AppState>,
    Path(id): Path<String>,
    JsBody(body): JsBody,
) -> Response {
    let Some(b) = parse(
        &object(vec![("steps", string().z().array().max(500).z())]),
        &body,
    ) else {
        return error(StatusCode::BAD_REQUEST, "Send { steps: [ids] }");
    };
    let mut plan = match load_plan(&app, &id) {
        Ok(p) => p,
        Err(res) => return res,
    };
    match plans::mark_seen(&app.state, &mut plan, &strings(b.get("steps"))) {
        Ok(()) => no_content(),
        Err(err) => fail(err),
    }
}

async fn delete_plan(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    match plans::delete_plan(&app.state, &id) {
        Ok(true) => no_content(),
        Ok(false) => plan_not_found(),
        Err(err) => fail(err),
    }
}
