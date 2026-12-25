//! The parts of the ACP schema this client uses, parsed leniently: an
//! unknown update or a missing optional field never fails a session.

use serde_json::{Value, json};
use tokio::sync::oneshot;

/// What `initialize` told us about the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitializeResult {
    pub protocol_version: u64,
    /// The agent can reopen a session with `session/load` (replaying its history).
    pub load_session: bool,
    /// The agent can reopen a session with `session/resume` (no replay).
    pub resume_session: bool,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
}

/// Why a turn ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
    Other(String),
}

impl StopReason {
    pub fn from_wire(raw: &str) -> Self {
        match raw {
            "end_turn" => Self::EndTurn,
            "max_tokens" => Self::MaxTokens,
            "max_turn_requests" => Self::MaxTurnRequests,
            "refusal" => Self::Refusal,
            "cancelled" => Self::Cancelled,
            other => Self::Other(other.to_string()),
        }
    }
}

/// Something the agent sent that is not an answer.
#[derive(Debug)]
pub enum Incoming {
    Update {
        session_id: String,
        update: SessionUpdate,
    },
    PermissionRequest(PermissionRequest),
    /// The connection ended; nothing follows.
    Closed {
        reason: String,
    },
}

/// A `session/update` notification's payload.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionUpdate {
    /// Assistant text (text content only; images and the like are skipped).
    AgentMessageChunk {
        text: String,
    },
    /// Model reasoning text.
    AgentThoughtChunk {
        text: String,
    },
    ToolCall(ToolCall),
    ToolCallUpdate(ToolCallUpdate),
    Plan {
        entries: Vec<PlanEntry>,
    },
    /// The agent named the session.
    SessionInfo {
        title: Option<String>,
    },
    /// The session's settings catalog, in full (`config_option_update`).
    ConfigOptions(Vec<ConfigOption>),
    /// The permission mode changed (`current_mode_update`), e.g. when the
    /// agent leaves plan mode on its own.
    CurrentMode {
        mode_id: String,
    },
    /// How much of the context window the conversation fills (`usage_update`).
    Usage {
        used: u64,
        size: u64,
    },
    /// The slash commands the agent accepts, in full
    /// (`available_commands_update`). They are run by sending `/name args`
    /// as an ordinary prompt.
    AvailableCommands(Vec<AvailableCommand>),
    /// Any other update (`user_message_chunk`, ...).
    Other {
        kind: String,
    },
}

impl SessionUpdate {
    pub fn from_wire(update: &Value) -> Self {
        let kind = update["sessionUpdate"].as_str().unwrap_or("");
        let text = || content_text(&update["content"]);
        match kind {
            "agent_message_chunk" => Self::AgentMessageChunk { text: text() },
            "agent_thought_chunk" => Self::AgentThoughtChunk { text: text() },
            "tool_call" => Self::ToolCall(ToolCall::from_wire(update)),
            "tool_call_update" => Self::ToolCallUpdate(ToolCallUpdate::from_wire(update)),
            "plan" => Self::Plan {
                entries: update["entries"]
                    .as_array()
                    .map(|entries| {
                        entries
                            .iter()
                            .map(|e| PlanEntry {
                                content: e["content"].as_str().unwrap_or("").to_string(),
                                status: e["status"].as_str().unwrap_or("pending").to_string(),
                                priority: e["priority"].as_str().unwrap_or("medium").to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            "session_info_update" => Self::SessionInfo {
                title: update["title"].as_str().map(str::to_string),
            },
            "config_option_update" => Self::ConfigOptions(parse_config_options(update)),
            "current_mode_update" => match update["currentModeId"].as_str() {
                Some(mode) => Self::CurrentMode {
                    mode_id: mode.to_string(),
                },
                None => Self::Other { kind: kind.into() },
            },
            "usage_update" => Self::Usage {
                used: update["used"].as_u64().unwrap_or(0),
                size: update["size"].as_u64().unwrap_or(0),
            },
            "available_commands_update" => {
                Self::AvailableCommands(parse_available_commands(&update["availableCommands"]))
            }
            other => Self::Other {
                kind: other.to_string(),
            },
        }
    }
}

/// A slash command the agent offers (a built-in, or a skill or custom
/// command it reports the same way).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableCommand {
    /// Typed after the slash, without it.
    pub name: String,
    pub description: String,
    /// What to type after the name (`<instructions>`), when it takes input.
    pub hint: Option<String>,
}

/// `availableCommands`, leniently: nameless entries are skipped, and a name
/// listed twice (a built-in and a skill of that name) is one command, the
/// first listed, as both run as `/name`.
pub fn parse_available_commands(commands: &Value) -> Vec<AvailableCommand> {
    let mut out: Vec<AvailableCommand> = Vec::new();
    for c in commands.as_array().into_iter().flatten() {
        let Some(name) = c["name"]
            .as_str()
            .map(|n| n.trim().trim_start_matches('/'))
            .filter(|n| !n.is_empty())
        else {
            continue;
        };
        if out.iter().any(|known| known.name == name) {
            continue;
        }
        out.push(AvailableCommand {
            name: name.to_string(),
            description: c["description"].as_str().unwrap_or("").trim().to_string(),
            hint: c["input"]["hint"]
                .as_str()
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .map(str::to_string),
        });
    }
    out
}

/// One session setting the agent offers in `configOptions`: a choice from a
/// list (model, permission mode, effort, ...) or an on/off switch.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigOption {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// `mode`, `model`, `thought_level`, `model_config`, ... when given.
    pub category: Option<String>,
    pub value: ConfigValue,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConfigValue {
    Select {
        current: String,
        choices: Vec<ConfigChoice>,
    },
    Boolean(bool),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfigChoice {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

impl ConfigOption {
    /// Parses one option; `None` for a type this client does not know.
    pub fn from_wire(v: &Value) -> Option<Self> {
        let value = match v["type"].as_str()? {
            "select" => ConfigValue::Select {
                current: v["currentValue"].as_str().unwrap_or("").to_string(),
                choices: select_choices(&v["options"]),
            },
            "boolean" => ConfigValue::Boolean(v["currentValue"].as_bool().unwrap_or(false)),
            _ => return None,
        };
        Some(Self {
            id: v["id"].as_str()?.to_string(),
            name: v["name"].as_str().unwrap_or("").to_string(),
            description: v["description"].as_str().map(str::to_string),
            category: v["category"].as_str().map(str::to_string),
            value,
        })
    }

    /// The option in the wire shape (grouped choices come back flat).
    pub fn to_wire(&self) -> Value {
        let mut v = json!({ "id": self.id, "name": self.name });
        if let Some(d) = &self.description {
            v["description"] = json!(d);
        }
        if let Some(c) = &self.category {
            v["category"] = json!(c);
        }
        match &self.value {
            ConfigValue::Select { current, choices } => {
                v["type"] = json!("select");
                v["currentValue"] = json!(current);
                v["options"] = choices
                    .iter()
                    .map(|c| {
                        let mut o = json!({ "value": c.value, "name": c.name });
                        if let Some(d) = &c.description {
                            o["description"] = json!(d);
                        }
                        o
                    })
                    .collect();
            }
            ConfigValue::Boolean(on) => {
                v["type"] = json!("boolean");
                v["currentValue"] = json!(on);
            }
        }
        v
    }

    /// The current choice of a select option.
    pub fn current(&self) -> Option<&str> {
        match &self.value {
            ConfigValue::Select { current, .. } => Some(current),
            ConfigValue::Boolean(_) => None,
        }
    }

    /// The choices of a select option (empty for a switch).
    pub fn choices(&self) -> &[ConfigChoice] {
        match &self.value {
            ConfigValue::Select { choices, .. } => choices,
            ConfigValue::Boolean(_) => &[],
        }
    }
}

/// A select's choices, with groups (`{group, name, options}`) flattened.
fn select_choices(options: &Value) -> Vec<ConfigChoice> {
    let mut out = Vec::new();
    for o in options.as_array().into_iter().flatten() {
        if o["options"].is_array() {
            out.extend(select_choices(&o["options"]));
        } else if let Some(value) = o["value"].as_str() {
            out.push(ConfigChoice {
                value: value.to_string(),
                name: o["name"].as_str().unwrap_or(value).to_string(),
                description: o["description"].as_str().map(str::to_string),
            });
        }
    }
    out
}

/// The `configOptions` of a response or update; unknown types are skipped.
pub fn parse_config_options(container: &Value) -> Vec<ConfigOption> {
    container["configOptions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(ConfigOption::from_wire)
        .collect()
}

/// What the user sends for one turn: text and any images.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub images: Vec<PromptImage>,
    /// A note for the agent beside the message, never part of its text
    /// (`_meta.orc.context`; only our Claude Code driver reads it).
    pub context: Option<String>,
}

/// An image in a prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptImage {
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
    pub mime_type: String,
    /// The image, base64-encoded.
    pub data: String,
}

impl Prompt {
    /// A prompt of text alone.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// The prompt's ACP content blocks: the images, then the text (left out
    /// when empty and there are images).
    pub fn to_wire(&self) -> Value {
        let mut blocks: Vec<Value> = self
            .images
            .iter()
            .map(|i| json!({ "type": "image", "mimeType": i.mime_type, "data": i.data }))
            .collect();
        if !self.text.is_empty() || blocks.is_empty() {
            blocks.push(json!({ "type": "text", "text": self.text }));
        }
        Value::Array(blocks)
    }
}

/// What `session/new` answered.
#[derive(Debug, Clone, PartialEq)]
pub struct NewSession {
    pub session_id: String,
    pub config_options: Vec<ConfigOption>,
}

/// The text of a content block (`{"type":"text","text":...}`); empty otherwise.
fn content_text(content: &Value) -> String {
    if content["type"] == "text" {
        content["text"].as_str().unwrap_or("").to_string()
    } else {
        String::new()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanEntry {
    pub content: String,
    /// `pending`, `in_progress` or `completed`.
    pub status: String,
    /// `high`, `medium` or `low`.
    pub priority: String,
}

/// A new tool call.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub tool_call_id: String,
    pub title: String,
    /// `read`, `edit`, `delete`, `move`, `search`, `execute`, `think`, `fetch`, `switch_mode` or `other`.
    pub kind: Option<String>,
    /// `pending`, `in_progress`, `completed` or `failed`.
    pub status: Option<String>,
    /// Text from the tool call's content blocks.
    pub text: String,
    pub raw_input: Option<Value>,
    /// File paths the tool touches.
    pub locations: Vec<String>,
    /// The file edits it reports (`diff` content blocks).
    pub diffs: Vec<FileDiff>,
}

/// One file edit a tool call reports: the file's text before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    /// `None` for a file the edit created.
    pub old_text: Option<String>,
    pub new_text: String,
}

impl FileDiff {
    fn from_wire(block: &Value) -> Option<Self> {
        Some(Self {
            path: block["path"]
                .as_str()
                .filter(|p| !p.is_empty())?
                .to_string(),
            old_text: block["oldText"].as_str().map(str::to_string),
            new_text: block["newText"].as_str().unwrap_or("").to_string(),
        })
    }
}

impl ToolCall {
    pub fn from_wire(v: &Value) -> Self {
        let update = ToolCallUpdate::from_wire(v);
        Self {
            tool_call_id: update.tool_call_id,
            title: update.title.unwrap_or_default(),
            kind: update.kind,
            status: update.status,
            text: update.text.unwrap_or_default(),
            raw_input: update.raw_input,
            locations: update.locations.unwrap_or_default(),
            diffs: update.diffs.unwrap_or_default(),
        }
    }
}

/// A change to a tool call; absent fields are unchanged.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolCallUpdate {
    pub tool_call_id: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub text: Option<String>,
    pub raw_input: Option<Value>,
    pub locations: Option<Vec<String>>,
    /// The file edits in its content, when its content has any. Content
    /// without one leaves the edits already reported alone.
    pub diffs: Option<Vec<FileDiff>>,
}

impl ToolCallUpdate {
    pub fn from_wire(v: &Value) -> Self {
        let string = |key: &str| v[key].as_str().map(str::to_string);
        let text = v["content"].as_array().map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| match block["type"].as_str() {
                    Some("content") => Some(content_text(&block["content"])),
                    Some("diff") => block["path"]
                        .as_str()
                        .filter(|p| !p.is_empty())
                        .map(|p| format!("Edited {p}")),
                    _ => None,
                })
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        });
        Self {
            tool_call_id: string("toolCallId").unwrap_or_default(),
            title: string("title"),
            kind: string("kind"),
            status: string("status"),
            text,
            raw_input: v.get("rawInput").filter(|r| !r.is_null()).cloned(),
            locations: v["locations"].as_array().map(|locations| {
                locations
                    .iter()
                    .filter_map(|l| l["path"].as_str().map(str::to_string))
                    .collect()
            }),
            diffs: v["content"]
                .as_array()
                .map(|blocks| {
                    blocks
                        .iter()
                        .filter(|b| b["type"] == "diff")
                        .filter_map(FileDiff::from_wire)
                        .collect::<Vec<_>>()
                })
                .filter(|diffs| !diffs.is_empty()),
        }
    }
}

/// One choice the agent offers for a permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    /// `allow_once`, `allow_always`, `reject_once` or `reject_always`.
    pub kind: String,
}

impl PermissionOption {
    pub fn from_wire(v: &Value) -> Option<Self> {
        Some(Self {
            option_id: v["optionId"].as_str()?.to_string(),
            name: v["name"].as_str().unwrap_or("").to_string(),
            kind: v["kind"].as_str().unwrap_or("").to_string(),
        })
    }
}

/// The user's answer to a permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionOutcome {
    Selected(String),
    /// An option chosen with the answers to the request's questions
    /// ([`PermissionRequest::questions`]): orc's extension, sent back as the
    /// outcome's `_meta.orc.answers`.
    Answered {
        option_id: String,
        answers: Value,
    },
    /// The turn was cancelled before the user chose.
    Cancelled,
}

impl PermissionOutcome {
    pub(crate) fn to_wire(&self) -> Value {
        match self {
            Self::Selected(option_id) => {
                json!({ "outcome": { "outcome": "selected", "optionId": option_id } })
            }
            Self::Answered { option_id, answers } => json!({ "outcome": {
                "outcome": "selected", "optionId": option_id,
                "_meta": { "orc": { "answers": answers } },
            } }),
            Self::Cancelled => json!({ "outcome": { "outcome": "cancelled" } }),
        }
    }
}

/// The questions a permission request carries, when the agent asks the user
/// to choose answers rather than to allow a tool (orc's extension: the
/// request's `_meta.orc.questions`, Claude Code's `AskUserQuestion` input).
pub fn questions_from_wire(params: &Value) -> Option<Value> {
    params["_meta"]["orc"]["questions"]
        .as_array()
        .filter(|q| !q.is_empty())
        .map(|q| Value::Array(q.clone()))
}

/// The tool a permission request is about, by the agent's own name for it
/// (orc's extension: the request's `_meta.orc.tool`).
pub fn tool_from_wire(params: &Value) -> Option<String> {
    params["_meta"]["orc"]["tool"]
        .as_str()
        .filter(|tool| !tool.is_empty())
        .map(str::to_string)
}

/// The agent asks before running a tool. Answer with [`PermissionRequest::respond`];
/// dropping it answers "cancelled".
#[derive(Debug)]
pub struct PermissionRequest {
    pub session_id: String,
    pub tool_call: ToolCallUpdate,
    pub options: Vec<PermissionOption>,
    /// Questions to answer with [`PermissionOutcome::Answered`] (see [`questions_from_wire`]).
    pub questions: Option<Value>,
    /// See [`tool_from_wire`].
    pub tool: Option<String>,
    pub(crate) responder: oneshot::Sender<PermissionOutcome>,
}

impl PermissionRequest {
    pub fn respond(self, outcome: PermissionOutcome) {
        let _ = self.responder.send(outcome);
    }

    /// Splits off the responder, so the request's facts can be stored while
    /// the answer waits for the user.
    pub fn into_parts(self) -> (PermissionRequestFacts, PermissionResponder) {
        (
            PermissionRequestFacts {
                session_id: self.session_id,
                tool_call: self.tool_call,
                options: self.options,
                questions: self.questions,
                tool: self.tool,
            },
            PermissionResponder(self.responder),
        )
    }
}

#[derive(Debug, Clone)]
pub struct PermissionRequestFacts {
    pub session_id: String,
    pub tool_call: ToolCallUpdate,
    pub options: Vec<PermissionOption>,
    pub questions: Option<Value>,
    pub tool: Option<String>,
}

/// Answers one permission request. Dropping it answers "cancelled".
#[derive(Debug)]
pub struct PermissionResponder(oneshot::Sender<PermissionOutcome>);

impl PermissionResponder {
    pub fn respond(self, outcome: PermissionOutcome) {
        let _ = self.0.send(outcome);
    }
}
