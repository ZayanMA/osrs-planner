//! Port of `backend/src/chats.ts`: chats saved one file each under `data/chats`.
//!
//! A chat is kept as the JSON object it is on disk (`id`, `title`, `username`, `provider`,
//! `session`, `createdAt`, `updatedAt`, `messages`, in the order they were first set), so saving
//! one writes exactly what the TS backend would. Each stored message is `{ role, content, steps?,
//! error?, createdAt }`; failed replies (`error: true`) are kept for the player to see but never
//! sent back to the model.

use crate::js::{self, Obj};
use crate::{Result, StateContext, StateError};
use regex::Regex;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::LazyLock;

static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9a-f-]{36}$").unwrap());

/// A chat as stored: see the module docs for its fields.
pub type Chat = Obj;
/// A chat without its messages.
pub type ChatSummary = Obj;

fn dir(ctx: &StateContext) -> PathBuf {
    ctx.data_dir.join("chats")
}

fn file_for(ctx: &StateContext, id: &str) -> Result<PathBuf> {
    // Ids come from URLs, so only accept our own UUID format before touching the filesystem.
    if !ID.is_match(id) {
        return Err(StateError::InvalidId("Invalid chat id"));
    }
    Ok(dir(ctx).join(format!("{id}.json")))
}

fn updated_at(o: &Obj) -> &str {
    js::get_str(o, "updatedAt").unwrap_or("")
}

/// Every chat without its messages, most recently changed first.
pub fn list_chats(ctx: &StateContext) -> Result<Vec<ChatSummary>> {
    let dir = dir(ctx);
    std::fs::create_dir_all(&dir)?;
    let mut chats: Vec<ChatSummary> = js::read_dir_sorted(&dir)?
        .into_iter()
        .filter(|f| f.ends_with(".json"))
        .filter_map(|f| {
            // Skip a corrupt file rather than failing the whole list.
            let text = std::fs::read_to_string(dir.join(f)).ok()?;
            let Ok(Value::Object(mut chat)) = serde_json::from_str::<Value>(&text) else {
                return None;
            };
            js::delete(&mut chat, "messages");
            Some(chat)
        })
        .collect();
    chats.sort_by(|a, b| updated_at(b).cmp(updated_at(a)));
    Ok(chats)
}

pub fn get_chat(ctx: &StateContext, id: &str) -> Result<Option<Chat>> {
    let file = file_for(ctx, id)?;
    match std::fs::read_to_string(&file) {
        Ok(text) => match serde_json::from_str::<Value>(&text)? {
            Value::Object(chat) => Ok(Some(chat)),
            _ => Err(StateError::other("Chat file isn't an object")),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

pub fn save_chat(ctx: &StateContext, chat: &Chat) -> Result<()> {
    let id = js::get_str(chat, "id").unwrap_or("");
    let file = file_for(ctx, id)?;
    ctx.write_file(&file, &Value::Object(chat.clone()))
}

pub fn create_chat(ctx: &StateContext, username: Option<&str>) -> Result<Chat> {
    let now = js::now_iso();
    let mut chat = Obj::new();
    chat.insert("id".into(), json!(js::random_uuid()));
    chat.insert("title".into(), json!("New chat"));
    if let Some(u) = username {
        chat.insert("username".into(), json!(u));
    }
    chat.insert("createdAt".into(), json!(now));
    chat.insert("updatedAt".into(), json!(now));
    chat.insert("messages".into(), json!([]));
    save_chat(ctx, &chat)?;
    Ok(chat)
}

pub fn delete_chat(ctx: &StateContext, id: &str) -> Result<bool> {
    let file = file_for(ctx, id)?;
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

/// A chat's title from its first message: one line, at most 48 characters.
pub fn title_from(text: &str) -> String {
    let collapsed = js::collapse_spaces(text);
    let one_line = js::trim(&collapsed);
    if js::len16(one_line) > 48 {
        format!("{}…", js::trim_end(js::slice16(one_line, 47)))
    } else {
        one_line.to_string()
    }
}

/// The session a chat keeps with its provider: `{ provider, id, covers }`.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatSession {
    pub provider: String,
    pub id: String,
    /// How many of the chat's messages (failed replies left out) the session has seen.
    pub covers: f64,
}

pub fn session_of(chat: &Chat) -> Option<ChatSession> {
    let s = chat.get("session")?.as_object()?;
    Some(ChatSession {
        provider: js::get_str(s, "provider")?.to_string(),
        id: js::get_str(s, "id")?.to_string(),
        covers: js::to_f64(s.get("covers")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_one_short_line() {
        assert_eq!(title_from("  hello\n\tworld  "), "hello world");
        let long = "word ".repeat(20);
        let t = title_from(&long);
        assert!(t.ends_with('…'));
        assert_eq!(js::len16(&t), 48);
    }
}
