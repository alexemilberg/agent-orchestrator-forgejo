//! What a bot remembers: short notes it carries into every conversation and
//! task, which the user can read and change.
//!
//! - `GET/POST /api/v1/bots/{id}/memories`
//! - `PATCH/DELETE /api/v1/bots/{id}/memories/{memoryId}`
//!
//! They stand at the end of the bot's instructions ([`crate::bots::persona`]),
//! which its agent reads when it starts. A bot that remembers something knows
//! it already, so its agent goes on as it is; when the user changes the
//! memory, the agent is started again to hear of it.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use chrono::Utc;
use orc_store::bots::{self as store, MemoryRecord};
use orc_store::sessions::{self, SessionPatch};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::bots::{Bots, event, internal, line, not_found, persona, tool};
use crate::envelope::ApiError;

/// The longest single memory.
const MAX_MEMORY: usize = 500;
/// How long all of a bot's memory can be: its agent reads it every time.
const MAX_MEMORIES: usize = 6_000;

#[derive(Debug, Deserialize)]
pub struct MemoryInput {
    #[serde(default)]
    pub text: String,
}

/// What to do to a bot's memory.
enum Change {
    Add(String),
    Replace(i64, String),
    Remove(i64),
}

fn memory_view(m: &MemoryRecord) -> Value {
    json!({ "id": m.id, "text": m.text, "createdAt": m.created_at, "updatedAt": m.updated_at })
}

fn unknown_memory() -> ApiError {
    ApiError::not_found("MEMORY_NOT_FOUND", "This bot has no such memory")
}

/// One line: a memory must not look like more than one, or like instructions
/// that stand on their own.
fn check(text: &str) -> Result<String, ApiError> {
    let text = line(text, "memory", MAX_MEMORY)?;
    if text.is_empty() {
        return Err(ApiError::bad_request(
            "MEMORY_TEXT_REQUIRED",
            "Say what to remember.",
        ));
    }
    Ok(text)
}

/// A memory's number, as a bot writes it: `12`, `#12` or `12.`.
fn number(text: &str) -> Option<i64> {
    text.trim()
        .trim_start_matches('#')
        .trim_end_matches('.')
        .parse()
        .ok()
}

impl Bots {
    pub async fn memories(&self, id: &str) -> Result<Vec<MemoryRecord>, ApiError> {
        self.load(id).await?;
        let id = id.to_string();
        self.store
            .read(move |c| store::memories(c, &id))
            .await
            .map_err(internal)
    }

    /// Changes the memory, and what the bot's agent is told when it next
    /// starts. Returns the id of the memory it was about.
    async fn change_memory(&self, bot: &str, change: Change) -> Result<i64, ApiError> {
        let bot = bot.to_string();
        let (done, _) = self
            .store
            .write(move |c| {
                let (Some(record), Some(session)) = (store::get(c, &bot)?, sessions::get(c, &bot)?)
                else {
                    return Ok((Err(not_found()), Vec::new()));
                };
                let mut memories = store::memories(c, &bot)?;
                let now = Utc::now();
                let id = match &change {
                    Change::Replace(id, _) | Change::Remove(id) => {
                        if !memories.iter().any(|m| m.id == *id) {
                            return Ok((Err(unknown_memory()), Vec::new()));
                        }
                        *id
                    }
                    Change::Add(_) => 0,
                };
                if let Change::Add(text) | Change::Replace(_, text) = &change {
                    // Said twice, it is still one thing to remember.
                    if let Some(same) = memories.iter().find(|m| m.text == *text && id == 0) {
                        return Ok((Ok(same.id), Vec::new()));
                    }
                    let others = memories.iter().filter(|m| m.id != id);
                    let length: usize = others.map(|m| m.text.chars().count()).sum();
                    if length + text.chars().count() > MAX_MEMORIES {
                        let full = ApiError::conflict(
                            "MEMORY_FULL",
                            "The memory is full. Remove or shorten something first.",
                        );
                        return Ok((Err(full), Vec::new()));
                    }
                }
                let id = match change {
                    Change::Add(text) => store::insert_memory(c, &bot, &text, now)?,
                    Change::Replace(id, text) => {
                        store::update_memory(c, &bot, id, &text, now)?;
                        id
                    }
                    Change::Remove(id) => {
                        store::delete_memory(c, &bot, id)?;
                        id
                    }
                };
                memories = store::memories(c, &bot)?;
                let patch = SessionPatch {
                    instructions: Some(persona(&session.display_name, &record, &memories)),
                    ..Default::default()
                };
                sessions::update(c, &bot, &patch, now)?;
                Ok((Ok(id), vec![event("bot_updated", &bot)]))
            })
            .await
            .map_err(internal)?;
        done
    }

    /// The user's change: the bot's agent hears of it.
    async fn edit_memory(&self, bot: &str, change: Change) -> Result<Option<Value>, ApiError> {
        let id = self.change_memory(bot, change).await?;
        self.sessions.relaunch(bot).await?;
        let memories = self.memories(bot).await?;
        Ok(memories.iter().find(|m| m.id == id).map(memory_view))
    }

    // ── The bot's tools ─────────────────────────────────────────────────────

    pub(crate) async fn remember(
        &self,
        bot: &str,
        text: &str,
        replaces: &str,
    ) -> Result<String, ApiError> {
        let text = check(text)?;
        let change = if replaces.trim().is_empty() {
            Change::Add(text)
        } else {
            match number(replaces) {
                Some(id) => Change::Replace(id, text),
                None => return Err(self.which_memory(bot).await),
            }
        };
        match self.change_memory(bot, change).await {
            Ok(id) => Ok(format!("Remembered as number {id}.")),
            Err(e) if e.code == "MEMORY_NOT_FOUND" => Err(self.which_memory(bot).await),
            Err(e) => Err(e),
        }
    }

    pub(crate) async fn forget(&self, bot: &str, memory: &str) -> Result<String, ApiError> {
        let Some(id) = number(memory) else {
            return Err(self.which_memory(bot).await);
        };
        match self.change_memory(bot, Change::Remove(id)).await {
            Ok(_) => Ok(format!("Forgot number {id}.")),
            Err(e) if e.code == "MEMORY_NOT_FOUND" => Err(self.which_memory(bot).await),
            Err(e) => Err(e),
        }
    }

    /// There is no such memory; these there are.
    async fn which_memory(&self, bot: &str) -> ApiError {
        let mut error = unknown_memory();
        match self.memories(bot).await {
            Ok(memories) if memories.is_empty() => {
                error.message = "You remember nothing yet.".into();
            }
            Ok(memories) => {
                error.message = "There is no memory with that number. You remember:".into();
                for m in memories {
                    error.message.push_str(&format!("\n{}. {}", m.id, m.text));
                }
            }
            Err(e) => return e,
        }
        error
    }
}

/// A bot's tools for its memory.
pub fn tools() -> Vec<Value> {
    vec![
        tool(
            "remember",
            "Keep something for good: you know it in every later conversation, and so do your tasks. \
             For lasting facts and wishes the user told you, one short sentence each. The user can \
             read and change what you remember.",
            &[
                (
                    "text",
                    "What to remember, understandable on its own, at most 500 characters.",
                    true,
                ),
                (
                    "replaces",
                    "The number of a memory this takes the place of, when it is out of date.",
                    false,
                ),
            ],
        ),
        tool(
            "forget",
            "Remove something you remember, when it is no longer true or the user asks.",
            &[("memory", "The memory's number.", true)],
        ),
    ]
}

// ── HTTP handlers ───────────────────────────────────────────────────────────

fn parse(body: &Bytes) -> Result<String, ApiError> {
    let input: MemoryInput =
        serde_json::from_slice(body).map_err(|e| ApiError::invalid_json(&e))?;
    check(&input.text)
}

pub async fn list_handler(
    State(s): State<Arc<Bots>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    let memories: Vec<Value> = s.memories(&id).await?.iter().map(memory_view).collect();
    Ok(Json(json!({ "memories": memories })))
}

pub async fn create_handler(
    State(s): State<Arc<Bots>>,
    UrlPath(id): UrlPath<String>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let memory = s.edit_memory(&id, Change::Add(parse(&body)?)).await?;
    Ok((StatusCode::CREATED, Json(json!({ "memory": memory }))))
}

pub async fn patch_handler(
    State(s): State<Arc<Bots>>,
    UrlPath((id, memory)): UrlPath<(String, i64)>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let change = Change::Replace(memory, parse(&body)?);
    Ok(Json(json!({ "memory": s.edit_memory(&id, change).await? })))
}

pub async fn delete_handler(
    State(s): State<Arc<Bots>>,
    UrlPath((id, memory)): UrlPath<(String, i64)>,
) -> Result<Json<Value>, ApiError> {
    s.edit_memory(&id, Change::Remove(memory)).await?;
    Ok(Json(json!({ "ok": true, "memoryId": memory })))
}
