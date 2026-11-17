//! Parses the Anthropic Messages API's SSE stream into one final message: the events
//! `message_start`, `content_block_start`/`delta`/`stop`, `message_delta`, `message_stop`,
//! `ping` and `error`, documented at
//! <https://docs.anthropic.com/en/api/messages-streaming>. Mirrors what the TS SDK's
//! `MessageStream` does internally (`stream.on("text", ...)` + `stream.finalMessage()`), since
//! there's no official Anthropic Rust SDK to drive it for us.

use crate::providers::{ChatEvent, Emit, ProviderError, Result};
use eventsource_stream::Eventsource;
use futures_util::{Stream, StreamExt};
use serde_json::Value;

/// One content block of the final assembled message, in the order the model produced them.
#[derive(Debug, Clone, PartialEq)]
pub enum ContentBlock {
    Text(String),
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
}

/// The result of draining one SSE stream to its end (`message_stop`): the assembled content
/// blocks and the stop reason the TS code branches on (`tool_use`, `pause_turn`, `refusal`,
/// `max_tokens`, `end_turn`, ...).
#[derive(Debug, Default)]
pub struct StreamedMessage {
    pub content: Vec<ContentBlock>,
    pub stop_reason: Option<String>,
}

/// While a block is still streaming, before `content_block_stop` finalizes it.
enum BlockBuilder {
    Text(String),
    ToolUse {
        id: String,
        name: String,
        /// `input_json_delta`'s `partial_json` fragments, concatenated; parsed once complete.
        partial_json: String,
    },
}

/// Reads a `reqwest` byte stream as SSE and assembles the final message, emitting a
/// [`ChatEvent::Text`] for every `text_delta` as it arrives (the TS SDK's `stream.on("text")`).
/// Returns `Err` on a mid-stream `error` event or malformed event data; a stream that ends
/// without `message_stop` (connection dropped) is also an error.
pub async fn drain<S>(byte_stream: S, emit: &Emit) -> Result<StreamedMessage>
where
    S: Stream<Item = std::result::Result<bytes::Bytes, reqwest::Error>> + Unpin,
{
    let mut events = byte_stream.eventsource();
    let mut blocks: Vec<Option<BlockBuilder>> = Vec::new();
    let mut stop_reason = None;
    let mut saw_message_stop = false;

    while let Some(event) = events.next().await {
        let event = event.map_err(|e| ProviderError::msg(e.to_string()))?;
        if event.data.is_empty() {
            continue;
        }
        let data: Value = serde_json::from_str(&event.data)?;
        let event_type = data.get("type").and_then(Value::as_str).unwrap_or_default();

        match event_type {
            "ping" | "message_start" => {}
            "content_block_start" => {
                let index = index_of(&data)?;
                let block = data.get("content_block").ok_or_else(|| {
                    ProviderError::msg("content_block_start missing content_block")
                })?;
                let builder = match block.get("type").and_then(Value::as_str) {
                    Some("text") => BlockBuilder::Text(
                        block
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    ),
                    Some("tool_use") => BlockBuilder::ToolUse {
                        id: str_field(block, "id")?,
                        name: str_field(block, "name")?,
                        partial_json: String::new(),
                    },
                    other => {
                        return Err(ProviderError::msg(format!(
                            "unsupported content_block type: {other:?}"
                        )));
                    }
                };
                set_block(&mut blocks, index, builder);
            }
            "content_block_delta" => {
                let index = index_of(&data)?;
                let delta = data
                    .get("delta")
                    .ok_or_else(|| ProviderError::msg("content_block_delta missing delta"))?;
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        let text = str_field(delta, "text")?;
                        if let Some(Some(BlockBuilder::Text(existing))) = blocks.get_mut(index) {
                            existing.push_str(&text);
                        }
                        let _ = emit.send(ChatEvent::Text { delta: text });
                    }
                    Some("input_json_delta") => {
                        let fragment = str_field(delta, "partial_json")?;
                        if let Some(Some(BlockBuilder::ToolUse { partial_json, .. })) =
                            blocks.get_mut(index)
                        {
                            partial_json.push_str(&fragment);
                        }
                    }
                    // citations_delta and other future delta kinds carry nothing the chat loop
                    // or the UI needs; ignored like the TS SDK's stream.on("text") does for them.
                    _ => {}
                }
            }
            "content_block_stop" => {} // Nothing to do: the block is already fully built.
            "message_delta" => {
                if let Some(reason) = data
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(Value::as_str)
                {
                    stop_reason = Some(reason.to_string());
                }
            }
            "message_stop" => {
                saw_message_stop = true;
                break;
            }
            "error" => {
                let message = data
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error")
                    .to_string();
                return Err(ProviderError::msg(format!("Anthropic: {message}")));
            }
            other => {
                tracing::debug!("anthropic: ignoring unknown SSE event type {other}");
            }
        }
    }

    if !saw_message_stop {
        return Err(ProviderError::msg(
            "Anthropic's stream ended before message_stop.",
        ));
    }

    let content = blocks
        .into_iter()
        .enumerate()
        .map(|(index, builder)| finish_block(index, builder))
        .collect::<Result<Vec<_>>>()?;

    Ok(StreamedMessage {
        content,
        stop_reason,
    })
}

fn set_block(blocks: &mut Vec<Option<BlockBuilder>>, index: usize, builder: BlockBuilder) {
    if blocks.len() <= index {
        blocks.resize_with(index + 1, || None);
    }
    blocks[index] = Some(builder);
}

fn finish_block(index: usize, builder: Option<BlockBuilder>) -> Result<ContentBlock> {
    match builder {
        Some(BlockBuilder::Text(text)) => Ok(ContentBlock::Text(text)),
        Some(BlockBuilder::ToolUse {
            id,
            name,
            partial_json,
        }) => {
            let input = if partial_json.trim().is_empty() {
                Value::Object(Default::default())
            } else {
                serde_json::from_str(&partial_json)?
            };
            Ok(ContentBlock::ToolUse { id, name, input })
        }
        None => Err(ProviderError::msg(format!(
            "content block {index} was never started"
        ))),
    }
}

fn index_of(data: &Value) -> Result<usize> {
    data.get("index")
        .and_then(Value::as_u64)
        .map(|i| i as usize)
        .ok_or_else(|| ProviderError::msg("event missing index"))
}

fn str_field(value: &Value, field: &str) -> Result<String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| ProviderError::msg(format!("event missing {field}")))
}
