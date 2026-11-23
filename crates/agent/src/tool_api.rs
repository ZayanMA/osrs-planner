//! Seam for the tool registry (issue #86), which will add the real tool definitions and
//! `runTool` port to this crate later. Providers depend only on these shapes — not on a concrete
//! registry — so the Anthropic and Ollama providers (issue #89) can be built and tested before
//! #86 lands; whoever implements the registry only needs to satisfy [`ToolRunner`].
//!
//! Mirrors `backend/src/tools.ts`'s `PlannerTool`, `ToolStep`, `Source` and `runTool` in their
//! JSON wire form (what a provider sends the model and what the UI's `step` events carry).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// A page cited by a tool's result (`tools.ts`'s `Source`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Source {
    pub title: String,
    pub url: String,
}

/// A plan a tool call saved or changed, for the UI to link to (`tools.ts`'s `ToolStep.plan`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StepPlan {
    pub id: String,
    pub title: String,
}

/// What a tool call did, in a form the UI can show the player (`tools.ts`'s `ToolStep`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ToolStep {
    pub name: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub sources: Vec<Source>,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<StepPlan>,
}

/// One tool offered to a model, adapted from a `PlannerTool` (`tools.ts`) for a provider's own
/// tool format: the Anthropic Messages API's `input_schema`, Ollama's `parameters`, or (later)
/// the Agent SDK's MCP tool shape. The registry builds these from `activeTools()`'s zod schemas
/// (`z.toJSONSchema(t.schema)`); this crate only needs the resulting JSON shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    /// Mirrors `!t.writes`: `claudeCode.ts` sets the MCP tool's `readOnlyHint` annotation from
    /// this; the Anthropic and Ollama tool formats don't have an equivalent field, so #89's
    /// providers don't use it, but it's part of the shape the registry needs to produce for
    /// #90's Claude Code provider.
    pub read_only: bool,
}

/// What running a tool returned, in the JSON form a provider sends back to the model
/// (`tools.ts`'s `runTool`: `{ ok, output, step }`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolResult {
    /// Sent back to the model as the tool result content.
    pub output: String,
    pub ok: bool,
    pub step: ToolStep,
}

/// Runs tools by name, and lists the ones to offer right now. The registry (#86) implements
/// this over `activeTools()`/`runTool()`; the `ToolContext` (`tools.ts`: `username`, `chatId`,
/// `freeToPlay`) that `runTool` takes there is bound into whatever implements this trait when
/// it's built for a chat, not threaded through `run` here — providers never see it directly.
#[async_trait]
pub trait ToolRunner: Send + Sync {
    /// The tools to offer right now (`tools.ts`'s `activeTools()`, adapted to [`ToolSpec`]).
    fn tool_specs(&self) -> Vec<ToolSpec>;

    /// Runs one tool call (`tools.ts`'s `runTool`), already parsed into a JSON `args` value.
    async fn run(&self, name: &str, args: serde_json::Value) -> ToolResult;
}

/// A [`ToolRunner`] with no tools: `tool_specs()` returns `[]` and `run` always fails, the way
/// `tools.ts`'s `execute()` does for a name `activeTools()` doesn't contain. Useful for tests of
/// the provider plumbing that don't exercise tool calls, and as a stand-in until #86 lands.
pub struct NoTools;

#[async_trait]
impl ToolRunner for NoTools {
    fn tool_specs(&self) -> Vec<ToolSpec> {
        Vec::new()
    }

    async fn run(&self, name: &str, _args: serde_json::Value) -> ToolResult {
        let message = format!("Unknown tool: {name}");
        ToolResult {
            output: message.clone(),
            ok: false,
            step: ToolStep {
                name: name.to_string(),
                label: name.to_string(),
                detail: Some(message),
                sources: Vec::new(),
                ok: false,
                plan: None,
            },
        }
    }
}
