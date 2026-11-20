//! Port of `eval.ts`'s `Result` and `runOnce`: asks one question once and checks the route and
//! the answer.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use planner_agent::providers::{ChatEvent, ChatTurn, Provider, Role};
use planner_agent::tool_api::{ToolRunner, ToolStep};
use planner_state::StateContext;
use serde::{Deserialize, Serialize};

use crate::judge::{self, Judge, Verdict};
use crate::questions::{LIVE, Question};
use crate::route::check_route;
use crate::tool_call::{RecordingTools, ToolCall};

/// `eval.ts`'s `Result`. Field order and names match the TS JSON exactly, so a saved run can be
/// read by either backend's `--compare`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvalResult {
    pub id: String,
    /// Which repeat of the question this was, from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<usize>,
    pub pass: bool,
    pub route_ok: bool,
    pub route_problems: Vec<String>,
    pub answer_ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    pub calls: usize,
    pub live: usize,
    pub failed_reads: usize,
    /// `wiki_read` calls that asked for a whole page with `full: true`.
    pub full_reads: usize,
    pub context: usize,
    pub seconds: f64,
    /// Output is trimmed to what the judge saw, so verdicts can be checked by hand.
    pub tool_calls: Vec<ToolCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Asks one question once and checks the route and the answer (`eval.ts`'s `runOnce`).
///
/// `tools` is the registry bound to this question's `ToolContext` (username, free-to-play);
/// unlike the TS `Provider.chat`, which takes a raw context and binds tools itself, this port's
/// [`Provider`] takes an already-bound [`ToolRunner`] (see `tool_api.rs`), so the caller builds
/// one `tools` per question and passes it here for both the `before` messages and the final
/// `ask` — only the `ask` call's tool calls are recorded (wrapped in a fresh
/// [`RecordingTools`]), matching the TS comment that the `before` messages' tool calls "aren't
/// counted".
pub async fn run_once(
    q: &Question,
    provider: &dyn Provider,
    system_prompt: &str,
    tools: &dyn ToolRunner,
    judge_model: &str,
    driver: &dyn Judge,
    state: &StateContext,
) -> EvalResult {
    let started = Instant::now();
    let mut history: Vec<ChatTurn> = Vec::new();
    let mut session: Option<String> = None;
    let mut sessions_seen: HashSet<String> = HashSet::new();
    let mut reply: Option<String> = None;
    let mut error: Option<String> = None;
    let mut ask_steps: Vec<ToolStep> = Vec::new();
    let mut ask_calls: Vec<ToolCall> = Vec::new();

    // Earlier messages go through the provider like a real chat, but their tool calls aren't
    // counted.
    for content in &q.before {
        history.push(ChatTurn {
            role: Role::User,
            content: content.to_string(),
        });
        match chat_ignoring_events(provider, &history, system_prompt, tools, session.as_deref())
            .await
        {
            Ok(res) => {
                history.push(ChatTurn {
                    role: Role::Assistant,
                    content: res.reply.clone(),
                });
                if let Some(s) = res.session.clone() {
                    sessions_seen.insert(s.clone());
                    session = Some(s);
                }
            }
            Err(err) => {
                error = Some(err.to_string());
                break;
            }
        }
    }

    if error.is_none() {
        let mut turns = history.clone();
        turns.push(ChatTurn {
            role: Role::User,
            content: q.ask.to_string(),
        });
        let recording = RecordingTools::new(tools);
        match chat_ignoring_events(
            provider,
            &turns,
            system_prompt,
            &recording,
            session.as_deref(),
        )
        .await
        {
            Ok(res) => {
                if let Some(s) = res.session.clone() {
                    sessions_seen.insert(s);
                }
                reply = Some(res.reply);
                ask_steps = res.steps;
                ask_calls = recording.calls();
            }
            Err(err) => error = Some(err.to_string()),
        }
    }

    for s in &sessions_seen {
        let _ = provider.forget_session(s).await;
    }
    // Plans saved while answering (f2p-mode-plan) would otherwise be left in the player's My Plans.
    for c in ask_calls.iter().filter(|c| c.name == "create_plan" && c.ok) {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&c.output)
            && let Some(id) = parsed.get("id").and_then(serde_json::Value::as_str)
        {
            let _ = planner_state::plans::delete_plan(state, id);
        }
    }

    let mut verdict: Option<Verdict> = None;
    if let Some(reply) = &reply {
        match judge::judge(
            q,
            &history,
            reply,
            &ask_steps,
            &ask_calls,
            judge_model,
            driver,
        )
        .await
        {
            Ok(v) => verdict = Some(v),
            Err(err) => error = Some(err),
        }
    }

    let route_problems = check_route(&q.route, &ask_calls);
    let answer_ok = verdict
        .as_ref()
        .is_some_and(|v| v.on_topic && v.facts.iter().all(|f| *f));
    let context: usize = ask_calls.iter().map(|c| c.output_chars).sum();
    EvalResult {
        id: q.id.to_string(),
        run: None,
        pass: error.is_none() && route_problems.is_empty() && answer_ok,
        route_ok: route_problems.is_empty(),
        route_problems,
        answer_ok,
        verdict,
        calls: ask_calls.len(),
        live: ask_calls
            .iter()
            .filter(|c| LIVE.contains(&c.name.as_str()))
            .count(),
        // A miss on wiki_read still succeeds as a tool call; its label says so.
        failed_reads: ask_steps
            .iter()
            .filter(|s| s.name == "wiki_read" && (!s.ok || s.label.starts_with("Tried to read")))
            .count(),
        full_reads: ask_calls
            .iter()
            .filter(|c| {
                c.name == "wiki_read"
                    && c.input.get("full").and_then(serde_json::Value::as_bool) == Some(true)
            })
            .count(),
        context,
        seconds: started.elapsed().as_secs_f64(),
        tool_calls: ask_calls
            .into_iter()
            .map(|c| ToolCall {
                output: judge::trim_for_judge(&c.output),
                ..c
            })
            .collect(),
        reply,
        error,
    }
}

/// `provider.chat` needs an `Emit` channel; the eval doesn't show live progress, and
/// [`planner_agent::providers::ChatResult`] already carries every tool call's `ToolStep`
/// directly (unlike the TS `ChatResult`, which only gets `steps` by collecting `"step"` events),
/// so the receiver is dropped immediately — a provider sending to a closed channel just treats
/// it as "nobody's listening", the same as a closed SSE stream.
async fn chat_ignoring_events(
    provider: &dyn Provider,
    history: &[ChatTurn],
    system_prompt: &str,
    tools: &dyn ToolRunner,
    session: Option<&str>,
) -> planner_agent::providers::Result<planner_agent::providers::ChatResult> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<ChatEvent>();
    drop(rx);
    provider
        .chat(history, system_prompt, tools, tx, session)
        .await
}

/// Builds the tools a question needs, bound to its account and free-to-play flag — one per
/// question, reused for its `before` messages and its `ask` (see [`run_once`]'s doc comment).
pub type ToolsFor =
    Arc<dyn Fn(&planner_agent::tools::ToolContext) -> Arc<dyn ToolRunner> + Send + Sync>;
