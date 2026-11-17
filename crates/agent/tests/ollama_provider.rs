//! Tests the Ollama provider against recorded NDJSON streams from `/api/chat` and `/api/tags`,
//! served from a local mock server. If Ollama happens to be running locally with a model
//! pulled, a separate smoke test below also runs one real chat against it.

mod support;

use axum::http::StatusCode;
use planner_agent::providers::ollama::OllamaProvider;
use planner_agent::providers::{ChatEvent, ChatTurn, Provider, Role};
use serde_json::json;
use support::{EchoTool, Scripted, mock_server};

fn history() -> Vec<ChatTurn> {
    vec![ChatTurn {
        role: Role::User,
        content: "Say hi via the echo tool.".into(),
    }]
}

/// One NDJSON line (`ollama.ts`'s `/api/chat` stream framing: one JSON object per line).
fn line(value: &serde_json::Value) -> String {
    format!("{value}\n")
}

#[tokio::test]
async fn status_ready_when_model_is_pulled() {
    let (base_url, _calls) = mock_server(
        "/api/tags",
        vec![Scripted::whole(
            StatusCode::OK,
            json!({ "models": [{ "name": "qwen3:8b" }] }).to_string(),
        )],
    )
    .await;
    let provider = OllamaProvider::new(base_url, "qwen3:8b");
    let status = provider.status().await;
    assert!(status.ready);
    assert_eq!(status.detail, "Ollama model qwen3:8b.");
}

#[tokio::test]
async fn status_ready_when_model_is_pulled_with_latest_tag() {
    let (base_url, _calls) = mock_server(
        "/api/tags",
        vec![Scripted::whole(
            StatusCode::OK,
            json!({ "models": [{ "name": "qwen3:8b:latest" }] }).to_string(),
        )],
    )
    .await;
    // `ollama.ts`'s status() also accepts `${model}:latest` as a match for a bare model name.
    let provider = OllamaProvider::new(base_url, "qwen3:8b");
    assert!(provider.status().await.ready);
}

#[tokio::test]
async fn status_not_ready_when_model_is_missing() {
    let (base_url, _calls) = mock_server(
        "/api/tags",
        vec![Scripted::whole(
            StatusCode::OK,
            json!({ "models": [{ "name": "llama3.1:8b" }] }).to_string(),
        )],
    )
    .await;
    let provider = OllamaProvider::new(base_url, "qwen3:8b");
    let status = provider.status().await;
    assert!(!status.ready);
    assert!(status.detail.contains("isn't pulled"), "{}", status.detail);
}

#[tokio::test]
async fn status_not_reachable_when_server_is_down() {
    // Nothing is listening on this port.
    let provider = OllamaProvider::new("http://127.0.0.1:1", "qwen3:8b");
    let status = provider.status().await;
    assert!(!status.ready);
    assert!(status.detail.contains("not reachable"), "{}", status.detail);
}

/// A tool-call turn (the model asks to run `echo`) followed by a plain text turn, split over
/// several NDJSON chunks the way a real streaming response would arrive.
#[tokio::test]
async fn tool_call_turn_then_text_turn() {
    let turn1 = format!(
        "{}{}",
        line(&json!({
            "message": { "role": "assistant", "content": "" },
        })),
        line(&json!({
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": [{ "function": { "name": "echo", "arguments": { "text": "hi" } } }],
            },
        })),
    );
    let turn2 = format!(
        "{}{}",
        line(&json!({ "message": { "role": "assistant", "content": "Hello " } })),
        line(&json!({ "message": { "role": "assistant", "content": "world" } })),
    );

    let (base_url, calls) = mock_server(
        "/api/chat",
        vec![
            Scripted::whole(StatusCode::OK, turn1),
            Scripted::whole(StatusCode::OK, turn2),
        ],
    )
    .await;

    let provider = OllamaProvider::new(base_url, "qwen3:8b");
    let tools = EchoTool::new();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    let result = provider
        .chat(&history(), "system prompt", &tools, tx, None)
        .await
        .expect("chat should succeed");

    assert_eq!(result.reply, "Hello world");
    assert_eq!(result.steps.len(), 1);
    assert_eq!(result.steps[0].name, "echo");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);

    let tool_calls = tools.calls.lock().await;
    assert_eq!(tool_calls.len(), 1);
    assert_eq!(tool_calls[0].1, json!({ "text": "hi" }));
    drop(tool_calls);

    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    assert!(events.iter().any(|e| matches!(e, ChatEvent::Turn)));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ChatEvent::Step { step } if step.name == "echo"))
    );
}

#[tokio::test]
async fn ollama_error_chunk_fails_the_chat() {
    let body = line(&json!({ "error": "model not found" }));
    let (base_url, _calls) =
        mock_server("/api/chat", vec![Scripted::whole(StatusCode::OK, body)]).await;

    let provider = OllamaProvider::new(base_url, "qwen3:8b");
    let tools = EchoTool::new();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();

    let err = provider
        .chat(&history(), "system prompt", &tools, tx, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("model not found"), "{err}");
}

/// Real smoke test: only runs if Ollama is actually reachable locally (`curl -s
/// 127.0.0.1:11434/api/tags`), otherwise it's skipped rather than failing CI machines that don't
/// have it installed.
#[tokio::test]
async fn smoke_test_against_real_ollama_if_available() {
    let provider = OllamaProvider::new("http://127.0.0.1:11434", "qwen3:8b");
    let status = provider.status().await;
    if !status.ready {
        eprintln!("Skipping real-Ollama smoke test: {}", status.detail);
        return;
    }

    let tools = EchoTool::new();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let result = provider
        .chat(
            &[ChatTurn {
                role: Role::User,
                content: "Reply with the single word: pong".into(),
            }],
            "You are a terse test assistant. Reply with exactly the word asked for, nothing else.",
            &tools,
            tx,
            None,
        )
        .await
        .expect("real Ollama chat should succeed");
    assert!(!result.reply.is_empty());
}
