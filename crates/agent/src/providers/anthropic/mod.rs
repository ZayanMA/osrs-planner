//! Port of `backend/src/providers/anthropicApi.ts`. There's no official Anthropic Rust SDK, so
//! this calls the Messages API directly with `reqwest` and parses the SSE stream itself (see
//! `sse.rs`), running the same tool loop the TS code does over `@anthropic-ai/sdk`.

mod sse;

use super::{ChatEvent, ChatResult, ChatTurn, Emit, Provider, ProviderStatus, Result, role_str};
use crate::tool_api::ToolRunner;
use async_trait::async_trait;
use planner_core::config::Config;
use planner_core::settings::SettingsStore;
use serde_json::{Value, json};
use sse::ContentBlock;
use std::sync::Arc;
use std::time::Duration;

const MAX_ITERATIONS: usize = 20;

/// `@anthropic-ai/sdk`'s `Client` default (`client.js`: `maxRetries = 2`).
const DEFAULT_MAX_RETRIES: u32 = 2;

/// Retried like the TS SDK's `shouldRetry`: request timeouts, lock timeouts, rate limits, and
/// every 5xx (529 "overloaded" included).
fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 409 | 429) || status >= 500
}

/// `client.js`'s `calculateDefaultRetryTimeoutMillis`: exponential backoff from 0.5s, capped at
/// 8s, with up to 25% jitter taken off (never added).
fn default_backoff(max_retries: u32, retries_remaining: u32) -> Duration {
    let num_retries = max_retries.saturating_sub(retries_remaining);
    let sleep_seconds = (0.5 * 2f64.powi(num_retries as i32)).min(8.0);
    let jitter = 1.0 - rand_fraction() * 0.25;
    Duration::from_secs_f64(sleep_seconds * jitter)
}

/// A dependency-free `[0, 1)` float so this crate doesn't need to pull in `rand` just for
/// retry jitter. Not cryptographic; it only spreads out retries.
fn rand_fraction() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    (nanos % 1_000_000) as f64 / 1_000_000.0
}

/// How long to wait before a retry, honouring the server's `retry-after-ms`/`retry-after`
/// headers the way `client.js`'s `retryRequest` does, falling back to [`default_backoff`] when
/// they're absent or unparseable.
fn retry_delay(
    headers: &reqwest::header::HeaderMap,
    max_retries: u32,
    retries_remaining: u32,
) -> Duration {
    if let Some(ms) = headers
        .get("retry-after-ms")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|ms| *ms > 0.0)
    {
        return Duration::from_secs_f64(ms / 1000.0);
    }
    if let Some(seconds) = headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|s| *s > 0.0)
    {
        return Duration::from_secs_f64(seconds);
    }
    default_backoff(max_retries, retries_remaining)
}

pub struct AnthropicProvider {
    client: reqwest::Client,
    api_key: Option<String>,
    settings_location: String,
    settings: Arc<SettingsStore>,
    base_url: String,
    max_retries: u32,
}

impl AnthropicProvider {
    /// `config.anthropic.apiKey`/`config.settingsLocation` (`config.ts`). The base URL honours
    /// `ANTHROPIC_BASE_URL`, exactly as the TS SDK's `Anthropic` client constructor does, so the
    /// same env var that redirects the TS backend also redirects this one.
    pub fn new(config: &Config, settings: Arc<SettingsStore>) -> Self {
        let base_url = std::env::var("ANTHROPIC_BASE_URL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "https://api.anthropic.com".to_string());
        Self {
            client: reqwest::Client::new(),
            api_key: config.anthropic_api_key.clone(),
            settings_location: config.settings_location.clone(),
            settings,
            base_url,
            max_retries: DEFAULT_MAX_RETRIES,
        }
    }

    /// For tests: points at a local mock server instead of the real API or `ANTHROPIC_BASE_URL`.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    fn current_model(&self) -> Result<String> {
        self.settings
            .get()
            .map(|s| s.anthropic_model)
            .map_err(|e| super::ProviderError::msg(e.to_string()))
    }

    /// Sends one `/v1/messages` request, retrying on the statuses/errors the TS SDK retries on,
    /// then streams and assembles the response (`sse::drain`). Doesn't retry once the stream has
    /// started (status 200): same as the TS SDK, which only retries a request that never got a
    /// successful response.
    async fn send_and_stream(
        &self,
        api_key: &str,
        body: &Value,
        betas: &[&str],
        emit: &Emit,
    ) -> Result<sse::StreamedMessage> {
        let response = self.send_with_retries(api_key, body, betas).await?;
        sse::drain(response.bytes_stream(), emit).await
    }

    async fn send_with_retries(
        &self,
        api_key: &str,
        body: &Value,
        betas: &[&str],
    ) -> Result<reqwest::Response> {
        let mut retries_remaining = self.max_retries;
        loop {
            let mut req = self
                .client
                .post(format!(
                    "{}/v1/messages?beta=true",
                    self.base_url.trim_end_matches('/')
                ))
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01")
                .header("content-type", "application/json");
            if !betas.is_empty() {
                req = req.header("anthropic-beta", betas.join(","));
            }

            match req.json(body).send().await {
                Ok(response) if response.status().is_success() => return Ok(response),
                Ok(response) => {
                    let status = response.status().as_u16();
                    if is_retryable_status(status) && retries_remaining > 0 {
                        let delay =
                            retry_delay(response.headers(), self.max_retries, retries_remaining);
                        retries_remaining -= 1;
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    let text = response.text().await.unwrap_or_default();
                    return Err(super::ProviderError::msg(format!(
                        "Anthropic API error {status}: {text}"
                    )));
                }
                Err(err) if retries_remaining > 0 => {
                    let delay = default_backoff(self.max_retries, retries_remaining);
                    retries_remaining -= 1;
                    tokio::time::sleep(delay).await;
                    let _ = err; // Connection-level failure; nothing more to report than the retry.
                    continue;
                }
                Err(err) => return Err(err.into()),
            }
        }
    }
}

fn content_blocks_json(blocks: &[ContentBlock]) -> Vec<Value> {
    blocks
        .iter()
        .map(|b| match b {
            ContentBlock::Text(text) => json!({ "type": "text", "text": text }),
            ContentBlock::ToolUse { id, name, input } => {
                json!({ "type": "tool_use", "id": id, "name": name, "input": input })
            }
        })
        .collect()
}

#[async_trait]
impl Provider for AnthropicProvider {
    fn id(&self) -> &'static str {
        "anthropic-api"
    }

    fn label(&self) -> &'static str {
        "Anthropic API key"
    }

    async fn status(&self) -> ProviderStatus {
        match &self.api_key {
            Some(_) => {
                let model = self.current_model().unwrap_or_default();
                ProviderStatus {
                    ready: true,
                    detail: format!("Pay-per-use API, model {model}."),
                }
            }
            None => ProviderStatus {
                ready: false,
                detail: format!(
                    "Set ANTHROPIC_API_KEY in {} to enable.",
                    self.settings_location
                ),
            },
        }
    }

    async fn chat(
        &self,
        history: &[ChatTurn],
        system_prompt: &str,
        tools: &dyn ToolRunner,
        emit: Emit,
        _session: Option<&str>,
    ) -> Result<ChatResult> {
        let api_key = self
            .api_key
            .clone()
            .ok_or_else(|| super::ProviderError::msg("ANTHROPIC_API_KEY is not set."))?;
        let model = self.current_model()?;
        // Haiku has no server-side refusal fallback; the other current models do.
        let use_fallback = !model.contains("haiku");
        let betas: Vec<&str> = if use_fallback {
            vec!["server-side-fallback-2026-07-01"]
        } else {
            Vec::new()
        };

        let tool_specs = tools.tool_specs();
        let api_tools: Vec<Value> = tool_specs
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.input_schema,
                })
            })
            .collect();

        let mut messages: Vec<Value> = history
            .iter()
            .map(|t| json!({ "role": role_str(&t.role), "content": t.content }))
            .collect();
        let mut steps = Vec::new();

        for i in 0..MAX_ITERATIONS {
            if i > 0 {
                let _ = emit.send(ChatEvent::Turn);
            }

            let mut body = json!({
                "model": model,
                "max_tokens": 64000,
                "system": system_prompt,
                "tools": api_tools,
                "messages": messages,
                "stream": true,
                "output_config": { "effort": "medium" },
            });
            if use_fallback {
                body["fallbacks"] = json!("default");
            }

            let streamed = self.send_and_stream(&api_key, &body, &betas, &emit).await?;

            if streamed.stop_reason.as_deref() == Some("pause_turn") {
                messages.push(json!({
                    "role": "assistant",
                    "content": content_blocks_json(&streamed.content),
                }));
                continue;
            }

            let text = streamed
                .content
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text(t) => Some(t.as_str()),
                    ContentBlock::ToolUse { .. } => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_string();

            if streamed.stop_reason.as_deref() == Some("refusal") {
                return Ok(ChatResult {
                    reply: if text.is_empty() {
                        "Claude declined to answer that request.".to_string()
                    } else {
                        text
                    },
                    steps,
                    session: None,
                });
            }

            let tool_uses: Vec<(String, String, Value)> = streamed
                .content
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::ToolUse { id, name, input } => {
                        Some((id.clone(), name.clone(), input.clone()))
                    }
                    ContentBlock::Text(_) => None,
                })
                .collect();

            if streamed.stop_reason.as_deref() != Some("tool_use") || tool_uses.is_empty() {
                if streamed.stop_reason.as_deref() == Some("max_tokens") {
                    return Err(super::ProviderError::msg(
                        "Response hit max_tokens before finishing.",
                    ));
                }
                return Ok(ChatResult {
                    reply: text,
                    steps,
                    session: None,
                });
            }

            messages.push(json!({
                "role": "assistant",
                "content": content_blocks_json(&streamed.content),
            }));

            // All results go back in one user message so Claude keeps making parallel calls;
            // run them concurrently like the TS code's `Promise.all`.
            let results =
                futures_util::future::join_all(tool_uses.iter().map(|(_, name, input)| {
                    super::run_tool_and_emit(tools, &emit, name, input.clone())
                }))
                .await;
            steps.extend(results.iter().map(|r| r.step.clone()));

            let tool_result_blocks: Vec<Value> = tool_uses
                .iter()
                .zip(results.iter())
                .map(|((id, _, _), result)| {
                    json!({
                        "type": "tool_result",
                        "tool_use_id": id,
                        "content": result.output,
                        "is_error": !result.ok,
                    })
                })
                .collect();
            messages.push(json!({ "role": "user", "content": tool_result_blocks }));
        }

        Err(super::ProviderError::msg(format!(
            "Stopped after {MAX_ITERATIONS} tool rounds without a final answer."
        )))
    }
}
