//! Tests for the chat route (`chat.rs`), with a provider that answers when it's told to.

use super::*;
use crate::state_routes::router;
use async_trait::async_trait;
use axum::http::Request;
use planner_agent::providers::{ChatResult, Emit, ProviderStatus};
use planner_agent::tool_api::NoTools;
use std::sync::Mutex as StdMutex;
use tokio::sync::Notify;
use tower::ServiceExt;

/// A provider that waits to be let go, then answers with the next session in line.
#[derive(Default)]
struct Fake {
    go: Notify,
    histories: StdMutex<Vec<(usize, Option<String>, String)>>,
    forgotten: StdMutex<Vec<String>>,
    sessions: StdMutex<Vec<String>>,
}

#[async_trait]
impl Provider for Fake {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn label(&self) -> &'static str {
        "Fake"
    }
    async fn status(&self) -> ProviderStatus {
        ProviderStatus {
            ready: true,
            detail: String::new(),
        }
    }
    async fn chat(
        &self,
        history: &[ChatTurn],
        _prompt: &str,
        _tools: &dyn ToolRunner,
        emit: Emit,
        session: Option<&str>,
    ) -> planner_agent::providers::Result<ChatResult> {
        let last = history
            .last()
            .map(|t| t.content.clone())
            .unwrap_or_default();
        self.histories
            .lock()
            .unwrap()
            .push((history.len(), session.map(str::to_string), last));
        self.go.notified().await;
        let _ = emit.send(ChatEvent::Text { delta: "Hi".into() });
        Ok(ChatResult {
            reply: "Hi there".into(),
            steps: Vec::new(),
            session: self.sessions.lock().unwrap().pop(),
        })
    }
    async fn forget_session(&self, session: &str) -> planner_agent::providers::Result<()> {
        self.forgotten.lock().unwrap().push(session.to_string());
        Ok(())
    }
}

fn app(dir: &std::path::Path, fake: Arc<Fake>) -> (axum::Router, AppState) {
    let nowhere = "http://127.0.0.1:9".to_string();
    let config = Arc::new(planner_core::config::Config {
        runelite_dir: dir.join(".runelite"),
        default_provider: "fake".into(),
        ollama_url: nowhere.clone(),
        external_apis: planner_core::config::ExternalApis {
            hiscores_base_url: nowhere.clone(),
            wiki_sync_base_url: nowhere.clone(),
            prices_base_url: nowhere.clone(),
            wiki_base_url: nowhere,
        },
        ..planner_core::config::Config::for_tests(dir)
    });
    let settings = Arc::new(planner_core::settings::SettingsStore::new(&config));
    let osrs = Arc::new(planner_osrs::OsrsContext::new(&config));
    let tools: ToolsFor = Arc::new(|_| Arc::new(NoTools) as Arc<dyn ToolRunner>);
    let prompt: SystemPrompt = Arc::new(|_| String::new());
    let state = AppState {
        state: Arc::new(planner_state::StateContext::new(dir, osrs.clone())),
        chat: Arc::new(ChatHooks::new(vec![fake], tools, prompt)),
        wiki: Arc::new(planner_wiki::GraphContext::new(dir)),
        wiki_sync: Arc::new(crate::WikiService::new(Arc::new(
            planner_wiki::sync::SyncContext::from_config(&config),
        ))),
        config,
        settings,
        osrs,
        desktop: None,
    };
    (
        axum::Router::new()
            .nest("/api", router())
            .with_state(state.clone()),
        state,
    )
}

fn post(path: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn wait_until(check: impl Fn() -> bool) {
    for _ in 0..500 {
        if check() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("timed out");
}

fn message_count(state: &AppState, id: &str) -> usize {
    chats::get_chat(&state.state, id).unwrap().unwrap()["messages"]
        .as_array()
        .unwrap()
        .len()
}

#[tokio::test]
async fn a_reply_finishes_and_saves_after_the_client_goes_and_a_busy_chat_is_409() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    fake.sessions.lock().unwrap().push("s1".into());
    let (app, state) = app(dir.path(), fake.clone());
    let chat = chats::create_chat(&state.state, Some("Zezima")).unwrap();
    let id = js::get_str(&chat, "id").unwrap().to_string();
    let path = format!("/api/chats/{id}/messages");

    let res = app
        .clone()
        .oneshot(post(
            &path,
            json!({ "provider": "fake", "content": " Hello\n there " }),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "application/x-ndjson");
    // The browser goes away before the reply is written.
    drop(res);

    let busy = app
        .clone()
        .oneshot(post(
            &path,
            json!({ "provider": "fake", "content": "again" }),
        ))
        .await
        .unwrap();
    assert_eq!(busy.status(), StatusCode::CONFLICT);

    wait_until(|| !fake.histories.lock().unwrap().is_empty()).await;
    fake.go.notify_one();
    wait_until(|| message_count(&state, &id) == 2).await;
    let saved = chats::get_chat(&state.state, &id).unwrap().unwrap();
    assert_eq!(saved["title"], "Hello there");
    assert_eq!(saved["messages"][1]["content"], "Hi there");
    assert_eq!(
        saved["session"],
        json!({ "provider": "fake", "id": "s1", "covers": 2 })
    );
    let keys: Vec<&String> = saved.keys().collect();
    assert_eq!(
        keys,
        [
            "id",
            "title",
            "username",
            "createdAt",
            "updatedAt",
            "messages",
            "provider",
            "session"
        ]
    );

    // The next message resumes the session, which covers every earlier message; a new session
    // replaces it, and the old one is forgotten.
    wait_until(|| !state.chat.in_flight.lock().unwrap().contains(&id)).await;
    fake.sessions.lock().unwrap().push("s2".into());
    let res = app
        .clone()
        .oneshot(post(
            &path,
            json!({ "provider": "fake", "content": "next" }),
        ))
        .await
        .unwrap();
    wait_until(|| fake.histories.lock().unwrap().len() == 2).await;
    fake.go.notify_one();
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let lines: Vec<&str> = std::str::from_utf8(&body).unwrap().lines().collect();
    assert_eq!(lines[0], r#"{"type":"text","delta":"Hi"}"#);
    let done: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(done["type"], "done");
    assert_eq!(done["chat"]["session"]["id"], "s2");
    assert_eq!(fake.histories.lock().unwrap()[1].1.as_deref(), Some("s1"));
    assert_eq!(*fake.forgotten.lock().unwrap(), vec!["s1".to_string()]);
}

#[tokio::test]
async fn only_the_last_40_messages_go_and_a_session_that_missed_some_is_not_resumed() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let (app, state) = app(dir.path(), fake.clone());
    let mut chat = chats::create_chat(&state.state, None).unwrap();
    let now = js::now_iso();
    let mut messages: Vec<Value> = (0..50)
        .map(|i| {
            message(
                if i % 2 == 0 { "user" } else { "assistant" },
                &format!("m{i}"),
                &now,
            )
        })
        .collect();
    // A failed reply is never sent back to the model.
    messages
        .push(json!({ "role": "assistant", "content": "oops", "error": true, "createdAt": now }));
    chat.insert("messages".into(), json!(messages));
    chat.insert(
        "session".into(),
        json!({ "provider": "fake", "id": "old", "covers": 10 }),
    );
    chats::save_chat(&state.state, &chat).unwrap();
    let id = js::get_str(&chat, "id").unwrap().to_string();

    let res = app
        .oneshot(post(
            &format!("/api/chats/{id}/messages"),
            json!({ "provider": "fake", "content": "latest" }),
        ))
        .await
        .unwrap();
    wait_until(|| !fake.histories.lock().unwrap().is_empty()).await;
    fake.go.notify_one();
    let _ = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let (len, session, last) = fake.histories.lock().unwrap()[0].clone();
    assert_eq!(len, HISTORY_LIMIT);
    assert_eq!(session, None);
    assert_eq!(last, "latest");
    // No session came back, so the chat keeps none, and the old one is forgotten.
    let saved = chats::get_chat(&state.state, &id).unwrap().unwrap();
    assert!(saved.get("session").is_none());
    assert_eq!(*fake.forgotten.lock().unwrap(), vec!["old".to_string()]);
}

#[tokio::test]
async fn a_bad_body_is_zods_message() {
    let dir = tempfile::tempdir().unwrap();
    let (app, state) = app(dir.path(), Arc::new(Fake::default()));
    let chat = chats::create_chat(&state.state, None).unwrap();
    let id = js::get_str(&chat, "id").unwrap();
    let res = app
        .oneshot(post(
            &format!("/api/chats/{id}/messages"),
            json!({ "provider": "nope", "content": "x" }),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        body["error"],
        "[\n  {\n    \"code\": \"invalid_value\",\n    \"values\": [\n      \"fake\"\n    ],\n    \"path\": [\n      \"provider\"\n    ],\n    \"message\": \"Invalid option: expected one of \\\"fake\\\"\"\n  }\n]"
    );
}
