//! Port of `eval.ts`'s judge: grades a reply against a question's `facts` with a (usually
//! cheaper) model, run through Claude Code the same way the chat providers are, but driven
//! directly rather than through [`planner_agent::providers::Provider`] — the TS code likewise
//! calls the Agent SDK's `query()` straight from `eval.ts` instead of going through
//! `providers/claudeCode.ts`, since a one-shot grading call (`maxTurns: 1`, no tools, its own
//! system prompt and model) isn't a chat turn.
//!
//! The real driver ([`ClaudeCodeJudge`]) is behind the [`Judge`] trait so tests can swap in a
//! scripted one instead of spawning the real `claude` CLI.

use crate::questions::Question;
use crate::tool_call::ToolCall;
use async_trait::async_trait;
use planner_agent::providers::ChatTurn;
use planner_agent::providers::claude_code::{Located, locate, sessions, subprocess_env};
use planner_agent::tool_api::ToolStep;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// `eval.ts`'s `JUDGE_PROMPT`.
pub const JUDGE_PROMPT: &str = "You grade answers from an Old School RuneScape assistant. You get the player's question, the assistant's answer, the tools it called with their (trimmed) results, and a list of required points.\nFor each required point, decide whether the answer covers it correctly. The tool results come from the OSRS Wiki: treat what they say as correct, even where it differs from what you remember. Then decide whether the answer as a whole answers the question that was asked, rather than a different or adjacent question.\nReply with only JSON: {\"facts\": [true/false for each required point, in order], \"onTopic\": true/false, \"notes\": \"one sentence on what's missing or wrong, or empty\"}";

/// `eval.ts`'s `JUDGE_OUTPUT_CHARS`: per tool result shown to the judge, enough to check the
/// facts without a huge prompt.
const JUDGE_OUTPUT_CHARS: usize = 3_000;

/// `String.prototype.length`/`.slice`: the number of UTF-16 code units. Returns `None` when `s`
/// is already short enough.
fn truncate_utf16(s: &str, max: usize) -> Option<(String, usize)> {
    let total = crate::tool_call::utf16_len(s);
    if total <= max {
        return None;
    }
    let mut used = 0usize;
    let mut byte_end = s.len();
    for (idx, ch) in s.char_indices() {
        let units = ch.len_utf16();
        if used + units > max {
            byte_end = idx;
            break;
        }
        used += units;
    }
    Some((s[..byte_end].to_string(), total - max))
}

/// `eval.ts`'s `trimForJudge`.
pub fn trim_for_judge(out: &str) -> String {
    match truncate_utf16(out, JUDGE_OUTPUT_CHARS) {
        Some((head, more)) => format!("{head}… ({more} more chars)"),
        None => out.to_string(),
    }
}

/// `eval.ts`'s `Verdict`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub facts: Vec<bool>,
    pub on_topic: bool,
    pub notes: String,
}

/// What the judge model's raw JSON reply is parsed into, before `facts`/`onTopic` are coerced
/// the lenient way `judge()` does (`v.facts?.[i] === true`, `v.onTopic === true`).
#[derive(Debug, Default, Deserialize)]
struct RawVerdict {
    facts: Option<Vec<Value>>,
    #[serde(rename = "onTopic")]
    on_topic: Option<Value>,
    notes: Option<String>,
}

/// Builds the one-shot prompt `judge()` sends (everything but the system prompt, which is
/// [`JUDGE_PROMPT`]).
pub fn build_prompt(
    q: &Question,
    earlier: &[ChatTurn],
    reply: &str,
    steps: &[ToolStep],
    calls: &[ToolCall],
) -> String {
    let tools: Vec<String> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let detail = s
                .detail
                .as_deref()
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            let input = calls
                .get(i)
                .map(|c| c.input.clone())
                .unwrap_or_else(|| json!({}));
            let output = calls.get(i).map(|c| c.output.as_str()).unwrap_or("");
            format!(
                "- {}{detail}\n  Input: {}\n  Result: {}",
                s.label,
                input,
                trim_for_judge(output)
            )
        })
        .collect();

    let mut parts: Vec<String> = Vec::new();
    if !earlier.is_empty() {
        let lines: Vec<String> = earlier
            .iter()
            .map(|t| {
                let who = if matches!(t.role, planner_agent::providers::Role::User) {
                    "Player"
                } else {
                    "Assistant"
                };
                format!("{who}: {}", t.content)
            })
            .collect();
        parts.push(format!(
            "Earlier in the chat (for context only; grade the last answer):\n{}",
            lines.join("\n\n")
        ));
    }
    if q.free_to_play {
        parts.push("The player has free-to-play mode on in the app's settings, so the assistant was told they're on a free-to-play account without them saying so.".to_string());
    }
    parts.push(format!("Question: {}", q.ask));
    parts.push(format!(
        "Tools called:\n{}",
        if tools.is_empty() {
            "- none".to_string()
        } else {
            tools.join("\n")
        }
    ));
    parts.push(format!("Answer:\n{reply}"));
    let facts: Vec<String> = q
        .facts
        .iter()
        .enumerate()
        .map(|(i, f)| format!("{}. {f}", i + 1))
        .collect();
    parts.push(format!("Required points:\n{}", facts.join("\n")));
    parts.join("\n\n")
}

/// Runs a single one-shot query through Claude Code: `judge_dir` is where its session files go
/// (the same folder the Claude Code chat provider uses: `data/claude-code`), `model` is the
/// judge model. Returns the raw reply text.
#[async_trait]
pub trait Judge: Send + Sync {
    async fn ask(&self, system_prompt: &str, prompt: &str, model: &str) -> Result<String, String>;
}

/// Grades one reply against `q.facts`, the way `eval.ts`'s `judge()` does: builds the prompt,
/// asks the judge model, and parses its JSON verdict leniently (a missing or non-`true` entry
/// just reads as `false`, rather than failing the whole eval run).
pub async fn judge(
    q: &Question,
    earlier: &[ChatTurn],
    reply: &str,
    steps: &[ToolStep],
    calls: &[ToolCall],
    model: &str,
    driver: &dyn Judge,
) -> Result<Verdict, String> {
    let prompt = build_prompt(q, earlier, reply, steps, calls);
    let text = driver.ask(JUDGE_PROMPT, &prompt, model).await?;
    let json = extract_json(&text).ok_or_else(|| {
        // `text.slice(0, 200)`: like `trim_for_judge`, truncate by UTF-16 code units (and on a
        // char boundary, so this can't panic on multi-byte text) rather than raw bytes.
        let shown = truncate_utf16(&text, 200).map_or_else(|| text.clone(), |(head, _)| head);
        format!("Judge gave no verdict: {shown}")
    })?;
    let raw: RawVerdict = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let facts = q
        .facts
        .iter()
        .enumerate()
        .map(|(i, _)| {
            raw.facts
                .as_ref()
                .and_then(|f| f.get(i))
                .is_some_and(|v| v == &Value::Bool(true))
        })
        .collect();
    let on_topic = raw
        .on_topic
        .as_ref()
        .is_some_and(|v| v == &Value::Bool(true));
    Ok(Verdict {
        facts,
        on_topic,
        notes: raw.notes.unwrap_or_default(),
    })
}

/// JS's `text.match(/\{[\s\S]*\}/)?.[0]`: from the first `{` to the last `}` in the text (greedy,
/// unanchored, `.` matching newlines — which is exactly "first `{`, last `}`" when one exists).
fn extract_json(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end >= start).then(|| &text[start..=end])
}

/// Drives the real `claude` CLI for one judge query (`eval.ts`'s direct use of the Agent SDK's
/// `query()`, with `tools: [], settingSources: [], maxTurns: 1`): no MCP tool server, a single
/// turn, and the session deleted afterwards so judge runs don't pile up transcripts.
pub struct ClaudeCodeJudge {
    configured_path: Option<String>,
    judge_dir: PathBuf,
}

impl ClaudeCodeJudge {
    pub fn new(judge_dir: PathBuf, configured_path: Option<String>) -> Self {
        ClaudeCodeJudge {
            configured_path,
            judge_dir,
        }
    }
}

fn request_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("judge_{n}_{nanos:x}")
}

async fn write_line(stdin: &mut tokio::process::ChildStdin, value: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_string(value).expect("json");
    line.push('\n');
    stdin.write_all(line.as_bytes()).await?;
    stdin.flush().await
}

#[async_trait]
impl Judge for ClaudeCodeJudge {
    async fn ask(&self, system_prompt: &str, prompt: &str, model: &str) -> Result<String, String> {
        let exe = match locate(self.configured_path.as_deref()) {
            Located::Found(exe) => exe,
            Located::ConfiguredMissing(path) => return Err(format!("CLAUDE_CODE_PATH is set to {}, but there's no file there.", path.display())),
            Located::NotFound => return Err("Claude Code isn't installed on this machine (no `claude` on PATH or in its usual install folders).".to_string()),
        };
        tokio::fs::create_dir_all(&self.judge_dir)
            .await
            .map_err(|e| format!("Couldn't create {}: {e}", self.judge_dir.display()))?;

        let mut child = tokio::process::Command::new(&exe)
            .args([
                "--output-format",
                "stream-json",
                "--verbose",
                "--input-format",
                "stream-json",
                "--max-turns=1",
                &format!("--model={model}"),
                "--tools=",
                "--setting-sources=",
                "--permission-mode=dontAsk",
            ])
            .current_dir(&self.judge_dir)
            .env_clear()
            .envs(subprocess_env())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Failed to start Claude Code ({}): {e}", exe.display()))?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        drop(child.stderr.take());

        let init_id = request_id();
        let initialize = json!({
            "type": "control_request",
            "request_id": init_id,
            "request": { "subtype": "initialize", "systemPrompt": [system_prompt] },
        });
        let user = json!({
            "type": "user",
            "session_id": "",
            "message": { "role": "user", "content": [{ "type": "text", "text": prompt }] },
            "parent_tool_use_id": null,
        });
        let _ = write_line(&mut stdin, &initialize).await;
        let _ = write_line(&mut stdin, &user).await;

        let mut lines = BufReader::new(stdout).lines();
        let mut session: Option<String> = None;
        let outcome = loop {
            let line = match lines.next_line().await {
                Ok(Some(line)) => line,
                Ok(None) => break Err("Claude Code returned no result.".to_string()),
                Err(e) => break Err(format!("Couldn't read Claude Code's output: {e}")),
            };
            if line.trim().is_empty() {
                continue;
            }
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match message.get("type").and_then(Value::as_str) {
                // No MCP server was offered, so any control_request from the CLI (there
                // shouldn't be one, with no tools and maxTurns 1) just gets a generic error.
                Some("control_request") => {
                    let request_id = message
                        .get("request_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let response = json!({
                        "type": "control_response",
                        "response": { "subtype": "error", "request_id": request_id, "error": "No tools are offered to the judge." },
                    });
                    let _ = write_line(&mut stdin, &response).await;
                }
                Some("control_response") => {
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
                        break Err(error.to_string());
                    }
                }
                Some("result") => {
                    session = message
                        .get("session_id")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let subtype = message.get("subtype").and_then(Value::as_str).unwrap_or("");
                    if subtype != "success" {
                        break Err(format!("Claude Code stopped: {subtype}"));
                    }
                    let text = message
                        .get("result")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if message.get("is_error").and_then(Value::as_bool) == Some(true) {
                        break Err(text);
                    }
                    break Ok(text);
                }
                _ => {}
            }
        };

        drop(stdin);
        tokio::spawn(async move {
            if tokio::time::timeout(std::time::Duration::from_secs(10), child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
            }
        });

        if let Some(session) = session
            && let Some(config_dir) = sessions::config_dir()
        {
            let _ = sessions::delete_session(&config_dir, &self.judge_dir, &session);
        }
        outcome
    }
}

/// `ClaudeCodeJudge`'s session directory: the same folder the Claude Code chat provider uses
/// (`eval.ts`'s `JUDGE_DIR = path.join(config.dataDir, "claude-code")`).
pub fn judge_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("claude-code")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_from_first_brace_to_last() {
        assert_eq!(
            extract_json("noise {\"a\":1} more {\"b\":2} tail").unwrap(),
            "{\"a\":1} more {\"b\":2}"
        );
        assert_eq!(extract_json("no braces here"), None);
    }

    #[test]
    fn trims_long_output_with_utf16_count() {
        let long = "x".repeat(JUDGE_OUTPUT_CHARS + 50);
        let trimmed = trim_for_judge(&long);
        assert!(trimmed.ends_with("(50 more chars)"));
        assert!(trim_for_judge("short").eq("short"));
    }

    #[tokio::test]
    async fn judge_parses_lenient_verdict() {
        struct Scripted(String);
        #[async_trait]
        impl Judge for Scripted {
            async fn ask(
                &self,
                _system_prompt: &str,
                _prompt: &str,
                _model: &str,
            ) -> Result<String, String> {
                Ok(self.0.clone())
            }
        }
        let q = Question {
            id: "x",
            ask: "q",
            facts: vec!["a", "b", "c"],
            ..Default::default()
        };
        let driver = Scripted(
            "blah {\"facts\":[true,false],\"onTopic\":true,\"notes\":\"missing c\"} blah"
                .to_string(),
        );
        let v = judge(&q, &[], "reply", &[], &[], "model", &driver)
            .await
            .unwrap();
        // Only two facts were in the array; the third (out of range) reads as false, not an error.
        assert_eq!(v.facts, vec![true, false, false]);
        assert!(v.on_topic);
        assert_eq!(v.notes, "missing c");
    }

    #[tokio::test]
    async fn judge_errors_without_json() {
        struct NoJson;
        #[async_trait]
        impl Judge for NoJson {
            async fn ask(&self, _s: &str, _p: &str, _m: &str) -> Result<String, String> {
                Ok("I refuse to grade this.".to_string())
            }
        }
        let q = Question {
            id: "x",
            ask: "q",
            facts: vec!["a"],
            ..Default::default()
        };
        let err = judge(&q, &[], "reply", &[], &[], "model", &NoJson)
            .await
            .unwrap_err();
        assert!(err.contains("Judge gave no verdict"));
    }
}
