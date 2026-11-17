//! Tests the Anthropic provider against recorded SSE streams served from a local mock server
//! (no real API key, per the issue: there isn't one to test with). Covers a tool_use turn with
//! `input_json_delta` split across network chunks, a multi-turn tool loop, a mid-stream `error`
//! event, and a 529-then-success retry.

mod support;

use axum::http::StatusCode;
use planner_agent::providers::anthropic::AnthropicProvider;
use planner_agent::providers::{ChatEvent, ChatTurn, Provider, Role};
use planner_core::config::{Config, ExternalApis};
use planner_core::settings::{Settings, SettingsStore};
use serde_json::json;
use std::sync::Arc;
use support::{EchoTool, Scripted, chunk_bytes, mock_server, sse_event};

fn test_config() -> Config {
    Config {
        settings_location: "backend/.env".into(),
        host: "127.0.0.1".into(),
        port: 4100,
        data_dir: std::env::temp_dir(),
        runelite_dir: std::env::temp_dir(),
        user_agent: "test-agent".into(),
        default_provider: "anthropic-api".into(),
        claude_code_model: "claude-sonnet-5-5".into(),
        claude_code_path: None,
        anthropic_api_key: Some("test-key".into()),
        anthropic_model: "claude-sonnet-5-5".into(),
        ollama_url: "http://127.0.0.1:11434".into(),
        ollama_model: "qwen3:8b".into(),
        external_apis: ExternalApis {
            hiscores_base_url: "http://127.0.0.1:9".into(),
            wiki_sync_base_url: "http://127.0.0.1:9".into(),
            prices_base_url: "http://127.0.0.1:9".into(),
            wiki_base_url: "http://127.0.0.1:9".into(),
        },
    }
}

fn test_settings_store(dir: &std::path::Path) -> Arc<SettingsStore> {
    Arc::new(SettingsStore::with_defaults(
        dir,
        Settings {
            claude_code_model: "claude-sonnet-5-5".into(),
            anthropic_model: "claude-sonnet-5-5".into(),
            free_to_play: false,
        },
    ))
}

fn history() -> Vec<ChatTurn> {
    vec![ChatTurn {
        role: Role::User,
        content: "Say hi via the echo tool.".into(),
    }]
}

#[tokio::test]
async fn status_reports_ready_with_key_and_model() {
    let dir = tempfile::tempdir().unwrap();
    let provider = AnthropicProvider::new(&test_config(), test_settings_store(dir.path()));
    let status = provider.status().await;
    assert!(status.ready);
    assert_eq!(status.detail, "Pay-per-use API, model claude-sonnet-5-5.");
}

#[tokio::test]
async fn status_reports_not_ready_without_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = test_config();
    config.anthropic_api_key = None;
    let provider = AnthropicProvider::new(&config, test_settings_store(dir.path()));
    let status = provider.status().await;
    assert!(!status.ready);
    assert_eq!(
        status.detail,
        "Set ANTHROPIC_API_KEY in backend/.env to enable."
    );
}

#[tokio::test]
async fn missing_api_key_fails_chat_with_exact_ts_message() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = test_config();
    config.anthropic_api_key = None;
    let provider = AnthropicProvider::new(&config, test_settings_store(dir.path()));
    let tools = EchoTool::new();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();

    let err = provider
        .chat(&history(), "system prompt", &tools, tx, None)
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "ANTHROPIC_API_KEY is not set.");
}

/// Turn 1: a `tool_use` block whose `input` arrives as several `input_json_delta` fragments,
/// split across network chunks that don't align with the delta events. Turn 2 (after the tool
/// result is sent back): a plain text reply, ending the chat.
#[tokio::test]
async fn tool_use_turn_then_text_turn() {
    let turn1 = [
        sse_event(
            "message_start",
            &json!({"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"model":"claude-sonnet-5-5","stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":10,"output_tokens":0}}}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"echo","input":{}}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"te"}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"xt\":\"hi"}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"}"}}),
        ),
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":0}),
        ),
        sse_event(
            "message_delta",
            &json!({"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":5}}),
        ),
        sse_event("message_stop", &json!({"type":"message_stop"})),
    ]
    .concat();

    let turn2 = [
        sse_event(
            "message_start",
            &json!({"type":"message_start","message":{"id":"msg_2","type":"message","role":"assistant","content":[],"model":"claude-sonnet-5-5","stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":20,"output_tokens":0}}}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello "}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"world"}}),
        ),
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":0}),
        ),
        sse_event(
            "message_delta",
            &json!({"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":2}}),
        ),
        sse_event("message_stop", &json!({"type":"message_stop"})),
    ]
    .concat();

    let (base_url, calls) = mock_server(
        "/v1/messages",
        vec![
            Scripted::chunked(StatusCode::OK, chunk_bytes(&turn1, 17)),
            Scripted::chunked(StatusCode::OK, chunk_bytes(&turn2, 23)),
        ],
    )
    .await;

    let dir = tempfile::tempdir().unwrap();
    let provider = AnthropicProvider::new(&test_config(), test_settings_store(dir.path()))
        .with_base_url(base_url);
    let tools = EchoTool::new();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    let result = provider
        .chat(&history(), "system prompt", &tools, tx, None)
        .await
        .expect("chat should succeed");

    assert_eq!(result.reply, "Hello world");
    assert_eq!(result.steps.len(), 1);
    assert_eq!(result.steps[0].name, "echo");
    assert!(result.steps[0].ok);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);

    // The tool actually ran with the reassembled input: {"text": "hi"}.
    let tool_calls = tools.calls.lock().await;
    assert_eq!(tool_calls.len(), 1);
    assert_eq!(tool_calls[0].0, "echo");
    assert_eq!(tool_calls[0].1, json!({ "text": "hi" }));
    drop(tool_calls);

    // Events: text deltas for "Hello " and "world", a step for the tool call, and a turn marker
    // between turn 1 (tool_use) and turn 2 (the text reply).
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
    let text: String = events
        .iter()
        .filter_map(|e| match e {
            ChatEvent::Text { delta } => Some(delta.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "Hello world");
}

/// A mid-stream `error` event (e.g. the model got overloaded partway through generating) ends
/// the chat with an error; nothing in the TS code retries once a stream has actually started.
#[tokio::test]
async fn mid_stream_error_event_fails_the_chat() {
    let body = [
        sse_event(
            "message_start",
            &json!({"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"model":"claude-sonnet-5-5","stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":10,"output_tokens":0}}}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"partial"}}),
        ),
        sse_event(
            "error",
            &json!({"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}),
        ),
    ]
    .concat();

    let (base_url, _calls) =
        mock_server("/v1/messages", vec![Scripted::whole(StatusCode::OK, body)]).await;

    let dir = tempfile::tempdir().unwrap();
    let provider = AnthropicProvider::new(&test_config(), test_settings_store(dir.path()))
        .with_base_url(base_url);
    let tools = EchoTool::new();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();

    let err = provider
        .chat(&history(), "system prompt", &tools, tx, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Overloaded"), "{err}");
}

/// The first request gets a 529 (overloaded), which the TS SDK's default retry policy (any
/// 5xx) retries; the second succeeds, so the chat still completes.
#[tokio::test]
async fn retries_529_then_succeeds() {
    let success_body = [
        sse_event(
            "message_start",
            &json!({"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"model":"claude-sonnet-5-5","stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":10,"output_tokens":0}}}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Back up and running."}}),
        ),
        sse_event(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":0}),
        ),
        sse_event(
            "message_delta",
            &json!({"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":4}}),
        ),
        sse_event("message_stop", &json!({"type":"message_stop"})),
    ]
    .concat();

    let overloaded =
        json!({"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}})
            .to_string();

    let (base_url, calls) = mock_server(
        "/v1/messages",
        vec![
            Scripted::whole(StatusCode::from_u16(529).unwrap(), overloaded),
            Scripted::whole(StatusCode::OK, success_body),
        ],
    )
    .await;

    let dir = tempfile::tempdir().unwrap();
    // retry-after headers aren't set by the mock, so this sleeps the default backoff (capped at
    // 8s, starting at 0.5s for the first retry) once — acceptable for a test.
    let provider = AnthropicProvider::new(&test_config(), test_settings_store(dir.path()))
        .with_base_url(base_url)
        .with_max_retries(2);
    let tools = EchoTool::new();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();

    let result = provider
        .chat(&history(), "system prompt", &tools, tx, None)
        .await
        .expect("should succeed after one retry");

    assert_eq!(result.reply, "Back up and running.");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
}
