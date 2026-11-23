//! `POST /api/chats/:id/messages` (#87): sends a message to a provider and streams the reply as
//! newline-delimited JSON (live events while it's written, then `{ type: "done", chat }`). The
//! reply runs in a spawned task, so it still finishes and saves if the browser goes away.
//!
//! What the route needs from the agent side comes in through [`ChatHooks`] on `AppState`: the
//! providers, and per chat the tools to offer and the system prompt.

use crate::AppState;
use crate::state_routes::{JsBody, error, fail};
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use planner_agent::providers::{ChatEvent, ChatTurn, Provider, Role};
use planner_agent::tool_api::ToolRunner;
use planner_state::zod::{self, Z, object, string};
use planner_state::{chats, js, quests};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};

/// What the conversation a tool runs in knows (`tools.ts`'s `ToolContext`); the one definition
/// for the whole backend, built here per message and bound into the tool registry and prompt
/// through [`ChatHooks`]'s `tools`/`system_prompt` hooks.
pub use planner_agent::tools::ToolContext;

/// Builds the tools offered for one chat message.
pub type ToolsFor = Arc<dyn Fn(&ToolContext) -> Arc<dyn ToolRunner> + Send + Sync>;
/// Builds the system prompt for one chat message (`prompt.ts`'s `systemPrompt(context)`).
pub type SystemPrompt = Arc<dyn Fn(&ToolContext) -> String + Send + Sync>;

pub struct ChatHooks {
    /// In `providers/index.ts`'s order, which is also the order zod lists them in a 400.
    pub providers: Vec<Arc<dyn Provider>>,
    pub tools: ToolsFor,
    pub system_prompt: SystemPrompt,
    /// Chats still answering a message (`inFlight`).
    in_flight: Mutex<HashSet<String>>,
}

impl ChatHooks {
    pub fn new(
        providers: Vec<Arc<dyn Provider>>,
        tools: ToolsFor,
        system_prompt: SystemPrompt,
    ) -> Self {
        Self {
            providers,
            tools,
            system_prompt,
            in_flight: Mutex::new(HashSet::new()),
        }
    }

    /// The real providers (Claude Code first, in `providers/index.ts`'s order), the tool
    /// registry bound fresh per message from the `ToolContext` the chat route builds, and
    /// `prompt::system_prompt` with the local wiki's real `mirrorAvailable()`.
    pub fn standard(
        config: &planner_core::config::Config,
        settings: Arc<planner_core::settings::SettingsStore>,
        osrs: Arc<planner_osrs::OsrsContext>,
        state: Arc<planner_state::StateContext>,
    ) -> Self {
        use planner_agent::providers::anthropic::AnthropicProvider;
        use planner_agent::providers::claude_code::ClaudeCodeProvider;
        use planner_agent::providers::ollama::OllamaProvider;
        let providers: Vec<Arc<dyn Provider>> = vec![
            Arc::new(ClaudeCodeProvider::new(config, settings.clone())),
            Arc::new(AnthropicProvider::new(config, settings)),
            Arc::new(OllamaProvider::new(
                config.ollama_url.clone(),
                config.ollama_model.clone(),
            )),
        ];

        // The registry needs its own `LocalWiki` (the one `planner_wiki` exposes read_wiki/
        // mirror_available on; `StateContext`'s own wrapper is quests.ts's superset of it, not a
        // substitute) over the same `data/wiki` folder `StateContext` already reads.
        let wiki_dir = config.data_dir.join("wiki");
        let wiki_db_path = planner_wiki::db_path(&wiki_dir);
        let local_wiki = Arc::new(planner_wiki::LocalWiki::new(wiki_dir, wiki_db_path.clone()));
        let hiscores_base_url = config.external_apis.hiscores_base_url.clone();
        let wiki_base_url = config.external_apis.wiki_base_url.clone();
        let state_for_tools = state.clone();
        let tools: ToolsFor = Arc::new(move |ctx: &ToolContext| {
            Arc::new(
                planner_agent::tools::ToolRegistry::new(
                    osrs.clone(),
                    local_wiki.clone(),
                    wiki_db_path.clone(),
                    hiscores_base_url.clone(),
                    wiki_base_url.clone(),
                    state_for_tools.clone(),
                    ctx.clone(),
                )
                .expect("every tool's description is under the Claude Code cutoff"),
            ) as Arc<dyn ToolRunner>
        });
        let prompt: SystemPrompt = Arc::new(move |ctx: &ToolContext| {
            planner_agent::prompt::system_prompt(
                &planner_agent::prompt::PromptContext {
                    username: ctx.username.clone(),
                    free_to_play: ctx.free_to_play,
                },
                state.wiki().mirror_available(),
            )
        });
        Self::new(providers, tools, prompt)
    }

    pub fn provider(&self, id: &str) -> Option<&Arc<dyn Provider>> {
        self.providers.iter().find(|p| p.id() == id)
    }
}

/// How many earlier messages are sent to the model with each new one.
const HISTORY_LIMIT: usize = 40;

fn send_body(hooks: &ChatHooks) -> Z {
    object(vec![
        (
            "provider",
            Z::Enum(hooks.providers.iter().map(|p| p.id().to_string()).collect()),
        ),
        ("username", string().max(12).z().optional()),
        ("content", string().trim().min(1).max(20_000).z()),
        // Sent from the chat docked beside a quest's guide or a group: the model is told what's open.
        ("quest", string().trim().min(1).max(200).z().optional()),
        ("group", string().max(80).z().optional()),
    ])
}

/// Takes a chat out of `inFlight` however its reply ends.
struct InFlight(Arc<ChatHooks>, String);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.in_flight.lock().unwrap().remove(&self.1);
    }
}

fn message(role: &str, content: &str, now: &str) -> Value {
    json!({ "role": role, "content": content, "createdAt": now })
}

pub async fn send_message(
    State(app): State<AppState>,
    Path(id): Path<String>,
    JsBody(body): JsBody,
) -> Response {
    let body = match zod::parse(&send_body(&app.chat), body.as_ref()) {
        Ok(b) => b,
        Err(err) => return error(StatusCode::BAD_REQUEST, err.message()),
    };
    let mut chat = match chats::get_chat(&app.state, &id) {
        Ok(Some(c)) => c,
        Ok(None) => return error(StatusCode::NOT_FOUND, "Chat not found"),
        Err(err) => return fail(err),
    };
    let chat_id = js::get_str(&chat, "id").unwrap_or_default().to_string();
    if !app.chat.in_flight.lock().unwrap().insert(chat_id.clone()) {
        return error(
            StatusCode::CONFLICT,
            "Still answering the previous message in this chat.",
        );
    }
    let guard = InFlight(app.chat.clone(), chat_id.clone());

    let field = |k: &str| body.get(k).and_then(Value::as_str).map(str::to_string);
    let provider_id = field("provider").unwrap_or_default();
    let content = field("content").unwrap_or_default();
    let username = field("username")
        .filter(|u| !u.is_empty())
        .or_else(|| js::get_str(&chat, "username").map(str::to_string));

    // A chat docked beside a quest is already named after it.
    let empty = chat
        .get("messages")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    if empty && js::get_str(&chat, "title") == Some("New chat") {
        chat.insert("title".into(), json!(chats::title_from(&content)));
    }
    if !chat.get("messages").is_some_and(Value::is_array) {
        chat.insert("messages".into(), json!([]));
    }
    chat["messages"]
        .as_array_mut()
        .unwrap()
        .push(message("user", &content, &js::now_iso()));
    js::set_opt(&mut chat, "username", username.clone().map(Value::from));
    chat.insert("provider".into(), json!(provider_id));
    chat.insert("updatedAt".into(), json!(js::now_iso()));
    if let Err(err) = chats::save_chat(&app.state, &chat) {
        return fail(err);
    }

    // The reply streams as newline-delimited JSON: live events while it's written, then
    // { type: "done", chat }. If the browser goes away, the reply still finishes and saves.
    let (lines, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let quest = field("quest");
    let group = field("group").filter(|g| !g.is_empty());
    tokio::spawn(async move {
        let _guard = guard;
        let provider = app
            .chat
            .provider(&provider_id)
            .cloned()
            .expect("checked by the provider enum");
        let result = answer(
            &app,
            &mut chat,
            provider.as_ref(),
            &content,
            username,
            quest,
            group,
            &lines,
        )
        .await;
        let now = js::now_iso();
        let messages = chat["messages"].as_array_mut().unwrap();
        match result {
            Ok(()) => {}
            Err(err) => {
                tracing::error!("[chat:{provider_id}] {err}");
                messages.push(
                    json!({ "role": "assistant", "content": err, "error": true, "createdAt": now }),
                );
            }
        }
        chat.insert("updatedAt".into(), json!(js::now_iso()));
        if let Err(err) = chats::save_chat(&app.state, &chat) {
            tracing::error!("[chat:{provider_id}] couldn't save the chat: {err}");
        }
        let _ = lines.send(js::stringify(&json!({ "type": "done", "chat": chat })));
    });

    let stream = tokio_stream::StreamExt::map(
        tokio_stream::wrappers::UnboundedReceiverStream::new(rx),
        |line| Ok::<_, Infallible>(Bytes::from(format!("{line}\n"))),
    );
    (
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "no-cache"),
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

/// Asks the provider and adds its reply to the chat; Err is the message to save as a failed reply.
#[allow(clippy::too_many_arguments)]
async fn answer(
    app: &AppState,
    chat: &mut chats::Chat,
    provider: &dyn Provider,
    content: &str,
    username: Option<String>,
    quest: Option<String>,
    group: Option<String>,
    lines: &tokio::sync::mpsc::UnboundedSender<String>,
) -> Result<(), String> {
    let kept: Vec<Value> = chat["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| !js::truthy(m.get("error")))
        .cloned()
        .collect();
    let mut history: Vec<ChatTurn> = kept[kept.len().saturating_sub(HISTORY_LIMIT)..]
        .iter()
        .map(|m| ChatTurn {
            role: if m.get("role").and_then(Value::as_str) == Some("assistant") {
                Role::Assistant
            } else {
                Role::User
            },
            content: js::template(m.get("content")),
        })
        .collect();
    // Beside the quest guide: say which quest and step are open, with this message only, so it's never stale.
    let target = match (quest, group) {
        (Some(q), _) => Some(quests::ChatTarget::Quest(q)),
        (None, Some(g)) => Some(quests::ChatTarget::Group(g)),
        _ => None,
    };
    if let (Some(target), Some(u)) = (&target, &username)
        && let Ok(Some(focus)) = quests::chat_focus(&app.state, u, target).await
        && let Some(last) = history.last_mut()
    {
        *last = ChatTurn {
            role: Role::User,
            content: format!("{focus}\n\n{content}"),
        };
    }
    // Resume only if that session saw every earlier message; otherwise it would miss some.
    let old = chats::session_of(chat);
    let session = old
        .as_ref()
        .filter(|s| s.provider == provider.id() && s.covers == (kept.len() as f64 - 1.0))
        .map(|s| s.id.clone());
    let free_to_play = app.settings.get().map_err(|e| e.to_string())?.free_to_play;
    let context = ToolContext {
        username,
        chat_id: js::get_str(chat, "id").map(str::to_string),
        free_to_play,
    };
    let tools = (app.chat.tools)(&context);
    let prompt = (app.chat.system_prompt)(&context);

    let (emit, mut events) = tokio::sync::mpsc::unbounded_channel::<ChatEvent>();
    let forward_lines = lines.clone();
    let forward = tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if let Ok(line) = serde_json::to_string(&event) {
                // A closed stream (the browser went away) just means nobody's listening.
                let _ = forward_lines.send(line);
            }
        }
    });
    let result = provider
        .chat(&history, &prompt, tools.as_ref(), emit, session.as_deref())
        .await;
    // Every live event goes out before the reply is saved and "done" is sent.
    let _ = forward.await;
    let result = result.map_err(|e| e.to_string())?;

    let steps = serde_json::to_value(&result.steps).map_err(|e| e.to_string())?;
    chat["messages"].as_array_mut().unwrap().push(json!({
        "role": "assistant", "content": result.reply, "steps": steps, "createdAt": js::now_iso(),
    }));
    if let Some(s) = &old
        && Some(&s.id) != result.session.as_ref()
        && let Some(p) = app.chat.provider(&s.provider)
    {
        p.forget_session(&s.id).await.map_err(|e| e.to_string())?;
    }
    js::set_opt(
        chat,
        "session",
        result
            .session
            .map(|id| json!({ "provider": provider.id(), "id": id, "covers": kept.len() + 1 })),
    );
    Ok(())
}

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
