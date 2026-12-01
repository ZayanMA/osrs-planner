//! Port of `backend/src/providers/claudeCode.ts`: runs the conversation through the user's own
//! Claude Code, which authenticates with whatever Claude account the host user is logged into.
//! This app never sees or stores those credentials.
//!
//! The TS code went through `@anthropic-ai/claude-agent-sdk`, which is a wrapper around the
//! `claude` CLI's stream-json mode (and bundled a 246 MB copy of it). Rust can't use the SDK, so
//! this drives the CLI the same way the SDK does: the same flags, and the same JSON lines on
//! stdin/stdout (recorded from Claude Code 2.1.310 for the tests).
//!
//! The tools are served the way the SDK's `createSdkMcpServer` serves them: as an "sdk" MCP
//! server named in the `initialize` control request, whose MCP messages the CLI sends back to us
//! as `mcp_message` control requests over the same stdin/stdout (see `mcp.rs`). That keeps the
//! tools running in-process with the [`ToolRunner`], like the TS code, without a local HTTP MCP
//! server, a port, or a bearer token to guard it: nothing but the child we started can call them.

mod locate;
mod mcp;
pub mod sessions;

pub use locate::{Located, MIN_VERSION, Version, locate, parse_version};

use super::{
    ChatEvent, ChatResult, ChatTurn, Emit, Provider, ProviderError, ProviderStatus, Result, Role,
};
use crate::tool_api::{ToolResult, ToolRunner, ToolStep};
use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use planner_core::config::Config;
use planner_core::settings::SettingsStore;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const MAX_TURNS: u32 = 25;

/// What the SDK sets as `CLAUDE_AGENT_SDK_CLIENT_APP`, so Claude Code can tell which app drives it.
const CLIENT_APP: &str = "osrs-planner/0.1.0";

/// The SDK keeps this much of the child's stderr for error messages (`MAX_STDERR_TAIL`).
const STDERR_TAIL_CHARS: usize = 2048;

/// Shown as plain text (not markdown) in the chat, so no backticks.
const NOT_LOGGED_IN: &str = "You're signed out of Claude Code on this computer. To sign back in, open a terminal, run claude, type /login and follow the steps. Then send your message again.";

fn transcript(history: &[ChatTurn]) -> String {
    let last = &history[history.len() - 1];
    if history.len() == 1 {
        return last.content.clone();
    }
    let earlier = history[..history.len() - 1]
        .iter()
        .map(|t| {
            let who = match t.role {
                Role::User => "Player",
                Role::Assistant => "You",
            };
            format!("{who}: {}", t.content)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    format!(
        "Conversation so far:\n\n{earlier}\n\nPlayer's new message:\n{}",
        last.content
    )
}

/// The child's environment. The .env may hold ANTHROPIC_API_KEY for the API provider. Claude
/// Code prefers an API key over the user's login, so strip it here to keep this mode on the
/// subscription.
///
/// The rest mirrors what the SDK's `query()` does to the environment it spawns Claude Code with:
/// `CLAUDE_CODE_ENTRYPOINT` defaults to `sdk-ts` (Claude Code keys its SDK-host behaviour off
/// it; `CLAUDE_AGENT_SDK_CLIENT_APP` is what names this app), and `NODE_OPTIONS`/`DEBUG` from
/// the parent aren't passed on.
pub fn subprocess_env() -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .filter(|(k, _)| {
            !matches!(
                k.as_str(),
                "ANTHROPIC_API_KEY" | "NODE_OPTIONS" | "DEBUG" | "CLAUDE_AGENT_SDK_CLIENT_APP"
            )
        })
        .collect();
    if !env.iter().any(|(k, _)| k == "CLAUDE_CODE_ENTRYPOINT") {
        env.push(("CLAUDE_CODE_ENTRYPOINT".into(), "sdk-ts".into()));
    }
    env.push(("CLAUDE_AGENT_SDK_CLIENT_APP".into(), CLIENT_APP.into()));
    env
}

/// The flags the SDK passes for the TS code's `query()` options, in the SDK's order and its
/// `--flag=value` form (`--tools=` with an empty value is `tools: []`: no built-in tools at
/// all). `settingSources: []` likewise becomes `--setting-sources=`, so no user, project or
/// local settings files are read. The system prompt and the tool server aren't flags: they go
/// in the `initialize` control request, as the SDK sends them.
fn cli_args(model: &str, session: Option<&str>, tool_names: &[String]) -> Vec<String> {
    let mut args: Vec<String> = [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.push(format!("--max-turns={MAX_TURNS}"));
    args.push(format!("--model={model}"));
    if let Some(session) = session {
        args.push(format!("--resume={session}"));
    }
    if !tool_names.is_empty() {
        let allowed: Vec<String> = tool_names
            .iter()
            .map(|n| format!("mcp__{}__{n}", mcp::SERVER_NAME))
            .collect();
        args.push(format!("--allowedTools={}", allowed.join(",")));
    }
    args.push("--tools=".into());
    args.push("--setting-sources=".into());
    args.push("--permission-mode=dontAsk".into());
    args.push("--include-partial-messages".into());
    args
}

/// Login failures get one clear message for the player: "Not logged in · Please run /login" when
/// there's no login, "Failed to authenticate: OAuth session expired ..." when it has run out.
fn rewrite_login_error(message: String) -> String {
    let lower = message.to_lowercase();
    if lower.contains("not logged in")
        || lower.contains("/login")
        || lower.contains("failed to authenticate")
    {
        NOT_LOGGED_IN.to_string()
    } else {
        message
    }
}

/// Emits events and remembers whether any were sent: a resume that fails before any output is
/// retried as a fresh session.
struct Emitter {
    emit: Emit,
    started: AtomicBool,
}

impl Emitter {
    fn new(emit: Emit) -> Self {
        Self {
            emit,
            started: AtomicBool::new(false),
        }
    }

    fn send(&self, event: ChatEvent) {
        self.started.store(true, Ordering::SeqCst);
        // A dropped receiver just means nobody's listening any more; the chat still finishes.
        let _ = self.emit.send(event);
    }

    fn started(&self) -> bool {
        self.started.load(Ordering::SeqCst)
    }
}

/// `claude --version`'s answer for one executable, kept until the file changes (an update
/// replaces it), so the providers list doesn't start a process on every request. Process-wide
/// rather than per provider, as the server builds a provider per request.
struct VersionCache {
    exe: PathBuf,
    modified: Option<SystemTime>,
    version: Version,
}

static VERSION_CACHE: Mutex<Option<VersionCache>> = Mutex::new(None);

pub struct ClaudeCodeProvider {
    /// Claude Code files its sessions under ~/.claude/projects by working directory. Running in
    /// a folder of our own keeps the planner's sessions apart from the user's real projects.
    session_dir: PathBuf,
    settings: Arc<SettingsStore>,
    /// `CLAUDE_CODE_PATH`.
    configured_path: Option<String>,
    settings_location: String,
}

/// Why Claude Code can't be used right now, already worded for the player.
struct NotReady(String);

impl ClaudeCodeProvider {
    pub fn new(config: &Config, settings: Arc<SettingsStore>) -> Self {
        Self {
            session_dir: config.data_dir.join("claude-code"),
            settings,
            configured_path: config.claude_code_path.clone(),
            settings_location: config.settings_location.clone(),
        }
    }

    pub fn session_dir(&self) -> &Path {
        &self.session_dir
    }

    fn current_model(&self) -> Result<String> {
        self.settings
            .get()
            .map(|s| s.claude_code_model)
            .map_err(|e| ProviderError::msg(e.to_string()))
    }

    /// Finds `claude` and checks its version, or says what to do about it.
    async fn executable(&self) -> std::result::Result<PathBuf, NotReady> {
        let install = "Install Claude Code (https://claude.com/claude-code: `curl -fsSL https://claude.ai/install.sh | bash` on macOS and Linux, `irm https://claude.ai/install.ps1 | iex` in PowerShell on Windows), run `claude` once and use /login";
        let exe = match locate(self.configured_path.as_deref()) {
            Located::Found(exe) => exe,
            Located::ConfiguredMissing(path) => {
                return Err(NotReady(format!(
                    "CLAUDE_CODE_PATH is set to {}, but there's no file there. Fix or clear it in {}.",
                    path.display(),
                    self.settings_location
                )));
            }
            Located::NotFound => {
                return Err(NotReady(format!(
                    "Claude Code isn't installed on this machine (no `claude` on PATH or in its usual install folders). {install}, then reload this page. If it's installed somewhere else, set CLAUDE_CODE_PATH in {}.",
                    self.settings_location
                )));
            }
        };
        match self.version_of(&exe).await {
            Ok(v) if v >= MIN_VERSION => Ok(exe),
            Ok(v) => Err(NotReady(format!(
                "Claude Code {v} at {} is too old: this app needs {MIN_VERSION} or newer. Run `claude update` in a terminal, then reload this page.",
                exe.display()
            ))),
            Err(e) => Err(NotReady(format!(
                "Couldn't check Claude Code's version (`{} --version`: {e}). Reinstall it, or set CLAUDE_CODE_PATH in {} to a working `claude`.",
                exe.display(),
                self.settings_location
            ))),
        }
    }

    async fn version_of(&self, exe: &Path) -> std::result::Result<Version, String> {
        let modified = std::fs::metadata(exe).and_then(|m| m.modified()).ok();
        if let Some(cached) = VERSION_CACHE.lock().expect("version cache").as_ref()
            && cached.exe == exe
            && cached.modified == modified
            && modified.is_some()
        {
            return Ok(cached.version);
        }
        let cwd = self
            .session_dir
            .is_dir()
            .then_some(self.session_dir.as_path());
        let version = locate::read_version(exe, &subprocess_env(), cwd).await?;
        // Only a good answer is kept: a failed check (a slow first start, say) is tried again.
        *VERSION_CACHE.lock().expect("version cache") = Some(VersionCache {
            exe: exe.to_path_buf(),
            modified,
            version,
        });
        Ok(version)
    }

    /// One reply: resuming a session sends only the new message, as the session already holds
    /// the rest.
    async fn run(
        &self,
        exe: &Path,
        history: &[ChatTurn],
        system_prompt: &str,
        tools: &dyn ToolRunner,
        emitter: &Emitter,
        session: Option<&str>,
    ) -> Result<ChatResult> {
        match self
            .run_inner(exe, history, system_prompt, tools, emitter, session)
            .await
        {
            Ok(result) => Ok(result),
            Err(err) => Err(ProviderError::Message(rewrite_login_error(err.to_string()))),
        }
    }

    async fn run_inner(
        &self,
        exe: &Path,
        history: &[ChatTurn],
        system_prompt: &str,
        tools: &dyn ToolRunner,
        emitter: &Emitter,
        session: Option<&str>,
    ) -> Result<ChatResult> {
        tokio::fs::create_dir_all(&self.session_dir)
            .await
            .map_err(|e| {
                ProviderError::msg(format!(
                    "Couldn't create {}: {e}",
                    self.session_dir.display()
                ))
            })?;
        let specs = tools.tool_specs();
        let tool_names: Vec<String> = specs.iter().map(|t| t.name.clone()).collect();
        let model = self.current_model()?;

        let mut child = locate::hide_console(&mut tokio::process::Command::new(exe))
            .args(cli_args(&model, session, &tool_names))
            .current_dir(&self.session_dir)
            .env_clear()
            .envs(subprocess_env())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                ProviderError::msg(format!(
                    "Failed to start Claude Code ({}): {e}",
                    exe.display()
                ))
            })?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");

        let stderr_tail = Arc::new(Mutex::new(String::new()));
        let stderr_task = {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!("[claude-code] stderr: {line}");
                    let mut tail = tail.lock().expect("stderr tail");
                    tail.push_str(&line);
                    tail.push('\n');
                    let excess = tail.chars().count().saturating_sub(STDERR_TAIL_CHARS);
                    if excess > 0 {
                        let cut = tail.char_indices().nth(excess).map_or(0, |(i, _)| i);
                        tail.drain(..cut);
                    }
                }
            })
        };

        // What `query()` writes first: the initialize request with our system prompt and tool
        // server, then the prompt as a user message (without waiting for initialize's answer).
        let prompt = match session {
            Some(_) => history[history.len() - 1].content.clone(),
            None => transcript(history),
        };
        let init_id = request_id();
        let initialize = json!({
            "type": "control_request",
            "request_id": init_id,
            "request": {
                "subtype": "initialize",
                "sdkMcpServers": [mcp::SERVER_NAME],
                "systemPrompt": [system_prompt],
            },
        });
        let user = json!({
            "type": "user",
            "session_id": "",
            "message": { "role": "user", "content": [{ "type": "text", "text": prompt }] },
            "parent_tool_use_id": null,
        });
        // A failed write means the child already exited; reading stdout below reports why.
        let _ = write_line(&mut stdin, &initialize).await;
        let _ = write_line(&mut stdin, &user).await;

        let mut steps: Vec<ToolStep> = Vec::new();
        let mut turns = 0usize;
        let mut lines = BufReader::new(stdout).lines();
        type ToolCall<'a> = Pin<Box<dyn Future<Output = (String, Value, ToolResult)> + Send + 'a>>;
        let mut calls: FuturesUnordered<ToolCall<'_>> = FuturesUnordered::new();

        let mut auth_failed = false;
        let outcome: Result<ChatResult> = loop {
            let line = tokio::select! {
                line = lines.next_line() => line,
                Some((request_id, id, result)) = calls.next(), if !calls.is_empty() => {
                    steps.push(result.step.clone());
                    let response = mcp_control_response(&request_id, mcp::tool_call_result(id, &result));
                    let _ = write_line(&mut stdin, &response).await;
                    continue;
                }
            };
            let line = match line {
                Ok(Some(line)) => line,
                Ok(None) => {
                    break Err(self
                        .no_result_error(&mut child, &stderr_tail, stderr_task)
                        .await);
                }
                Err(e) => {
                    break Err(ProviderError::msg(format!(
                        "Couldn't read Claude Code's output: {e}"
                    )));
                }
            };
            if line.trim().is_empty() {
                continue;
            }
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                tracing::debug!("[claude-code] non-JSON stdout: {line}");
                continue;
            };
            match message.get("type").and_then(Value::as_str) {
                Some("control_request") => {
                    let request_id = message
                        .get("request_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let request = message.get("request").cloned().unwrap_or(Value::Null);
                    let subtype = request.get("subtype").and_then(Value::as_str).unwrap_or("");
                    let server = request.get("server_name").and_then(Value::as_str);
                    if subtype != "mcp_message" {
                        let response = control_error(
                            &request_id,
                            &format!("Unsupported control request subtype: {subtype}"),
                        );
                        let _ = write_line(&mut stdin, &response).await;
                        continue;
                    }
                    if server != Some(mcp::SERVER_NAME) {
                        let response = control_error(
                            &request_id,
                            &format!("SDK MCP server not found: {}", server.unwrap_or("")),
                        );
                        let _ = write_line(&mut stdin, &response).await;
                        continue;
                    }
                    let mcp_message = request.get("message").cloned().unwrap_or(Value::Null);
                    match mcp::handle(&mcp_message, &specs) {
                        mcp::Handled::Reply(reply) => {
                            let _ =
                                write_line(&mut stdin, &mcp_control_response(&request_id, reply))
                                    .await;
                        }
                        mcp::Handled::CallTool { id, name, args } => {
                            calls.push(Box::pin(async move {
                                let result =
                                    run_tool_and_emit_via(tools, emitter, &name, args).await;
                                (request_id, id, result)
                            }));
                        }
                    }
                }
                Some("control_response") => {
                    // Only the initialize request is ours to hear back about; a failed one
                    // means the session can't start.
                    let response = message.get("response");
                    let is_init = response
                        .and_then(|r| r.get("request_id"))
                        .and_then(Value::as_str)
                        == Some(init_id.as_str());
                    if is_init
                        && response
                            .and_then(|r| r.get("subtype"))
                            .and_then(Value::as_str)
                            == Some("error")
                    {
                        let error = response
                            .and_then(|r| r.get("error"))
                            .and_then(Value::as_str)
                            .unwrap_or("initialize failed");
                        break Err(ProviderError::msg(error));
                    }
                }
                Some("stream_event") => {
                    let event = message.get("event");
                    let event_type = event.and_then(|e| e.get("type")).and_then(Value::as_str);
                    if event_type == Some("message_start") {
                        let first = turns == 0;
                        turns += 1;
                        if !first {
                            emitter.send(ChatEvent::Turn);
                        }
                    }
                    if event_type == Some("content_block_delta")
                        && event
                            .and_then(|e| e.pointer("/delta/type"))
                            .and_then(Value::as_str)
                            == Some("text_delta")
                    {
                        let text = event
                            .and_then(|e| e.pointer("/delta/text"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        emitter.send(ChatEvent::Text {
                            delta: text.to_string(),
                        });
                    }
                }
                // Claude Code flags a login failure on the synthetic message it sends before the
                // error result, whatever the result's wording.
                Some("assistant")
                    if message.get("error").and_then(Value::as_str)
                        == Some("authentication_failed") =>
                {
                    auth_failed = true;
                }
                Some("result") if auth_failed => {
                    break Err(ProviderError::msg(NOT_LOGGED_IN));
                }
                Some("result") => break read_result(&message, std::mem::take(&mut steps)),
                // `system`, `assistant`, `user`, `keep_alive`, `control_cancel_request`, ...
                _ => {}
            }
        };

        // Done with this process either way. Closing stdin ends a stream-json session; give it a
        // moment to finish writing the session file in the background, then make sure it's gone.
        drop(calls);
        drop(stdin);
        tokio::spawn(async move {
            if tokio::time::timeout(Duration::from_secs(10), child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
            }
        });
        outcome
    }

    /// stdout ended without a result: the SDK's process-exit error if it failed, otherwise the
    /// TS code's "returned no result".
    async fn no_result_error(
        &self,
        child: &mut tokio::process::Child,
        stderr_tail: &Mutex<String>,
        stderr_task: tokio::task::JoinHandle<()>,
    ) -> ProviderError {
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), stderr_task).await;
        match status {
            Ok(Ok(status)) if !status.success() => {
                let tail = stderr_tail.lock().expect("stderr tail").trim().to_string();
                let code = status
                    .code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| status.to_string());
                let stderr = if tail.is_empty() {
                    String::new()
                } else {
                    format!(". stderr: {tail}")
                };
                ProviderError::msg(format!(
                    "Claude Code process exited with code {code}{stderr}"
                ))
            }
            _ => ProviderError::msg("Claude Code returned no result."),
        }
    }
}

/// The result message: `subtype != "success"` stops the reply; auth and API failures arrive as
/// a "success" result flagged `is_error`, with the message as the result text.
fn read_result(message: &Value, steps: Vec<ToolStep>) -> Result<ChatResult> {
    let subtype = message.get("subtype").and_then(Value::as_str).unwrap_or("");
    if subtype != "success" {
        return Err(ProviderError::msg(format!(
            "Claude Code stopped: {subtype}"
        )));
    }
    let text = message
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if message.get("is_error").and_then(Value::as_bool) == Some(true) {
        return Err(ProviderError::Message(text));
    }
    Ok(ChatResult {
        reply: text,
        steps,
        session: message
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// `run_tool_and_emit`, but through `emitter`, so a step also counts as output for the resume
/// fallback.
async fn run_tool_and_emit_via(
    tools: &dyn ToolRunner,
    emitter: &Emitter,
    name: &str,
    args: Value,
) -> ToolResult {
    let result = tools.run(name, args).await;
    emitter.send(ChatEvent::Step {
        step: result.step.clone(),
    });
    result
}

fn mcp_control_response(request_id: &str, mcp_response: Value) -> Value {
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": { "mcp_response": mcp_response },
        },
    })
}

fn control_error(request_id: &str, error: &str) -> Value {
    json!({
        "type": "control_response",
        "response": { "subtype": "error", "request_id": request_id, "error": error },
    })
}

async fn write_line(stdin: &mut tokio::process::ChildStdin, value: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_string(value).expect("json");
    line.push('\n');
    stdin.write_all(line.as_bytes()).await?;
    stdin.flush().await
}

/// A request id unique within this process, like the SDK's random ones.
fn request_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("req_{n}_{nanos:x}")
}

#[async_trait]
impl Provider for ClaudeCodeProvider {
    fn id(&self) -> &'static str {
        "claude-code"
    }

    fn label(&self) -> &'static str {
        "Claude Code (your Claude login)"
    }

    async fn status(&self) -> ProviderStatus {
        if let Err(NotReady(detail)) = self.executable().await {
            return ProviderStatus {
                ready: false,
                detail,
            };
        }
        match self.current_model() {
            Ok(model) => ProviderStatus {
                ready: true,
                detail: format!(
                    "Uses the Claude account you're logged into with Claude Code on this machine, model {model}."
                ),
            },
            Err(e) => ProviderStatus {
                ready: false,
                detail: e.to_string(),
            },
        }
    }

    async fn chat(
        &self,
        history: &[ChatTurn],
        system_prompt: &str,
        tools: &dyn ToolRunner,
        emit: Emit,
        session: Option<&str>,
    ) -> Result<ChatResult> {
        let exe = self
            .executable()
            .await
            .map_err(|NotReady(detail)| ProviderError::Message(detail))?;
        if let Some(session) = session {
            let emitter = Emitter::new(emit.clone());
            match self
                .run(&exe, history, system_prompt, tools, &emitter, Some(session))
                .await
            {
                Ok(result) => return Ok(result),
                // Failing before any output means the session couldn't be loaded (cleaned up,
                // say): start a fresh one from the transcript. Later failures are real and go to
                // the user.
                Err(err) if emitter.started() => return Err(err),
                Err(err) => {
                    tracing::warn!("[claude-code] couldn't resume session {session}: {err}");
                }
            }
        }
        let emitter = Emitter::new(emit);
        self.run(&exe, history, system_prompt, tools, &emitter, None)
            .await
    }

    async fn forget_session(&self, session: &str) -> Result<()> {
        // Already gone is fine (the TS code ignores every deleteSession error).
        if let Some(config_dir) = sessions::config_dir() {
            let _ = sessions::delete_session(&config_dir, &self.session_dir, session);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(role: Role, content: &str) -> ChatTurn {
        ChatTurn {
            role,
            content: content.into(),
        }
    }

    #[test]
    fn transcript_of_one_message_is_just_that_message() {
        assert_eq!(transcript(&[turn(Role::User, "hi")]), "hi");
    }

    #[test]
    fn transcript_labels_earlier_turns() {
        let history = [
            turn(Role::User, "a"),
            turn(Role::Assistant, "b"),
            turn(Role::User, "c"),
        ];
        assert_eq!(
            transcript(&history),
            "Conversation so far:\n\nPlayer: a\n\nYou: b\n\nPlayer's new message:\nc"
        );
    }

    #[test]
    fn flags_match_the_sdk() {
        let args = cli_args("claude-sonnet-5-5", Some("abc"), &["a".into(), "b".into()]);
        assert_eq!(
            args,
            [
                "--output-format",
                "stream-json",
                "--verbose",
                "--input-format",
                "stream-json",
                "--max-turns=25",
                "--model=claude-sonnet-5-5",
                "--resume=abc",
                "--allowedTools=mcp__osrs__a,mcp__osrs__b",
                "--tools=",
                "--setting-sources=",
                "--permission-mode=dontAsk",
                "--include-partial-messages",
            ]
        );
        let fresh = cli_args("m", None, &[]);
        assert!(!fresh.iter().any(|a| a.starts_with("--resume")));
        assert!(!fresh.iter().any(|a| a.starts_with("--allowedTools")));
    }

    #[test]
    fn login_errors_get_the_friendly_message() {
        assert_eq!(
            rewrite_login_error("Not logged in · Please run /login".into()),
            NOT_LOGGED_IN
        );
        assert_eq!(rewrite_login_error("NOT LOGGED IN".into()), NOT_LOGGED_IN);
        assert_eq!(
            rewrite_login_error(
                "Failed to authenticate: OAuth session expired and could not be refreshed".into()
            ),
            NOT_LOGGED_IN
        );
        assert_eq!(rewrite_login_error("rate limited".into()), "rate limited");
    }

    #[test]
    fn result_handling() {
        let ok = json!({"type":"result","subtype":"success","is_error":false,"result":"Done.","session_id":"s1"});
        let r = read_result(&ok, vec![]).unwrap();
        assert_eq!(r.reply, "Done.");
        assert_eq!(r.session.as_deref(), Some("s1"));
        let stopped = json!({"type":"result","subtype":"error_max_turns","is_error":true});
        assert_eq!(
            read_result(&stopped, vec![]).unwrap_err().to_string(),
            "Claude Code stopped: error_max_turns"
        );
        let api =
            json!({"type":"result","subtype":"success","is_error":true,"result":"API Error: 529"});
        assert_eq!(
            read_result(&api, vec![]).unwrap_err().to_string(),
            "API Error: 529"
        );
    }

    #[test]
    fn child_env_drops_the_api_key_and_names_the_app() {
        let env = subprocess_env();
        assert!(!env.iter().any(|(k, _)| k == "ANTHROPIC_API_KEY"));
        assert_eq!(
            env.iter()
                .filter(|(k, _)| k == "CLAUDE_AGENT_SDK_CLIENT_APP")
                .map(|(_, v)| v.as_str())
                .collect::<Vec<_>>(),
            [CLIENT_APP]
        );
    }
}
