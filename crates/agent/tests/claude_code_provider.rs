//! Tests the Claude Code provider against a fake `claude`: this same test binary, which acts as
//! the CLI when the provider starts it (it sees the `CLAUDE_AGENT_SDK_CLIENT_APP` the provider
//! sets). The fake speaks the stream-json control protocol as recorded from Claude Code 2.1.310
//! (the handshake, the "No conversation found" resume failure and the "Not logged in" result
//! are copied from real runs, trimmed to the fields that matter), and follows a script read from
//! `fake-claude.json` in its working directory, which is the provider's session folder.
//!
//! It has its own `main` (`harness = false`) so the binary can be the fake; tests run in order.
//!
//! `PLANNER_REAL_CLAUDE_TEST=1` instead runs just one chat through the real `claude` on this
//! machine (spending the logged-in user's Claude usage on a one-word reply with
//! claude-haiku-5-5). It's off by default and never runs in CI.

use async_trait::async_trait;
use planner_agent::providers::claude_code::ClaudeCodeProvider;
use planner_agent::providers::{ChatEvent, ChatResult, ChatTurn, Provider, Role};
use planner_agent::tool_api::{ToolResult, ToolRunner, ToolSpec, ToolStep};
use planner_core::config::{Config, ExternalApis};
use planner_core::settings::{Settings, SettingsStore};
use serde_json::{Value, json};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

const CLIENT_APP: &str = "osrs-planner/0.1.0";
const SCRIPT_FILE: &str = "fake-claude.json";
const NOT_LOGGED_IN: &str = "You're signed out of Claude Code on this computer. To sign back in, open a terminal, run claude, type /login and follow the steps. Then send your message again.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if std::env::var("CLAUDE_AGENT_SDK_CLIENT_APP").as_deref() == Ok(CLIENT_APP)
        && args
            .iter()
            .any(|a| a == "--version" || a == "--output-format")
    {
        fake::main(args);
        return;
    }

    let real = std::env::var("PLANNER_REAL_CLAUDE_TEST").as_deref() == Ok("1");
    let config_dir = tempfile::tempdir().unwrap();
    // SAFETY: nothing else is running yet (no runtime, no threads).
    unsafe {
        // Must never reach the child: Claude Code would use it over the user's login.
        std::env::set_var("ANTHROPIC_API_KEY", "sk-ant-test-must-not-leak");
        // Where `forget_session` looks for Claude Code's session files. Not for the real run,
        // whose `claude` needs the user's own config folder to find their login.
        if !real {
            std::env::set_var("CLAUDE_CONFIG_DIR", config_dir.path());
        }
    }

    type Test = fn() -> Pin<Box<dyn Future<Output = ()>>>;
    let real_tests: Vec<(&str, Test)> =
        vec![("real_cli_end_to_end", || Box::pin(real_cli_end_to_end()))];
    let fake_tests: Vec<(&str, Test)> = vec![
        ("status_ready", || Box::pin(status_ready())),
        ("status_too_old", || Box::pin(status_too_old())),
        ("status_and_chat_when_missing", || {
            Box::pin(status_and_chat_when_missing())
        }),
        ("streams_text", || Box::pin(streams_text())),
        ("tool_call_round_trip", || Box::pin(tool_call_round_trip())),
        ("multi_turn_sends_transcript", || {
            Box::pin(multi_turn_sends_transcript())
        }),
        ("resume_sends_only_last_message", || {
            Box::pin(resume_sends_only_last_message())
        }),
        ("resume_failure_falls_back_to_fresh_session", || {
            Box::pin(resume_failure_falls_back_to_fresh_session())
        }),
        ("failure_after_output_is_not_retried", || {
            Box::pin(failure_after_output_is_not_retried())
        }),
        ("not_logged_in_error", || Box::pin(not_logged_in_error())),
        ("expired_login_error", || Box::pin(expired_login_error())),
        ("authentication_failed_error", || {
            Box::pin(authentication_failed_error())
        }),
        ("is_error_result", || Box::pin(is_error_result())),
        ("non_success_subtype", || Box::pin(non_success_subtype())),
        ("forget_session_deletes_files", || {
            Box::pin(forget_session_deletes_files())
        }),
    ];
    let tests = if real { real_tests } else { fake_tests };

    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut failed = Vec::new();
    println!("\nrunning {} tests", tests.len());
    for (name, test) in tests {
        let outcome =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rt.block_on(test())));
        match outcome {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                println!("test {name} ... FAILED");
                failed.push(name);
            }
        }
    }
    drop(config_dir);
    if failed.is_empty() {
        println!("\ntest result: ok.");
    } else {
        println!("\ntest result: FAILED. failures: {failed:?}");
        std::process::exit(101);
    }
}

// ---------------------------------------------------------------------------------------------
// Test setup

struct Env {
    _dir: tempfile::TempDir,
    data_dir: PathBuf,
    provider: ClaudeCodeProvider,
}

impl Env {
    fn session_dir(&self) -> PathBuf {
        self.data_dir.join("claude-code")
    }

    /// Writes the fake's script: one entry per time the provider starts it.
    fn script(&self, version: &str, runs: Value) {
        std::fs::create_dir_all(self.session_dir()).unwrap();
        std::fs::write(
            self.session_dir().join(SCRIPT_FILE),
            serde_json::to_string(&json!({ "version": version, "runs": runs })).unwrap(),
        )
        .unwrap();
    }

    /// What the fake recorded for its `n`th start (from 0): `args`, `env`, `cwd`, `stdin`
    /// lines and `replies` (each MCP request it sent and the JSON-RPC response it got back).
    fn log(&self, n: usize) -> Value {
        let text =
            std::fs::read_to_string(self.session_dir().join(format!("fake-claude-log-{n}.json")))
                .unwrap_or_else(|_| panic!("the fake wasn't started a {}th time", n + 1));
        serde_json::from_str(&text).unwrap()
    }

    fn starts(&self) -> usize {
        (0..)
            .take_while(|n| {
                self.session_dir()
                    .join(format!("fake-claude-log-{n}.json"))
                    .exists()
            })
            .count()
    }
}

fn config(data_dir: &Path, claude: &Path) -> Config {
    Config {
        settings_location: ".env".into(),
        host: "127.0.0.1".into(),
        port: 4100,
        data_dir: data_dir.to_path_buf(),
        runelite_dir: data_dir.to_path_buf(),
        user_agent: "test-agent".into(),
        default_provider: "claude-code".into(),
        claude_code_model: "claude-sonnet-5-5".into(),
        claude_code_path: Some(claude.to_string_lossy().into_owned()),
        anthropic_api_key: None,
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

fn setup_with(claude: PathBuf) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let settings = Arc::new(SettingsStore::with_defaults(
        &data_dir,
        Settings {
            claude_code_model: "claude-haiku-5-5".into(),
            anthropic_model: "claude-sonnet-5-5".into(),
            free_to_play: false,
        },
    ));
    let provider = ClaudeCodeProvider::new(&config(&data_dir, &claude), settings);
    Env {
        _dir: dir,
        data_dir,
        provider,
    }
}

fn setup() -> Env {
    setup_with(std::env::current_exe().unwrap())
}

fn user(content: &str) -> ChatTurn {
    ChatTurn {
        role: Role::User,
        content: content.into(),
    }
}

fn assistant(content: &str) -> ChatTurn {
    ChatTurn {
        role: Role::Assistant,
        content: content.into(),
    }
}

/// Two tools, one that only reads and one that writes, to check `readOnlyHint`.
struct TestTools;

#[async_trait]
impl ToolRunner for TestTools {
    fn tool_specs(&self) -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "ping".into(),
                description: "Returns pong.".into(),
                input_schema: json!({"type":"object","properties":{"note":{"type":"string"}}}),
                read_only: true,
            },
            ToolSpec {
                name: "save_note".into(),
                description: "Saves a note.".into(),
                input_schema: json!({"type":"object","properties":{}}),
                read_only: false,
            },
        ]
    }

    async fn run(&self, name: &str, args: Value) -> ToolResult {
        ToolResult {
            output: format!("pong {args}"),
            ok: true,
            step: ToolStep {
                name: name.into(),
                label: "Pinged".into(),
                detail: None,
                sources: vec![],
                ok: true,
                plan: None,
            },
        }
    }
}

async fn chat(
    env: &Env,
    history: &[ChatTurn],
    session: Option<&str>,
) -> (planner_agent::providers::Result<ChatResult>, Vec<ChatEvent>) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let result = env
        .provider
        .chat(history, "You are the planner.", &TestTools, tx, session)
        .await;
    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    (result, events)
}

fn stdin_of_type(log: &Value, kind: &str) -> Vec<Value> {
    log["stdin"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["type"] == kind)
        .cloned()
        .collect()
}

fn user_prompt(log: &Value) -> String {
    let users = stdin_of_type(log, "user");
    assert_eq!(users.len(), 1, "one user message per run");
    users[0]["message"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string()
}

fn args(log: &Value) -> Vec<String> {
    serde_json::from_value(log["args"].clone()).unwrap()
}

fn text_of(events: &[ChatEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            ChatEvent::Text { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Tests

async fn status_ready() {
    let env = setup();
    env.script("2.1.310", json!([]));
    let status = env.provider.status().await;
    assert!(status.ready, "{}", status.detail);
    assert_eq!(
        status.detail,
        "Uses the Claude account you're logged into with Claude Code on this machine, model claude-haiku-5-5."
    );
}

async fn status_too_old() {
    // A copy, so the version cached for the test binary's own path doesn't answer for it.
    let tmp = tempfile::tempdir().unwrap();
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    let copy = tmp.path().join(name);
    std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
    let env = setup_with(copy);
    env.script("2.0.14", json!([]));
    let status = env.provider.status().await;
    assert!(!status.ready);
    assert!(
        status.detail.contains("Claude Code 2.0.14"),
        "{}",
        status.detail
    );
    assert!(
        status.detail.contains("2.1.281 or newer"),
        "{}",
        status.detail
    );
    assert!(status.detail.contains("claude update"), "{}", status.detail);
}

async fn status_and_chat_when_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let env = setup_with(tmp.path().join("no-claude"));
    let status = env.provider.status().await;
    assert!(!status.ready);
    assert!(
        status.detail.contains("CLAUDE_CODE_PATH is set to"),
        "{}",
        status.detail
    );
    let (result, _) = chat(&env, &[user("hi")], None).await;
    assert_eq!(result.unwrap_err().to_string(), status.detail);
}

async fn streams_text() {
    let env = setup();
    env.script(
        "2.1.310",
        json!([[
            "handshake",
            { "text_turn": ["Varrock ", "is east."] },
            { "result": { "result": "Varrock is east.", "session_id": "0f3e4a52-50f1-4bd8-9a3f-6a1c2b9e8d70" } },
            "wait_eof"
        ]]),
    );
    let (result, events) = chat(&env, &[user("Where's Varrock?")], None).await;
    let result = result.unwrap();
    assert_eq!(result.reply, "Varrock is east.");
    assert_eq!(
        result.session.as_deref(),
        Some("0f3e4a52-50f1-4bd8-9a3f-6a1c2b9e8d70")
    );
    assert!(result.steps.is_empty());
    assert_eq!(
        events,
        vec![
            ChatEvent::Text {
                delta: "Varrock ".into()
            },
            ChatEvent::Text {
                delta: "is east.".into()
            },
        ]
    );

    let log = env.log(0);
    assert_eq!(
        args(&log),
        [
            "--output-format",
            "stream-json",
            "--verbose",
            "--input-format",
            "stream-json",
            "--max-turns=25",
            "--model=claude-haiku-5-5",
            "--allowedTools=mcp__osrs__ping,mcp__osrs__save_note",
            "--tools=",
            "--setting-sources=",
            "--permission-mode=dontAsk",
            "--include-partial-messages",
        ]
    );
    assert_eq!(log["env"]["CLAUDE_AGENT_SDK_CLIENT_APP"], CLIENT_APP);
    assert_eq!(log["env"]["ANTHROPIC_API_KEY"], Value::Null);
    let cwd = std::fs::canonicalize(env.session_dir()).unwrap();
    assert_eq!(
        std::fs::canonicalize(log["cwd"].as_str().unwrap()).unwrap(),
        cwd
    );
    let init = &stdin_of_type(&log, "control_request")[0]["request"];
    assert_eq!(init["subtype"], "initialize");
    assert_eq!(init["sdkMcpServers"], json!(["osrs"]));
    assert_eq!(init["systemPrompt"], json!(["You are the planner."]));
    assert_eq!(user_prompt(&log), "Where's Varrock?");
}

async fn tool_call_round_trip() {
    let env = setup();
    env.script(
        "2.1.310",
        json!([[
            "handshake",
            { "tool_use_turn": { "name": "mcp__osrs__ping", "input": { "note": "hi" } } },
            { "call": { "name": "ping", "arguments": { "note": "hi" } } },
            { "call": { "name": "not_ours", "arguments": {} } },
            { "text_turn": ["Pong."] },
            { "result": { "result": "Pong.", "num_turns": 2 } },
            "wait_eof"
        ]]),
    );
    let (result, events) = chat(&env, &[user("Ping it.")], None).await;
    let result = result.unwrap();
    assert_eq!(result.reply, "Pong.");
    assert_eq!(result.steps.len(), 1);
    assert_eq!(result.steps[0].name, "ping");
    assert_eq!(result.steps[0].label, "Pinged");
    // The first turn's message_start isn't a new turn; the second's is.
    assert_eq!(
        events,
        vec![
            ChatEvent::Step {
                step: result.steps[0].clone()
            },
            ChatEvent::Turn,
            ChatEvent::Text {
                delta: "Pong.".into()
            },
        ]
    );

    let log = env.log(0);
    let replies = log["replies"].as_array().unwrap();
    let list = replies
        .iter()
        .find(|r| r["request"]["method"] == "tools/list")
        .unwrap();
    let tools = &list["response"]["result"]["tools"];
    assert_eq!(tools[0]["name"], "ping");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
    assert_eq!(
        tools[0]["inputSchema"]["properties"]["note"]["type"],
        "string"
    );
    assert_eq!(tools[1]["name"], "save_note");
    assert_eq!(tools[1]["annotations"]["readOnlyHint"], false);

    let calls: Vec<&Value> = replies
        .iter()
        .filter(|r| r["request"]["method"] == "tools/call")
        .collect();
    let ping = &calls[0]["response"];
    assert_eq!(
        ping["result"]["content"][0]["text"],
        r#"pong {"note":"hi"}"#
    );
    assert_eq!(ping["result"]["isError"], false);
    let unknown = &calls[1]["response"];
    assert_eq!(unknown["result"]["isError"], true);
}

async fn multi_turn_sends_transcript() {
    let env = setup();
    env.script(
        "2.1.310",
        json!([["handshake", { "text_turn": ["Ok."] }, { "result": { "result": "Ok." } }, "wait_eof"]]),
    );
    let history = [user("Hi"), assistant("Hello!"), user("Plan Dragon Slayer")];
    let (result, _) = chat(&env, &history, None).await;
    assert_eq!(result.unwrap().reply, "Ok.");
    assert_eq!(
        user_prompt(&env.log(0)),
        "Conversation so far:\n\nPlayer: Hi\n\nYou: Hello!\n\nPlayer's new message:\nPlan Dragon Slayer"
    );
}

async fn resume_sends_only_last_message() {
    let env = setup();
    let session = "6f1c7f0e-8a43-4a57-9d55-0c9c3e2b1a10";
    env.script(
        "2.1.310",
        json!([["handshake", { "text_turn": ["Sure."] }, { "result": { "result": "Sure.", "session_id": session } }, "wait_eof"]]),
    );
    let history = [user("Hi"), assistant("Hello!"), user("And then?")];
    let (result, _) = chat(&env, &history, Some(session)).await;
    assert_eq!(result.unwrap().session.as_deref(), Some(session));
    let log = env.log(0);
    assert!(args(&log).contains(&format!("--resume={session}")));
    assert_eq!(user_prompt(&log), "And then?");
    assert_eq!(env.starts(), 1);
}

async fn resume_failure_falls_back_to_fresh_session() {
    let env = setup();
    let gone = "11111111-2222-3333-4444-555555555555";
    env.script(
        "2.1.310",
        json!([
            ["resume_missing"],
            ["handshake", { "text_turn": ["Fresh."] }, { "result": { "result": "Fresh.", "session_id": "9b2d3c4e-0000-4000-8000-000000000001" } }, "wait_eof"]
        ]),
    );
    let history = [user("Hi"), assistant("Hello!"), user("Again")];
    let (result, events) = chat(&env, &history, Some(gone)).await;
    let result = result.unwrap();
    assert_eq!(result.reply, "Fresh.");
    assert_eq!(
        result.session.as_deref(),
        Some("9b2d3c4e-0000-4000-8000-000000000001")
    );
    assert_eq!(text_of(&events), "Fresh.");
    assert_eq!(env.starts(), 2);
    assert!(args(&env.log(0)).contains(&format!("--resume={gone}")));
    let fresh = env.log(1);
    assert!(!args(&fresh).iter().any(|a| a.starts_with("--resume")));
    assert!(user_prompt(&fresh).starts_with("Conversation so far:"));
}

async fn failure_after_output_is_not_retried() {
    let env = setup();
    env.script(
        "2.1.310",
        json!([
            ["handshake", { "text_turn": ["Half a rep"] }, { "stderr": "boom" }, { "exit": 3 }],
            ["handshake", { "result": { "result": "should not run" } }, "wait_eof"]
        ]),
    );
    let (result, events) = chat(
        &env,
        &[user("Hi")],
        Some("6f1c7f0e-8a43-4a57-9d55-0c9c3e2b1a10"),
    )
    .await;
    assert_eq!(
        result.unwrap_err().to_string(),
        "Claude Code process exited with code 3. stderr: boom"
    );
    assert_eq!(text_of(&events), "Half a rep");
    assert_eq!(env.starts(), 1);
}

async fn not_logged_in_error() {
    let env = setup();
    env.script("2.1.310", json!([["handshake", "not_logged_in"]]));
    let (result, _) = chat(&env, &[user("Hi")], None).await;
    assert_eq!(result.unwrap_err().to_string(), NOT_LOGGED_IN);
}

async fn expired_login_error() {
    let env = setup();
    env.script(
        "2.1.332",
        json!([["handshake", { "auth_failed": "Failed to authenticate: OAuth session expired and could not be refreshed" }]]),
    );
    let (result, _) = chat(&env, &[user("Hi")], None).await;
    assert_eq!(result.unwrap_err().to_string(), NOT_LOGGED_IN);
}

/// Whatever Claude Code's wording, the `authentication_failed` flag is what counts.
async fn authentication_failed_error() {
    let env = setup();
    env.script(
        "2.1.332",
        json!([["handshake", { "auth_failed": "Something new went wrong signing in" }]]),
    );
    let (result, _) = chat(&env, &[user("Hi")], None).await;
    assert_eq!(result.unwrap_err().to_string(), NOT_LOGGED_IN);
}

async fn is_error_result() {
    let env = setup();
    env.script(
        "2.1.310",
        json!([["handshake", { "result": { "is_error": true, "result": "API Error: Repeated 529 Overloaded errors" } }, "wait_eof"]]),
    );
    let (result, _) = chat(&env, &[user("Hi")], None).await;
    assert_eq!(
        result.unwrap_err().to_string(),
        "API Error: Repeated 529 Overloaded errors"
    );
}

async fn non_success_subtype() {
    let env = setup();
    env.script(
        "2.1.310",
        json!([["handshake", { "result": { "subtype": "error_max_turns", "is_error": true } }, "wait_eof"]]),
    );
    let (result, _) = chat(&env, &[user("Hi")], None).await;
    assert_eq!(
        result.unwrap_err().to_string(),
        "Claude Code stopped: error_max_turns"
    );
}

/// Claude Code's folder name for a working directory: every character that isn't an ASCII
/// letter or digit becomes `-` (paths here are short and ASCII, so no length cap or hash).
fn sanitized(dir: &Path) -> String {
    let real = std::fs::canonicalize(dir).unwrap();
    let real = real.to_string_lossy();
    let real = real.strip_prefix(r"\\?\").unwrap_or(&real);
    real.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

async fn forget_session_deletes_files() {
    let env = setup();
    std::fs::create_dir_all(env.session_dir()).unwrap();
    let config_dir = PathBuf::from(std::env::var_os("CLAUDE_CONFIG_DIR").unwrap());
    let project = config_dir
        .join("projects")
        .join(sanitized(&env.session_dir()));
    let id = "250dd7ad-f240-4690-b069-af1ff09a5521";
    std::fs::create_dir_all(project.join(id).join("subagents")).unwrap();
    std::fs::write(project.join(format!("{id}.jsonl")), "{\"type\":\"user\"}\n").unwrap();

    env.provider.forget_session(id).await.unwrap();
    assert!(!project.join(format!("{id}.jsonl")).exists());
    assert!(!project.join(id).exists());
    // Already gone, and not a session id at all: both fine.
    env.provider.forget_session(id).await.unwrap();
    env.provider.forget_session("not-a-uuid").await.unwrap();
}

/// One real chat: a dummy `ping` tool and a one-word answer, so it costs next to nothing.
async fn real_cli_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let mut cfg = config(&data_dir, Path::new(""));
    cfg.claude_code_path = std::env::var("CLAUDE_CODE_PATH").ok();
    let settings = Arc::new(SettingsStore::with_defaults(
        &data_dir,
        Settings {
            claude_code_model: "claude-haiku-5-5".into(),
            anthropic_model: "claude-sonnet-5-5".into(),
            free_to_play: false,
        },
    ));
    let provider = ClaudeCodeProvider::new(&cfg, settings);
    let status = provider.status().await;
    println!("real status: {status:?}");
    assert!(status.ready);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let result = provider
        .chat(
            &[user("Call the ping tool once, then reply with one word.")],
            "You are a test assistant. When asked, call the ping tool exactly once, then reply with exactly one word.",
            &TestTools,
            tx,
            None,
        )
        .await;
    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }
    println!("real events: {events:?}");
    println!("real result: {result:?}");
    let result = result.unwrap();
    assert_eq!(result.steps.len(), 1);
    if let Some(session) = &result.session {
        provider.forget_session(session).await.unwrap();
    }
}

// ---------------------------------------------------------------------------------------------
// The fake `claude`

mod fake {
    use serde_json::{Value, json};
    use std::io::{BufRead, Write};
    use std::path::Path;

    const SESSION: &str = "250dd7ad-f240-4690-b069-af1ff09a5521";

    struct Fake {
        stdin: std::io::Lines<std::io::StdinLock<'static>>,
        log: Value,
        log_path: std::path::PathBuf,
        session: String,
        next_id: u64,
        next_msg: u64,
        seen_user: bool,
    }

    pub fn main(args: Vec<String>) {
        let script: Value = std::fs::read_to_string(super::SCRIPT_FILE)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({}));
        if args.iter().any(|a| a == "--version") {
            let version = script["version"].as_str().unwrap_or("2.1.310");
            println!("{version} (Claude Code)");
            return;
        }

        let n = (0..)
            .find(|n| !Path::new(&format!("fake-claude-log-{n}.json")).exists())
            .unwrap();
        let env: serde_json::Map<String, Value> = [
            "CLAUDE_AGENT_SDK_CLIENT_APP",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_ENTRYPOINT",
        ]
        .iter()
        .filter_map(|k| Some((k.to_string(), Value::String(std::env::var(k).ok()?))))
        .collect();
        let session = args
            .iter()
            .find_map(|a| a.strip_prefix("--resume="))
            .unwrap_or(SESSION)
            .to_string();
        let mut fake = Fake {
            stdin: std::io::stdin().lock().lines(),
            log: json!({
                "args": args,
                "env": env,
                "cwd": std::env::current_dir().unwrap(),
                "stdin": [],
                "replies": [],
            }),
            log_path: format!("fake-claude-log-{n}.json").into(),
            session,
            next_id: 0,
            next_msg: 0,
            seen_user: false,
        };
        fake.save();
        let steps = script["runs"][n].as_array().cloned().unwrap_or_default();
        for step in steps {
            fake.step(&step);
        }
        fake.save();
    }

    impl Fake {
        fn save(&self) {
            std::fs::write(
                &self.log_path,
                serde_json::to_string_pretty(&self.log).unwrap(),
            )
            .unwrap();
        }

        fn out(&self, value: Value) {
            let mut stdout = std::io::stdout().lock();
            writeln!(stdout, "{value}").unwrap();
            stdout.flush().unwrap();
        }

        /// Reads one stdin line into the log; `None` at EOF.
        fn read(&mut self) -> Option<Value> {
            loop {
                let line = self.stdin.next()?.ok()?;
                if line.trim().is_empty() {
                    continue;
                }
                let value: Value = serde_json::from_str(&line).expect("stdin is JSON lines");
                if value["type"] == "user" {
                    self.seen_user = true;
                }
                self.log["stdin"]
                    .as_array_mut()
                    .unwrap()
                    .push(value.clone());
                self.save();
                return Some(value);
            }
        }

        fn read_until(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
            loop {
                let value = self.read().expect("stdin closed while waiting");
                if pred(&value) {
                    return value;
                }
            }
        }

        /// Sends an MCP message to the host as Claude Code does and waits for its answer (the
        /// JSON-RPC response inside the control response).
        fn mcp(&mut self, message: Value) -> Value {
            self.next_id += 1;
            let request_id = format!("4c836768-3381-4258-9882-{:012x}", self.next_id);
            self.out(json!({
                "type": "control_request",
                "request_id": request_id,
                "request": { "subtype": "mcp_message", "server_name": "osrs", "message": message },
            }));
            let line = self.read_until(|v| {
                v["type"] == "control_response" && v["response"]["request_id"] == request_id
            });
            assert_eq!(line["response"]["subtype"], "success", "{line}");
            let response = line["response"]["response"]["mcp_response"].clone();
            self.log["replies"]
                .as_array_mut()
                .unwrap()
                .push(json!({ "request": message, "response": response }));
            self.save();
            response
        }

        fn stream_event(&self, event: Value) {
            self.out(json!({
                "type": "stream_event",
                "event": event,
                "session_id": self.session,
                "parent_tool_use_id": null,
                "uuid": "fdc15e40-f18b-4b0f-8be4-f99c855d39c7",
            }));
        }

        fn message_start(&mut self) -> String {
            self.next_msg += 1;
            let id = format!("msg_01Fake{:04}", self.next_msg);
            self.stream_event(json!({
                "type": "message_start",
                "message": {
                    "id": id, "type": "message", "role": "assistant", "model": "claude-haiku-5-5",
                    "content": [], "stop_reason": null, "stop_sequence": null,
                    "usage": { "input_tokens": 12, "output_tokens": 1 },
                },
            }));
            id
        }

        fn message_end(&self, id: &str, stop_reason: &str, content: Value) {
            self.stream_event(json!({
                "type": "message_delta",
                "delta": { "stop_reason": stop_reason, "stop_sequence": null },
                "usage": { "output_tokens": 9 },
            }));
            self.stream_event(json!({ "type": "message_stop" }));
            self.out(json!({
                "type": "assistant",
                "message": {
                    "id": id, "type": "message", "role": "assistant", "model": "claude-haiku-5-5",
                    "content": content, "stop_reason": stop_reason,
                },
                "parent_tool_use_id": null,
                "session_id": self.session,
                "uuid": "7b772b8f-9ea4-4527-8497-15d6f0395de8",
            }));
        }

        fn step(&mut self, step: &Value) {
            if let Some(name) = step.as_str() {
                match name {
                    "handshake" => self.handshake(),
                    "resume_missing" => self.resume_missing(),
                    "not_logged_in" => self.auth_failed("Not logged in · Please run /login"),
                    "wait_eof" => while self.read().is_some() {},
                    other => panic!("unknown fake step {other}"),
                }
                return;
            }
            let (kind, arg) = step.as_object().unwrap().iter().next().unwrap();
            match kind.as_str() {
                "auth_failed" => self.auth_failed(arg.as_str().unwrap()),
                "text_turn" => {
                    let id = self.message_start();
                    self.stream_event(json!({
                        "type": "content_block_start", "index": 0,
                        "content_block": { "type": "text", "text": "" },
                    }));
                    let mut text = String::new();
                    for delta in arg.as_array().unwrap() {
                        let delta = delta.as_str().unwrap();
                        text.push_str(delta);
                        self.stream_event(json!({
                            "type": "content_block_delta", "index": 0,
                            "delta": { "type": "text_delta", "text": delta },
                        }));
                    }
                    self.stream_event(json!({ "type": "content_block_stop", "index": 0 }));
                    self.message_end(&id, "end_turn", json!([{ "type": "text", "text": text }]));
                }
                "tool_use_turn" => {
                    let id = self.message_start();
                    self.stream_event(json!({
                        "type": "content_block_start", "index": 0,
                        "content_block": {
                            "type": "tool_use", "id": "toolu_01Fake", "name": arg["name"], "input": {},
                        },
                    }));
                    self.stream_event(json!({
                        "type": "content_block_delta", "index": 0,
                        "delta": { "type": "input_json_delta", "partial_json": arg["input"].to_string() },
                    }));
                    self.stream_event(json!({ "type": "content_block_stop", "index": 0 }));
                    self.message_end(
                        &id,
                        "tool_use",
                        json!([{ "type": "tool_use", "id": "toolu_01Fake", "name": arg["name"], "input": arg["input"] }]),
                    );
                }
                "call" => {
                    self.next_id += 1;
                    let rpc_id = self.next_id + 100;
                    self.mcp(json!({
                        "method": "tools/call",
                        "params": { "name": arg["name"], "arguments": arg["arguments"] },
                        "jsonrpc": "2.0",
                        "id": rpc_id,
                    }));
                }
                "result" => {
                    let mut result = json!({
                        "type": "result",
                        "subtype": "success",
                        "is_error": false,
                        "duration_ms": 1200,
                        "duration_api_ms": 1100,
                        "num_turns": 1,
                        "result": "",
                        "stop_reason": "end_turn",
                        "session_id": self.session,
                        "total_cost_usd": 0.0012,
                        "permission_denials": [],
                        "uuid": "e4ff37ae-19d7-4f21-833b-f089916a9385",
                    });
                    for (k, v) in arg.as_object().unwrap() {
                        result[k] = v.clone();
                    }
                    self.out(result);
                }
                "stderr" => eprintln!("{}", arg.as_str().unwrap()),
                "exit" => {
                    self.save();
                    std::process::exit(arg.as_i64().unwrap() as i32);
                }
                other => panic!("unknown fake step {other}"),
            }
        }

        /// The start of every real run (Claude Code 2.1.310): the MCP `initialize` for our
        /// server comes before the answer to the host's `initialize`; then the host's prompt is
        /// read, the MCP handshake finishes with `tools/list`, and the `system`/`init` message
        /// lists the tools it found.
        fn handshake(&mut self) {
            let init = self.read_until(|v| v["type"] == "control_request");
            assert_eq!(init["request"]["subtype"], "initialize");
            let response = self.mcp(json!({
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": { "name": "claude-code", "title": "Claude Code", "version": "2.1.310" },
                },
                "jsonrpc": "2.0",
                "id": 0,
            }));
            assert_eq!(response["result"]["serverInfo"]["name"], "osrs");
            self.out(json!({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": init["request_id"],
                    "response": { "commands": [], "agents": [], "output_style": "default", "models": [] },
                },
            }));
            if !self.seen_user {
                self.read_until(|v| v["type"] == "user");
            }
            self.mcp(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
            let list = self.mcp(json!({ "method": "tools/list", "jsonrpc": "2.0", "id": 1 }));
            let tools: Vec<String> = list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| format!("mcp__osrs__{}", t["name"].as_str().unwrap()))
                .collect();
            self.out(json!({
                "type": "system",
                "subtype": "init",
                "cwd": std::env::current_dir().unwrap(),
                "session_id": self.session,
                "tools": tools,
                "mcp_servers": [{ "name": "osrs", "status": "connected", "source": "sdk" }],
                "model": "claude-haiku-5-5",
                "permissionMode": "dontAsk",
                "apiKeySource": "none",
                "claude_code_version": "2.1.310",
                "uuid": "2f0b1d0e-3c47-4d3e-9d7a-4e1f6a2b9c11",
            }));
            self.out(json!({
                "type": "system", "subtype": "status", "status": "requesting",
                "session_id": self.session, "uuid": "fdc15e40-f18b-4b0f-8be4-f99c855d39c7",
            }));
        }

        /// Recorded `--resume` of a session that doesn't exist: no handshake, a message on
        /// stderr, an error result, exit code 1.
        fn resume_missing(&mut self) {
            self.read_until(|v| v["type"] == "control_request");
            eprintln!("No conversation found with session ID: {}", self.session);
            self.out(json!({
                "type": "result",
                "subtype": "error_during_execution",
                "duration_ms": 0,
                "duration_api_ms": 0,
                "is_error": true,
                "num_turns": 0,
                "stop_reason": null,
                "session_id": self.session,
                "total_cost_usd": 0,
                "permission_denials": [],
                "errors": [format!("No conversation found with session ID: {}", self.session)],
                "uuid": "a7d4c0de-1111-4222-8333-944455556666",
            }));
            self.save();
            std::process::exit(1);
        }

        /// Recorded run with no login: a synthetic assistant message, then a "success" result
        /// flagged `is_error`, exit code 1.
        /// Claude Code's login failure: a synthetic assistant message flagged
        /// `authentication_failed`, then an error result with the same text, then exit 1.
        fn auth_failed(&mut self, text: &str) {
            self.out(json!({
                "type": "assistant",
                "message": {
                    "id": "c5a480db-3e01-4d7b-b626-6426e5de7e5e", "model": "<synthetic>",
                    "role": "assistant", "stop_reason": "stop_sequence", "type": "message",
                    "content": [{ "type": "text", "text": text }],
                },
                "parent_tool_use_id": null,
                "session_id": self.session,
                "uuid": "7b772b8f-9ea4-4527-8497-15d6f0395de8",
                "error": "authentication_failed",
                "is_api_error_message": true,
            }));
            self.out(json!({
                "type": "result",
                "subtype": "success",
                "is_error": true,
                "duration_ms": 66,
                "duration_api_ms": 0,
                "num_turns": 1,
                "result": text,
                "stop_reason": "stop_sequence",
                "session_id": self.session,
                "total_cost_usd": 0,
                "terminal_reason": "api_error",
                "uuid": "e4ff37ae-19d7-4f21-833b-f089916a9385",
            }));
            self.save();
            std::process::exit(1);
        }
    }
}
