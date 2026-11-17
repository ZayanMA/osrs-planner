//! Shared test helpers: a minimal mock HTTP server (so the provider tests don't need a real
//! Anthropic API key or a running Ollama) and a stub [`ToolRunner`].
//!
//! This file is `mod`-included separately by each integration test binary (`anthropic_provider`,
//! `ollama_provider`), so a helper only one of them uses looks unused to that binary; `dead_code`
//! is allowed for the module rather than trimmed per-binary.
#![allow(dead_code)]

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use bytes::Bytes;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Mutex;

/// One scripted HTTP response: a status and a body, optionally delivered in several chunks (to
/// exercise a consumer that has to reassemble a message split across network reads, like an SSE
/// event whose `input_json_delta` arrives in pieces).
pub struct Scripted {
    pub status: StatusCode,
    pub chunks: Vec<Vec<u8>>,
}

impl Scripted {
    pub fn whole(status: StatusCode, body: impl Into<Vec<u8>>) -> Self {
        Scripted {
            status,
            chunks: vec![body.into()],
        }
    }

    pub fn chunked(status: StatusCode, chunks: Vec<Vec<u8>>) -> Self {
        Scripted { status, chunks }
    }
}

struct QueueState {
    responses: Vec<Scripted>,
}

/// Starts a mock server on an ephemeral localhost port that serves `responses` in order (first
/// scripted response for the first request, and so on) for every request to `path`, regardless
/// of method. Returns the server's base URL (`http://127.0.0.1:PORT`, no trailing slash) and a
/// counter of requests actually received, for tests that assert a retry happened.
pub async fn mock_server(path: &str, responses: Vec<Scripted>) -> (String, Arc<AtomicUsize>) {
    let queue = Arc::new(Mutex::new(QueueState { responses }));
    let calls = Arc::new(AtomicUsize::new(0));

    let app = Router::new()
        .route(path, get(serve_next).post(serve_next))
        .with_state((queue, calls.clone()));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app.into_make_service())
            .await
            .unwrap();
    });

    (format!("http://{addr}"), calls)
}

async fn serve_next(
    State((queue, calls)): State<(Arc<Mutex<QueueState>>, Arc<AtomicUsize>)>,
) -> Response {
    calls.fetch_add(1, Ordering::SeqCst);
    let scripted = {
        let mut state = queue.lock().await;
        if state.responses.is_empty() {
            panic!("mock server got more requests than were scripted");
        }
        state.responses.remove(0)
    };

    let chunks = scripted.chunks;
    let stream = futures_util::stream::iter(
        chunks
            .into_iter()
            .map(|c| Ok::<Bytes, std::io::Error>(Bytes::from(c))),
    );
    Response::builder()
        .status(scripted.status)
        .body(Body::from_stream(stream))
        .unwrap()
}

/// One SSE event block (`event: <name>\ndata: <json>\n\n`), the Anthropic Messages API's framing.
pub fn sse_event(name: &str, data: &serde_json::Value) -> String {
    format!("event: {name}\ndata: {}\n\n", data)
}

/// Splits a string into byte chunks of roughly `size` bytes, deliberately not aligned to SSE
/// event (or even line) boundaries, so a test can check the parser reassembles a message split
/// across arbitrary network reads.
pub fn chunk_bytes(body: &str, size: usize) -> Vec<Vec<u8>> {
    body.as_bytes().chunks(size).map(|c| c.to_vec()).collect()
}

/// A [`ToolRunner`] with one tool, `echo`, that returns its own `text` argument. Records every
/// call it ran (name + args) so a test can assert the provider called it with the right input.
pub struct EchoTool {
    pub calls: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
}

impl EchoTool {
    pub fn new() -> Self {
        EchoTool {
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

#[async_trait::async_trait]
impl planner_agent::tool_api::ToolRunner for EchoTool {
    fn tool_specs(&self) -> Vec<planner_agent::tool_api::ToolSpec> {
        vec![planner_agent::tool_api::ToolSpec {
            name: "echo".to_string(),
            description: "Echoes its text argument back.".to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"],
            }),
            read_only: true,
        }]
    }

    async fn run(
        &self,
        name: &str,
        args: serde_json::Value,
    ) -> planner_agent::tool_api::ToolResult {
        self.calls
            .lock()
            .await
            .push((name.to_string(), args.clone()));
        let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
        planner_agent::tool_api::ToolResult {
            output: serde_json::json!({ "echoed": text }).to_string(),
            ok: true,
            step: planner_agent::tool_api::ToolStep {
                name: name.to_string(),
                label: format!("Echoed \"{text}\""),
                detail: None,
                sources: Vec::new(),
                ok: true,
                plan: None,
            },
        }
    }
}
