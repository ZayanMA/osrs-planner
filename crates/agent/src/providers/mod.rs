//! Port of `backend/src/providers/types.ts`: the `Provider` interface every chat backend
//! implements, and the events it emits while answering.

pub mod anthropic;
pub mod claude_code;
pub mod ollama;

use crate::tool_api::{ToolResult, ToolRunner, ToolStep};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// One message in the chat history sent to a provider (`types.ts`'s `ChatTurn`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatTurn {
    pub role: Role,
    pub content: String,
}

/// What a full reply cost (`types.ts`'s `ChatResult`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatResult {
    pub reply: String,
    /// Every tool call made while answering, in order.
    pub steps: Vec<ToolStep>,
    /// The provider's own session for this chat, if it keeps one; passed back as `session` on
    /// the next call to [`Provider::chat`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

/// Progress reported while a reply is being written, for the UI to show live (`types.ts`'s
/// `ChatEvent`). Serializes exactly as the TS union does: `{"type":"step","step":{...}}`,
/// `{"type":"text","delta":"..."}`, `{"type":"turn"}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ChatEvent {
    Step {
        step: ToolStep,
    },
    Text {
        delta: String,
    },
    /// The model started a new turn; text sent so far was interim and is replaced.
    Turn,
}

/// `types.ts`'s `Emit`: a callback for progress events. A provider may emit from several
/// concurrently-running tool calls at once (the Anthropic provider runs parallel tool uses with
/// `Promise.all` in the TS code), so this is a channel sender rather than a plain closure —
/// `UnboundedSender` is `Clone` and safe to hand to concurrent tasks.
pub type Emit = tokio::sync::mpsc::UnboundedSender<ChatEvent>;

/// Cheap config/reachability check so the UI can grey out providers that can't work right now
/// (`types.ts`'s `Provider.status()` return type).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderStatus {
    pub ready: bool,
    pub detail: String,
}

/// Failures a provider's `chat`/`forget_session` can throw. The TS code just threw plain
/// `Error`s with a message (sometimes checked by a regex, e.g. claudeCode.ts's "not logged in"
/// check) and let the caller's try/catch turn them into a chat error shown to the player; this
/// mirrors that with a single message-carrying variant per call site, plus a couple of typed
/// ones so callers (e.g. an SSE route reporting a retry) can tell them apart without parsing text.
#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("{0}")]
    Message(String),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
}

impl ProviderError {
    pub fn msg(message: impl std::fmt::Display) -> Self {
        ProviderError::Message(message.to_string())
    }
}

pub type Result<T> = std::result::Result<T, ProviderError>;

/// Port of `types.ts`'s `Provider` interface.
///
/// The TS `chat(history, context, emit, session?)` took a `ToolContext` (`username`, `chatId`,
/// `freeToPlay`) and built the system prompt from it with `systemPrompt(context)`
/// (`prompt.ts`, ported in #86). Since `prompt.ts` isn't ported yet, this takes the already-built
/// system prompt as a plain `&str` instead of a context struct — whoever calls a provider builds
/// it first. The `ToolContext` that `tools.ts`'s `runTool` needs is likewise not threaded through
/// here: it's bound into the [`ToolRunner`] the caller passes in (see `tool_api.rs`).
#[async_trait]
pub trait Provider: Send + Sync {
    /// `types.ts`'s `Provider.id`/`label` (the config's `ProviderId` and its UI label).
    fn id(&self) -> &'static str;
    fn label(&self) -> &'static str;

    async fn status(&self) -> ProviderStatus;

    /// `session` is what this provider returned last time, when every earlier message in
    /// `history` went through it; a provider that keeps one can then send just the new message.
    async fn chat(
        &self,
        history: &[ChatTurn],
        system_prompt: &str,
        tools: &dyn ToolRunner,
        emit: Emit,
        session: Option<&str>,
    ) -> Result<ChatResult>;

    /// Deletes a session `chat()` returned, once its chat is deleted or it has been replaced.
    /// Most providers don't keep one; the default matches `types.ts`'s optional `forgetSession`.
    async fn forget_session(&self, _session: &str) -> Result<()> {
        Ok(())
    }
}

/// Runs one tool call and emits its step event, returning the result for the caller to fold
/// into its own provider-specific message history and `steps` list. Doesn't append to `steps`
/// itself: the Anthropic provider runs several of these concurrently (`Promise.all` in the TS
/// code) via `futures_util::future::join_all`, which can't hand out more than one `&mut Vec` at
/// once, so callers collect the results first and push afterwards.
pub(crate) async fn run_tool_and_emit(
    tools: &dyn ToolRunner,
    emit: &Emit,
    name: &str,
    args: serde_json::Value,
) -> ToolResult {
    let result = tools.run(name, args).await;
    // A dropped receiver (the SSE stream already closed) just means nobody's listening anymore;
    // the chat still needs to finish so its result can be saved.
    let _ = emit.send(ChatEvent::Step {
        step: result.step.clone(),
    });
    result
}

pub(crate) fn role_str(role: &Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}
