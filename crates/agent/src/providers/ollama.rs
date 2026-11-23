//! Port of `backend/src/providers/ollama.ts`: local models through Ollama's native `/api/chat`
//! endpoint. Use a model with tool-calling support (e.g. qwen3, llama3.1+); small models follow
//! the "read the wiki first" instructions less reliably than Claude does.

use super::{
    ChatEvent, ChatResult, ChatTurn, Emit, Provider, ProviderStatus, Result, role_str,
    run_tool_and_emit,
};
use crate::tool_api::{ToolRunner, ToolSpec};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;

const MAX_ITERATIONS: usize = 12;

/// One Ollama chat message, exactly as `ollama.ts`'s `OllamaMessage` interface: the field names
/// are sent to Ollama verbatim (no case conversion in the TS code, so none here either).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OllamaMessage {
    /// "system" | "user" | "assistant" | "tool"
    pub role: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<OllamaToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaToolCall {
    pub function: OllamaFunctionCall,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaFunctionCall {
    pub name: String,
    pub arguments: serde_json::Value,
}

/// One line of `/api/chat`'s NDJSON stream (`ollama.ts`'s inline chunk type).
#[derive(Debug, Deserialize)]
struct Chunk {
    message: Option<OllamaMessage>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TagsResponse {
    models: Vec<TagsModel>,
}

#[derive(Debug, Deserialize)]
struct TagsModel {
    name: String,
}

pub struct OllamaProvider {
    client: reqwest::Client,
    url: String,
    model: String,
}

impl OllamaProvider {
    /// `url` is `config.ollama.url` (already trimmed of one trailing slash), `model`
    /// `config.ollama.model` (`OLLAMA_URL`/`OLLAMA_MODEL`; not settings — `settings.ts` has no
    /// Ollama fields).
    pub fn new(url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            client: reqwest::Client::new(),
            url: url.into(),
            model: model.into(),
        }
    }

    async fn fetch_tag_names(&self) -> std::result::Result<Vec<String>, String> {
        let res = self
            .client
            .get(format!("{}/api/tags", self.url))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            return Err(format!("Ollama returned HTTP {status}: {text}"));
        }
        let parsed: TagsResponse = res.json().await.map_err(|e| e.to_string())?;
        Ok(parsed.models.into_iter().map(|m| m.name).collect())
    }

    /// Streams one `/api/chat` reply, passing text along as it arrives, and returns the whole
    /// message (`ollama.ts`'s `streamChat`).
    async fn stream_chat(
        &self,
        messages: &[OllamaMessage],
        tools: &[ToolSpec],
        emit: &Emit,
    ) -> Result<OllamaMessage> {
        let body = json!({
            "model": self.model,
            "messages": messages,
            "tools": ollama_tools(tools),
            "stream": true,
        });
        let res = self
            .client
            .post(format!("{}/api/chat", self.url))
            .json(&body)
            .send()
            .await?;
        if !res.status().is_success() {
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            return Err(super::ProviderError::msg(format!(
                "Ollama returned HTTP {status}: {text}"
            )));
        }

        let mut reply = OllamaMessage {
            role: "assistant".to_string(),
            content: String::new(),
            tool_calls: None,
            tool_name: None,
        };
        let mut buffer = String::new();
        let mut stream = res.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let bytes = chunk?;
            buffer.push_str(&String::from_utf8_lossy(&bytes));
            while let Some(pos) = buffer.find('\n') {
                let line = buffer[..pos].to_string();
                buffer.drain(..=pos);
                handle_line(&line, &mut reply, emit)?;
            }
        }
        handle_line(&buffer, &mut reply, emit)?;
        Ok(reply)
    }
}

/// Parses and applies one NDJSON line, or does nothing for a blank one (`ollama.ts`'s `handle`).
fn handle_line(line: &str, reply: &mut OllamaMessage, emit: &Emit) -> Result<()> {
    if line.trim().is_empty() {
        return Ok(());
    }
    let chunk: Chunk = serde_json::from_str(line)?;
    if let Some(error) = chunk.error {
        return Err(super::ProviderError::msg(format!("Ollama: {error}")));
    }
    if let Some(message) = chunk.message {
        if !message.content.is_empty() {
            reply.content.push_str(&message.content);
            let _ = emit.send(ChatEvent::Text {
                delta: message.content,
            });
        }
        if let Some(calls) = message.tool_calls
            && !calls.is_empty()
        {
            reply.tool_calls.get_or_insert_with(Vec::new).extend(calls);
        }
    }
    Ok(())
}

fn ollama_tools(specs: &[ToolSpec]) -> Vec<serde_json::Value> {
    specs
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.input_schema,
                },
            })
        })
        .collect()
}

#[async_trait]
impl Provider for OllamaProvider {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn label(&self) -> &'static str {
        "Local model (Ollama)"
    }

    async fn status(&self) -> ProviderStatus {
        match self.fetch_tag_names().await {
            Ok(names) => {
                let found = names
                    .iter()
                    .any(|n| n == &self.model || n == &format!("{}:latest", self.model));
                if found {
                    ProviderStatus {
                        ready: true,
                        detail: format!("Ollama model {}.", self.model),
                    }
                } else {
                    ProviderStatus {
                        ready: false,
                        detail: format!(
                            "Ollama is running but \"{}\" isn't pulled (ollama pull {}).",
                            self.model, self.model
                        ),
                    }
                }
            }
            Err(_) => ProviderStatus {
                ready: false,
                detail: format!("Ollama not reachable at {}.", self.url),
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
        let mut messages = vec![OllamaMessage {
            role: "system".to_string(),
            content: system_prompt.to_string(),
            tool_calls: None,
            tool_name: None,
        }];
        messages.extend(history.iter().map(|t| OllamaMessage {
            role: role_str(&t.role).to_string(),
            content: t.content.clone(),
            tool_calls: None,
            tool_name: None,
        }));

        let specs = tools.tool_specs();
        let mut steps = Vec::new();

        for i in 0..MAX_ITERATIONS {
            if i > 0 {
                let _ = emit.send(ChatEvent::Turn);
            }
            let message = self.stream_chat(&messages, &specs, &emit).await?;
            messages.push(message.clone());

            let Some(tool_calls) = message.tool_calls.filter(|c| !c.is_empty()) else {
                return Ok(ChatResult {
                    reply: message.content.trim().to_string(),
                    steps,
                    session: None,
                });
            };

            for call in tool_calls {
                let result =
                    run_tool_and_emit(tools, &emit, &call.function.name, call.function.arguments)
                        .await;
                steps.push(result.step.clone());
                messages.push(OllamaMessage {
                    role: "tool".to_string(),
                    content: result.output,
                    tool_calls: None,
                    tool_name: Some(call.function.name),
                });
            }
        }

        Err(super::ProviderError::msg(format!(
            "Stopped after {MAX_ITERATIONS} tool rounds without a final answer."
        )))
    }
}
