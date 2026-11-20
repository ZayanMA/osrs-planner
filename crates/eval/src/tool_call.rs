//! One tool call as the eval sees it (`tools.ts`'s `ToolCall`/`onToolCall`), and a
//! [`ToolRunner`] wrapper that records every call made through it while answering one question
//! — the Rust equivalent of `tools.ts`'s `onToolCall` listener, which the TS eval subscribes to
//! for the run of `provider.chat()` it's checking.
//!
//! Unlike the TS listener (a module-level `Set` any code can subscribe to), this wraps the
//! specific [`ToolRunner`] passed to `provider.chat()` for one question, so calls from an
//! earlier `before` message (sent through the *unwrapped* tools) are never recorded, matching
//! `runOnce`'s "their tool calls aren't counted" comment without needing to start/stop a global
//! subscription around each call.

use async_trait::async_trait;
use planner_agent::tool_api::{ToolResult, ToolRunner, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;

/// `tools.ts`'s `ToolCall`: what a tool call did and returned, trimmed to what the model (and,
/// after [`crate::judge::trim_for_judge`], the judge) saw.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub name: String,
    pub input: Value,
    /// Length of what the model was sent back, in UTF-16 code units — `output.length` in JS.
    pub output_chars: usize,
    /// What the model was sent back.
    pub output: String,
    pub ok: bool,
}

/// `String.prototype.length`: the number of UTF-16 code units, not bytes or Unicode scalars.
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Wraps a [`ToolRunner`] and records every call made through it, in order.
pub struct RecordingTools<'a> {
    inner: &'a dyn ToolRunner,
    calls: Mutex<Vec<ToolCall>>,
}

impl<'a> RecordingTools<'a> {
    pub fn new(inner: &'a dyn ToolRunner) -> Self {
        RecordingTools {
            inner,
            calls: Mutex::new(Vec::new()),
        }
    }

    /// The calls recorded so far, in order.
    pub fn calls(&self) -> Vec<ToolCall> {
        self.calls.lock().expect("recording tools lock").clone()
    }
}

#[async_trait]
impl ToolRunner for RecordingTools<'_> {
    fn tool_specs(&self) -> Vec<ToolSpec> {
        self.inner.tool_specs()
    }

    async fn run(&self, name: &str, args: Value) -> ToolResult {
        let result = self.inner.run(name, args.clone()).await;
        self.calls
            .lock()
            .expect("recording tools lock")
            .push(ToolCall {
                name: name.to_string(),
                input: args,
                output_chars: utf16_len(&result.output),
                output: result.output.clone(),
                ok: result.ok,
            });
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use planner_agent::tool_api::{NoTools, ToolRunner};

    #[tokio::test]
    async fn records_name_input_output_and_ok() {
        let inner = NoTools;
        let recording = RecordingTools::new(&inner);
        let _ = recording
            .run("not_a_tool", serde_json::json!({"a": 1}))
            .await;
        let calls = recording.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "not_a_tool");
        assert_eq!(calls[0].input, serde_json::json!({"a": 1}));
        assert!(!calls[0].ok);
        assert_eq!(calls[0].output_chars, utf16_len(&calls[0].output));
    }
}
