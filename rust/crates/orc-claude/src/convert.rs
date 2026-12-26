//! Claude Code's stream-json messages as ACP `session/update`s.
//!
//! Text and thinking stream from `stream_event` deltas (we ask for partial
//! messages); the consolidated `assistant` message that follows adds only
//! what did not stream, plus its tool calls with their complete input. A
//! `user` message carries tool results. Tool calls are announced when their
//! block starts (`pending`, little input yet) and refined from the
//! consolidated message, as `claude-agent-acp` does.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::tools;
use crate::web::Pages;

/// The context window assumed until Claude Code says otherwise.
pub const DEFAULT_CONTEXT_WINDOW: u64 = 200_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Text,
    Thinking,
}

#[derive(Debug)]
struct Streamed {
    index: u64,
    kind: BlockKind,
    text: String,
}

/// Token counts of the latest main-thread model response.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Usage {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_creation: u64,
}

impl Usage {
    fn from_wire(v: &Value, prev: Usage) -> Self {
        let n = |key: &str, fallback: u64| v[key].as_u64().unwrap_or(fallback);
        Usage {
            input: n("input_tokens", prev.input),
            output: n("output_tokens", prev.output),
            cache_read: n("cache_read_input_tokens", prev.cache_read),
            cache_creation: n("cache_creation_input_tokens", prev.cache_creation),
        }
    }

    /// Context occupancy after the response: input (cached or not) plus output.
    fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_creation
    }
}

/// One session's conversion state.
#[derive(Debug)]
pub struct Converter {
    cwd: PathBuf,
    /// Tool uses seen and not yet answered: name and input.
    tool_uses: HashMap<String, (String, Value)>,
    /// Tool calls already announced with `tool_call`.
    emitted: HashSet<String>,
    /// Text and thinking streamed for the current main-thread message.
    streamed: Vec<Streamed>,
    usage: Usage,
    last_total: Option<u64>,
    context_window: u64,
    /// The window came from Claude Code itself, not a guess.
    window_known: bool,
    model: Option<String>,
    /// Assistant text reached the client this turn.
    pub delivered_text: bool,
    /// The task list (`TaskCreate`, `TaskUpdate`, `TaskList`), in order.
    tasks: Vec<(String, Task)>,
    /// Claude Code entered plan mode (`EnterPlanMode` succeeded); the
    /// session takes it and resets it.
    pub entered_plan_mode: bool,
    /// Background launches seen since the session last took them: the
    /// command and the result's text (which names the task and its output).
    pub launches: Vec<(Option<String>, String)>,
    /// The web pages the user wrote of or a search found.
    pub pages: Pages,
}

#[derive(Debug, Clone, PartialEq)]
struct Task {
    subject: String,
    status: String,
    active_form: Option<String>,
}

/// An ACP `agent_message_chunk` (or thought) with text.
pub fn text_chunk(kind: &str, text: &str) -> Value {
    json!({ "sessionUpdate": kind, "content": { "type": "text", "text": text } })
}

impl Converter {
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            tool_uses: HashMap::new(),
            emitted: HashSet::new(),
            streamed: Vec::new(),
            usage: Usage::default(),
            last_total: None,
            context_window: DEFAULT_CONTEXT_WINDOW,
            window_known: false,
            model: None,
            delivered_text: false,
            tasks: Vec::new(),
            entered_plan_mode: false,
            launches: Vec::new(),
            pages: Pages::default(),
        }
    }

    /// Records the context window Claude Code reported (`get_context_usage`).
    /// Returns a usage update when it changes what the client was told.
    pub fn set_context_window(&mut self, size: u64) -> Option<Value> {
        if size == 0 {
            return None;
        }
        self.window_known = true;
        let changed = size != self.context_window;
        self.context_window = size;
        match self.last_total {
            Some(used) if changed => Some(usage_update(used, size)),
            _ => None,
        }
    }

    /// Takes Claude Code's own estimate of the context in use (and its
    /// window) unless newer usage arrived since `seen`; the update to send.
    pub fn set_context_usage(&mut self, used: u64, size: u64, seen: Option<u64>) -> Option<Value> {
        if self.last_total != seen || used == 0 {
            return None;
        }
        if size > 0 {
            self.window_known = true;
            self.context_window = size;
        }
        self.last_total = Some(used);
        Some(usage_update(used, self.context_window))
    }

    /// The usage last reported (to compare with in [`Self::set_context_usage`]).
    pub fn last_usage(&self) -> Option<u64> {
        self.last_total
    }

    /// After compaction: the context in use (unknown: 0), at the same window.
    pub fn compacted(&mut self, used: Option<u64>) -> Value {
        self.usage = Usage::default();
        let used = used.unwrap_or(0);
        self.last_total = Some(used);
        usage_update(used, self.context_window)
    }

    /// Starts a turn.
    pub fn begin_turn(&mut self) {
        self.delivered_text = false;
    }

    /// The updates for one message from Claude Code.
    pub fn on_message(&mut self, message: &Value) -> Vec<Value> {
        let updates = match message["type"].as_str() {
            Some("stream_event") => self.on_stream_event(message),
            Some("assistant") => self.on_assistant(message),
            Some("user") => self.on_user(message),
            Some("system") => self.on_system(message),
            Some("result") => self.on_result(message),
            _ => vec![],
        };
        if updates
            .iter()
            .any(|u| u["sessionUpdate"] == "agent_message_chunk")
        {
            self.delivered_text = true;
        }
        updates
    }

    fn on_system(&mut self, message: &Value) -> Vec<Value> {
        match message["subtype"].as_str() {
            Some("init") => {
                if let Some(model) = message["model"].as_str() {
                    self.note_model(model);
                }
                vec![]
            }
            Some("local_command_output") => match message["content"].as_str() {
                Some(text) if !text.is_empty() => vec![text_chunk("agent_message_chunk", text)],
                _ => vec![],
            },
            Some("informational") => {
                let content = message["content"].as_str().unwrap_or("");
                let text = match message["level"].as_str() {
                    None | Some("info") => content.to_string(),
                    Some(level) => {
                        let mut chars = level.chars();
                        let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
                        format!(
                            "**{}{}:** {content}",
                            first.unwrap_or_default(),
                            chars.as_str()
                        )
                    }
                };
                vec![text_chunk("agent_message_chunk", &text)]
            }
            _ => vec![],
        }
    }

    fn note_model(&mut self, model: &str) {
        if model.is_empty() || model == "<synthetic>" {
            return;
        }
        self.model = Some(model.to_string());
        if !self.window_known
            && self.context_window == DEFAULT_CONTEXT_WINDOW
            && model.to_ascii_lowercase().contains("[1m]")
        {
            self.context_window = 1_000_000;
        }
    }

    fn usage_changed(&mut self) -> Vec<Value> {
        let total = self.usage.total();
        if self.last_total == Some(total) {
            return vec![];
        }
        self.last_total = Some(total);
        vec![usage_update(total, self.context_window)]
    }

    fn on_stream_event(&mut self, message: &Value) -> Vec<Value> {
        let event = &message["event"];
        let main_thread = message["parent_tool_use_id"].is_null();
        let mut out = Vec::new();
        match event["type"].as_str() {
            Some("message_start") => {
                if main_thread {
                    self.streamed.clear();
                    let inner = &event["message"];
                    self.usage = Usage::from_wire(&inner["usage"], Usage::default());
                    if let Some(model) = inner["model"].as_str() {
                        self.note_model(model);
                    }
                    out.extend(self.usage_changed());
                }
            }
            Some("message_delta") => {
                if main_thread {
                    self.usage = Usage::from_wire(&event["usage"], self.usage);
                    out.extend(self.usage_changed());
                }
            }
            Some("content_block_start") => {
                let block = &event["content_block"];
                let prose = block["type"] == "text" || block["type"] == "thinking";
                if main_thread || !prose {
                    out.extend(self.blocks(std::slice::from_ref(block), message));
                }
            }
            Some("content_block_delta") => {
                let delta = &event["delta"];
                let (kind, text) = match delta["type"].as_str() {
                    Some("text_delta") => (BlockKind::Text, delta["text"].as_str()),
                    Some("thinking_delta") => (BlockKind::Thinking, delta["thinking"].as_str()),
                    _ => return out,
                };
                let Some(text) = text.filter(|t| !t.is_empty()) else {
                    return out;
                };
                if main_thread {
                    let index = event["index"].as_u64().unwrap_or(0);
                    match self.streamed.last_mut() {
                        Some(last) if last.index == index && last.kind == kind => {
                            last.text.push_str(text)
                        }
                        _ => self.streamed.push(Streamed {
                            index,
                            kind,
                            text: text.to_string(),
                        }),
                    }
                    out.push(text_chunk(
                        match kind {
                            BlockKind::Text => "agent_message_chunk",
                            BlockKind::Thinking => "agent_thought_chunk",
                        },
                        text,
                    ));
                }
                // A subagent's text is not part of the main conversation.
            }
            _ => {}
        }
        out
    }

    fn on_assistant(&mut self, message: &Value) -> Vec<Value> {
        let inner = &message["message"];
        let Some(content) = inner["content"].as_array() else {
            return vec![];
        };
        if !message["parent_tool_use_id"].is_null() {
            // Subagent text stays out of the main conversation; its tool calls show.
            let tools: Vec<Value> = content
                .iter()
                .filter(|b| b["type"] != "text" && b["type"] != "thinking")
                .cloned()
                .collect();
            return self.blocks(&tools, message);
        }
        self.usage = Usage::from_wire(&inner["usage"], Usage::default());
        if let Some(model) = inner["model"].as_str() {
            self.note_model(model);
        }
        // Keep only what did not already stream.
        let mut kept = Vec::new();
        let mut pos = 0;
        for block in content {
            let (kind, key) = match block["type"].as_str() {
                Some("text") => (BlockKind::Text, "text"),
                Some("thinking") => (BlockKind::Thinking, "thinking"),
                _ => {
                    kept.push(block.clone());
                    continue;
                }
            };
            let full = block[key].as_str().unwrap_or("");
            if full.is_empty() {
                continue;
            }
            match self.streamed.get(pos) {
                Some(s) if s.kind == kind && !s.text.is_empty() && full.starts_with(&s.text) => {
                    pos += 1;
                    let rest = &full[s.text.len()..];
                    if !rest.is_empty() {
                        let mut block = block.clone();
                        block[key] = json!(rest);
                        kept.push(block);
                    }
                }
                _ => kept.push(block.clone()),
            }
        }
        self.streamed.clear();
        self.blocks(&kept, message)
    }

    fn on_user(&mut self, message: &Value) -> Vec<Value> {
        let content = &message["message"]["content"];
        // A prompt (ours, echoed back, or a queued one): nothing to show.
        let Some(blocks) = content.as_array() else {
            return vec![];
        };
        if blocks.len() == 1 && blocks[0]["type"] == "text" {
            return vec![];
        }
        self.tool_results(blocks, &message["tool_use_result"])
    }

    /// Updates for the tool results in a user message's `blocks`;
    /// `structured` is the message's structured result (used when it holds
    /// one result).
    fn tool_results(&mut self, blocks: &[Value], structured: &Value) -> Vec<Value> {
        let results = blocks.iter().filter(|b| b["type"] == "tool_result").count();
        let structured = if results == 1 {
            structured
        } else {
            &Value::Null
        };
        let mut out = Vec::new();
        for block in blocks {
            let Some(kind) = block["type"].as_str() else {
                continue;
            };
            if !kind.ends_with("tool_result") {
                continue;
            }
            let id = block["tool_use_id"].as_str().unwrap_or("").to_string();
            let was_emitted = self.emitted.remove(&id);
            let status = if block["is_error"].as_bool() == Some(true) {
                "failed"
            } else {
                "completed"
            };
            let Some((name, input)) = self.tool_uses.remove(&id) else {
                if was_emitted {
                    out.push(json!({
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": id,
                        "status": status,
                        "rawOutput": block["content"],
                    }));
                }
                continue;
            };
            if status == "completed"
                && is_task_tool(&name)
                && self.apply_task(&name, &input, block, structured)
            {
                out.push(json!({ "sessionUpdate": "plan", "entries": self.plan_entries() }));
            }
            if status == "completed" && name == "WebSearch" {
                self.pages.add_search(structured);
            }
            if name == "Bash" && input["run_in_background"] == true {
                let text = match &block["content"] {
                    Value::String(t) => t.clone(),
                    Value::Array(blocks) => blocks
                        .iter()
                        .filter_map(|b| b["text"].as_str())
                        .collect::<Vec<_>>()
                        .join(
                            "
",
                        ),
                    _ => String::new(),
                };
                self.launches
                    .push((input["command"].as_str().map(str::to_string), text));
            }
            if status == "completed" && name == "EnterPlanMode" {
                self.entered_plan_mode = true;
            }
            if !shows_as_tool_call(&name) {
                // A plan tool: shown as a plan, but a call announced for a
                // permission request still needs an end.
                if was_emitted {
                    out.push(json!({
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": id,
                        "status": status,
                        "rawOutput": block["content"],
                    }));
                }
                continue;
            }
            let mut update = Map::new();
            update.insert("sessionUpdate".into(), json!("tool_call_update"));
            update.insert("toolCallId".into(), json!(id));
            update.insert("status".into(), json!(status));
            update.insert("rawOutput".into(), block["content"].clone());
            update.insert(
                "_meta".into(),
                json!({ "claudeCode": { "toolName": name } }),
            );
            update.extend(tools::result_update(&name, &input, block, structured));
            out.push(Value::Object(update));
        }
        out
    }

    /// Applies a task tool's result to the task list; whether it changed.
    fn apply_task(&mut self, name: &str, input: &Value, block: &Value, structured: &Value) -> bool {
        match name {
            "TaskCreate" => {
                let Some(id) =
                    task_created_id(structured).or_else(|| task_created_id(&block["content"]))
                else {
                    return false;
                };
                let Some(subject) = input["subject"].as_str() else {
                    return false;
                };
                self.set_task(
                    id,
                    Task {
                        subject: subject.to_string(),
                        status: "pending".into(),
                        active_form: input["activeForm"].as_str().map(str::to_string),
                    },
                );
                true
            }
            "TaskUpdate" => {
                let Some(id) = input["taskId"].as_str() else {
                    return false;
                };
                if [structured, &block["content"]]
                    .iter()
                    .any(|c| task_update_failed(c))
                {
                    return false;
                }
                if input["status"] == "deleted" {
                    self.tasks.retain(|(t, _)| t != id);
                    return true;
                }
                let existing = self
                    .tasks
                    .iter()
                    .find(|(t, _)| t == id)
                    .map(|(_, t)| t.clone());
                let Some(subject) = input["subject"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| existing.as_ref().map(|t| t.subject.clone()))
                else {
                    return false;
                };
                self.set_task(
                    id.to_string(),
                    Task {
                        subject,
                        status: input["status"]
                            .as_str()
                            .map(str::to_string)
                            .or_else(|| existing.as_ref().map(|t| t.status.clone()))
                            .unwrap_or_else(|| "pending".into()),
                        active_form: input["activeForm"]
                            .as_str()
                            .map(str::to_string)
                            .or_else(|| existing.and_then(|t| t.active_form)),
                    },
                );
                true
            }
            "TaskList" => {
                let Some(list) = task_list(structured).or_else(|| task_list(&block["content"]))
                else {
                    return false;
                };
                let previous = std::mem::take(&mut self.tasks);
                for (id, subject, status) in list {
                    let active_form = previous
                        .iter()
                        .find(|(t, _)| *t == id)
                        .and_then(|(_, t)| t.active_form.clone());
                    self.tasks.push((
                        id,
                        Task {
                            subject,
                            status,
                            active_form,
                        },
                    ));
                }
                true
            }
            _ => false,
        }
    }

    fn set_task(&mut self, id: String, task: Task) {
        match self.tasks.iter_mut().find(|(t, _)| *t == id) {
            Some((_, existing)) => *existing = task,
            None => self.tasks.push((id, task)),
        }
    }

    fn plan_entries(&self) -> Vec<Value> {
        self.tasks
            .iter()
            .map(|(_, t)| {
                let content = match &t.active_form {
                    Some(active) if t.status == "in_progress" => active,
                    _ => &t.subject,
                };
                json!({ "content": content, "status": t.status, "priority": "medium" })
            })
            .collect()
    }

    /// The updates that show one transcript entry again (`session/load`).
    pub fn replay(&mut self, entry: &Value) -> Vec<Value> {
        let content = &entry["message"]["content"];
        match entry["type"].as_str() {
            Some("assistant") => {
                let blocks: Vec<Value> = content.as_array().cloned().unwrap_or_default();
                self.streamed.clear();
                self.blocks(&blocks, &json!({ "parent_tool_use_id": null }))
            }
            Some("user") => {
                let user_text = |text: &str| {
                    let text = crate::transcript::strip_markers(text);
                    (!text.trim().is_empty()).then(|| text_chunk("user_message_chunk", &text))
                };
                match content {
                    Value::String(text) => user_text(text).into_iter().collect(),
                    Value::Array(blocks) => {
                        let mut out: Vec<Value> = blocks
                            .iter()
                            .filter(|b| b["type"] == "text")
                            .filter_map(|b| b["text"].as_str().and_then(user_text))
                            .collect();
                        out.extend(self.tool_results(blocks, &entry["toolUseResult"]));
                        out
                    }
                    _ => vec![],
                }
            }
            _ => vec![],
        }
    }

    fn on_result(&mut self, message: &Value) -> Vec<Value> {
        // The model's own report of its window, when it has one.
        if let (Some(model), Some(usage)) = (self.model.clone(), message["modelUsage"].as_object())
            && let Some(window) = matching_model_usage(usage, &model)
                .and_then(|u| u["contextWindow"].as_u64())
                .filter(|w| *w > 0)
        {
            self.context_window = window;
        }
        let Some(used) = self.last_total else {
            return vec![];
        };
        let mut update = usage_update(used, self.context_window);
        if let Some(cost) = message["total_cost_usd"].as_f64() {
            update["cost"] = json!({ "amount": cost, "currency": "USD" });
        }
        vec![update]
    }

    /// Updates for content blocks (text, thinking, tool uses) of an assistant
    /// message or stream event.
    fn blocks(&mut self, blocks: &[Value], message: &Value) -> Vec<Value> {
        let mut out = Vec::new();
        for block in blocks {
            match block["type"].as_str() {
                Some("text") => {
                    if let Some(text) = block["text"].as_str().filter(|t| !t.is_empty()) {
                        out.push(text_chunk("agent_message_chunk", text));
                    }
                }
                Some("thinking") => {
                    if let Some(text) = block["thinking"].as_str().filter(|t| !t.is_empty()) {
                        out.push(text_chunk("agent_thought_chunk", text));
                    }
                }
                Some("tool_use" | "server_tool_use" | "mcp_tool_use") => {
                    let id = block["id"].as_str().unwrap_or("").to_string();
                    let name = block["name"].as_str().unwrap_or("").to_string();
                    let input = block["input"].clone();
                    let seen = self.tool_uses.contains_key(&id);
                    self.tool_uses
                        .insert(id.clone(), (name.clone(), input.clone()));
                    if name == "TodoWrite" {
                        if let Some(entries) = tools::plan_entries(&input) {
                            out.push(json!({ "sessionUpdate": "plan", "entries": entries }));
                        }
                        continue;
                    }
                    if !shows_as_tool_call(&name) {
                        continue;
                    }
                    let refine = self.emitted.contains(&id) || seen;
                    self.emitted.insert(id.clone());
                    let mut update = self.tool_call_fields(
                        &id,
                        &name,
                        &input,
                        refine,
                        &message["parent_tool_use_id"],
                    );
                    if refine {
                        update.insert("sessionUpdate".into(), json!("tool_call_update"));
                    }
                    out.push(Value::Object(update));
                }
                _ => {}
            }
        }
        out
    }

    fn tool_call_fields(
        &self,
        id: &str,
        name: &str,
        input: &Value,
        refine: bool,
        parent: &Value,
    ) -> Map<String, Value> {
        let mut update = Map::new();
        update.insert("sessionUpdate".into(), json!("tool_call"));
        update.insert("toolCallId".into(), json!(id));
        update.insert("rawInput".into(), input.clone());
        if !refine {
            update.insert("status".into(), json!("pending"));
        }
        tools::tool_info(name, input, Some(&self.cwd)).write_into(&mut update);
        let mut meta = json!({ "toolName": name });
        if name == "Bash"
            && let Some(d) = input["description"].as_str()
        {
            meta["title"] = json!(d);
        }
        if parent.is_string() {
            meta["parentToolUseId"] = parent.clone();
        }
        update.insert("_meta".into(), json!({ "claudeCode": meta }));
        update
    }

    /// For a permission request about tool use `id`: the `tool_call` to
    /// announce first when the client has not seen it yet, and the request's
    /// `toolCall` field.
    pub fn permission_tool_call(
        &mut self,
        id: &str,
        name: &str,
        input: &Value,
    ) -> (Option<Value>, Value) {
        let announce = (!self.emitted.contains(id)).then(|| {
            self.emitted.insert(id.to_string());
            self.tool_uses
                .entry(id.to_string())
                .or_insert_with(|| (name.to_string(), input.clone()));
            Value::Object(self.tool_call_fields(id, name, input, false, &Value::Null))
        });
        let mut tool_call = Map::new();
        tool_call.insert("toolCallId".into(), json!(id));
        tool_call.insert("rawInput".into(), input.clone());
        tools::tool_info(name, input, Some(&self.cwd)).write_into(&mut tool_call);
        (announce, Value::Object(tool_call))
    }
}

/// Tools the stream shows as a tool call (plan tools show as a plan).
fn shows_as_tool_call(name: &str) -> bool {
    !matches!(
        name,
        "TodoWrite" | "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet"
    )
}

fn is_task_tool(name: &str) -> bool {
    matches!(name, "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet")
}

/// A tool result as JSON: the value itself, or JSON in its (first) text.
fn result_json(content: &Value) -> Option<Value> {
    match content {
        Value::Object(_) => Some(content.clone()),
        Value::String(s) => serde_json::from_str(s).ok(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .find_map(|t| serde_json::from_str(t).ok()),
        _ => None,
    }
}

/// Texts of a tool result.
fn result_texts(content: &Value) -> Vec<&str> {
    match content {
        Value::String(s) => vec![s.as_str()],
        Value::Array(blocks) => blocks.iter().filter_map(|b| b["text"].as_str()).collect(),
        _ => vec![],
    }
}

/// The id `TaskCreate` gave its task: `{task: {id}}`, or "Task #3 created successfully: ...".
fn task_created_id(content: &Value) -> Option<String> {
    if let Some(id) =
        result_json(content).and_then(|v| v["task"]["id"].as_str().map(str::to_string))
    {
        return Some(id);
    }
    result_texts(content).into_iter().find_map(|t| {
        let rest = t.trim().strip_prefix("Task #")?;
        let (id, after) = rest.split_once(' ')?;
        after
            .starts_with("created successfully")
            .then(|| id.to_string())
    })
}

/// `TaskUpdate` reported a failure.
fn task_update_failed(content: &Value) -> bool {
    if let Some(v) = result_json(content)
        && v["success"].is_boolean()
    {
        return v["success"] == false;
    }
    result_texts(content).into_iter().any(|t| {
        let t = t.trim();
        (t.starts_with("Task #") && t.ends_with(" not found")) || t == "Failed to delete task"
    })
}

/// `TaskList`'s tasks (id, subject, status): `{tasks: [...]}` or its text
/// listing ("#1 [pending] Subject").
fn task_list(content: &Value) -> Option<Vec<(String, String, String)>> {
    const STATUSES: [&str; 3] = ["pending", "in_progress", "completed"];
    if let Some(tasks) = result_json(content).and_then(|v| v["tasks"].as_array().cloned()) {
        return tasks
            .iter()
            .map(|t| {
                let status = t["status"].as_str().filter(|s| STATUSES.contains(s))?;
                Some((
                    t["id"].as_str()?.to_string(),
                    t["subject"].as_str()?.to_string(),
                    status.to_string(),
                ))
            })
            .collect();
    }
    for text in result_texts(content) {
        if text.trim() == "No tasks found" {
            return Some(vec![]);
        }
        let parsed: Option<Vec<_>> = text
            .trim()
            .lines()
            .map(|line| {
                let rest = line.strip_prefix('#')?;
                let (id, rest) = rest.split_once(" [")?;
                let (status, subject) = rest.split_once("] ")?;
                if !STATUSES.contains(&status) {
                    return None;
                }
                // Drop a trailing owner "(...)" and "[blocked by ...]".
                let subject = subject.split(" [blocked by ").next().unwrap_or(subject);
                let subject = match subject.rfind(" (") {
                    Some(at) if subject.ends_with(')') => &subject[..at],
                    _ => subject,
                };
                Some((id.to_string(), subject.to_string(), status.to_string()))
            })
            .collect();
        if let Some(tasks) = parsed.filter(|t| !t.is_empty()) {
            return Some(tasks);
        }
    }
    None
}

/// An ACP `usage_update`.
pub fn usage_update(used: u64, size: u64) -> Value {
    json!({ "sessionUpdate": "usage_update", "used": used, "size": size })
}

/// The `modelUsage` entry for `model`: the key sharing the longest prefix
/// with it (keys can carry suffixes such as `[1m]`).
fn matching_model_usage<'a>(usage: &'a Map<String, Value>, model: &str) -> Option<&'a Value> {
    usage
        .iter()
        .map(|(key, v)| {
            let common = key
                .chars()
                .zip(model.chars())
                .take_while(|(a, b)| a == b)
                .count();
            (common, v)
        })
        .filter(|(common, _)| *common > 0)
        .max_by_key(|(common, _)| *common)
        .map(|(_, v)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv() -> Converter {
        Converter::new(PathBuf::from("/repo"))
    }

    fn stream(event: Value) -> Value {
        json!({ "type": "stream_event", "parent_tool_use_id": null, "event": event })
    }

    #[test]
    fn text_streams_and_the_consolidated_message_adds_only_the_rest() {
        let mut c = conv();
        let start = c.on_message(&stream(json!({
            "type": "message_start",
            "message": { "model": "claude-opus-5-5", "usage": { "input_tokens": 10, "output_tokens": 1 } },
        })));
        assert_eq!(start, vec![usage_update(11, DEFAULT_CONTEXT_WINDOW)]);
        let thought = c.on_message(&stream(json!({
            "type": "content_block_delta", "index": 0,
            "delta": { "type": "thinking_delta", "thinking": "hmm" },
        })));
        assert_eq!(thought, vec![text_chunk("agent_thought_chunk", "hmm")]);
        let text = c.on_message(&stream(json!({
            "type": "content_block_delta", "index": 1,
            "delta": { "type": "text_delta", "text": "Hel" },
        })));
        assert_eq!(text, vec![text_chunk("agent_message_chunk", "Hel")]);
        assert!(c.delivered_text);

        let full = c.on_message(&json!({
            "type": "assistant", "parent_tool_use_id": null,
            "message": { "model": "claude-opus-5-5", "usage": { "input_tokens": 10, "output_tokens": 5 }, "content": [
                { "type": "thinking", "thinking": "hmm" },
                { "type": "text", "text": "Hello" },
            ] },
        }));
        assert_eq!(full, vec![text_chunk("agent_message_chunk", "lo")]);
    }

    #[test]
    fn a_tool_call_is_announced_refined_and_completed_with_its_diff() {
        let mut c = conv();
        let start = c.on_message(&stream(json!({
            "type": "content_block_start", "index": 0,
            "content_block": { "type": "tool_use", "id": "t1", "name": "Edit", "input": {} },
        })));
        assert_eq!(start[0]["sessionUpdate"], "tool_call");
        assert_eq!(start[0]["status"], "pending");
        assert_eq!(start[0]["kind"], "edit");

        let input = json!({ "file_path": "/repo/a.txt", "old_string": "a", "new_string": "b" });
        let refined = c.on_message(&json!({
            "type": "assistant", "parent_tool_use_id": null,
            "message": { "content": [{ "type": "tool_use", "id": "t1", "name": "Edit", "input": input }] },
        }));
        assert_eq!(refined[0]["sessionUpdate"], "tool_call_update");
        assert_eq!(refined[0]["title"], "Edit a.txt");
        assert_eq!(refined[0]["content"][0]["type"], "diff");
        assert!(refined[0].get("status").is_none());

        let done = c.on_message(&json!({
            "type": "user",
            "message": { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "t1", "content": "updated" },
            ] },
            "tool_use_result": { "filePath": "/repo/a.txt", "structuredPatch": [
                { "newStart": 1, "lines": ["-a", "+b"] },
            ] },
        }));
        assert_eq!(done[0]["status"], "completed");
        assert_eq!(done[0]["content"][0]["oldText"], "a");
        assert_eq!(done[0]["content"][0]["newText"], "b");
    }

    #[test]
    fn todo_write_is_a_plan_and_prompts_show_nothing() {
        let mut c = conv();
        let plan = c.on_message(&json!({
            "type": "assistant", "parent_tool_use_id": null,
            "message": { "content": [{ "type": "tool_use", "id": "t", "name": "TodoWrite",
                "input": { "todos": [{ "content": "A", "status": "pending" }] } }] },
        }));
        assert_eq!(plan[0]["sessionUpdate"], "plan");
        let echo = c.on_message(&json!({
            "type": "user", "message": { "role": "user", "content": [{ "type": "text", "text": "hi" }] },
        }));
        assert!(echo.is_empty());
        let result = c.on_message(&json!({
            "type": "user", "message": { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "t", "content": "ok" },
            ] },
        }));
        assert!(result.is_empty());
    }

    #[test]
    fn task_tools_keep_a_plan() {
        let mut c = conv();
        let tool = |c: &mut Converter, id: &str, name: &str, input: Value| {
            c.on_message(&json!({ "type": "assistant", "parent_tool_use_id": null,
                "message": { "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] } }))
        };
        let result = |c: &mut Converter, id: &str, content: Value| {
            c.on_message(
                &json!({ "type": "user", "message": { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": id, "content": content } ] } }),
            )
        };
        assert!(
            tool(
                &mut c,
                "1",
                "TaskCreate",
                json!({ "subject": "Build", "activeForm": "Building" })
            )
            .is_empty()
        );
        let plan = result(&mut c, "1", json!("Task #1 created successfully: Build"));
        assert_eq!(
            plan[0]["entries"],
            json!([{ "content": "Build", "status": "pending", "priority": "medium" }])
        );
        tool(
            &mut c,
            "2",
            "TaskUpdate",
            json!({ "taskId": "1", "status": "in_progress" }),
        );
        let plan = result(&mut c, "2", json!("Updated task #1 status"));
        assert_eq!(plan[0]["entries"][0]["content"], "Building");
        tool(
            &mut c,
            "3",
            "TaskUpdate",
            json!({ "taskId": "9", "status": "completed" }),
        );
        assert!(result(&mut c, "3", json!("Task #9 not found")).is_empty());
        tool(&mut c, "4", "TaskList", json!({}));
        let plan = result(
            &mut c,
            "4",
            json!("#1 [completed] Build\n#2 [pending] Test (me) [blocked by #1]"),
        );
        assert_eq!(plan[0]["entries"][1]["content"], "Test");
        assert_eq!(plan[0]["entries"][0]["status"], "completed");
    }

    #[test]
    fn entering_plan_mode_is_noticed() {
        let mut c = conv();
        c.on_message(&json!({ "type": "assistant", "parent_tool_use_id": null,
            "message": { "content": [{ "type": "tool_use", "id": "p", "name": "EnterPlanMode", "input": {} }] } }));
        c.on_message(
            &json!({ "type": "user", "message": { "role": "user", "content": [
            { "type": "tool_result", "tool_use_id": "p", "content": "Entered plan mode" } ] } }),
        );
        assert!(c.entered_plan_mode);
    }

    #[test]
    fn transcript_entries_replay_as_updates() {
        let mut c = conv();
        let user = c.replay(&json!({ "type": "user", "message": { "role": "user", "content": "hi <command-name>x</command-name>" } }));
        assert_eq!(user, vec![text_chunk("user_message_chunk", "hi ")]);
        let said = c.replay(&json!({ "type": "assistant", "message": { "content": [
            { "type": "thinking", "thinking": "hm" }, { "type": "text", "text": "Hello" },
            { "type": "tool_use", "id": "t", "name": "Bash", "input": { "command": "ls" } } ] } }));
        assert_eq!(said[0], text_chunk("agent_thought_chunk", "hm"));
        assert_eq!(said[1], text_chunk("agent_message_chunk", "Hello"));
        assert_eq!(said[2]["sessionUpdate"], "tool_call");
        let done = c.replay(
            &json!({ "type": "user", "message": { "role": "user", "content": [
            { "type": "tool_result", "tool_use_id": "t", "content": "a.rs" } ] },
            "toolUseResult": { "stdout": "a.rs", "stderr": "" } }),
        );
        assert_eq!(done[0]["status"], "completed");
        assert!(c.replay(&json!({ "type": "user", "message": { "content": "<command-name>/x</command-name>" } })).is_empty());
    }

    #[test]
    fn a_permission_request_announces_its_call_once() {
        let mut c = conv();
        let input = json!({ "command": "ls" });
        let (announce, call) = c.permission_tool_call("t9", "Bash", &input);
        assert_eq!(announce.unwrap()["sessionUpdate"], "tool_call");
        assert_eq!(call["title"], "ls");
        let (again, _) = c.permission_tool_call("t9", "Bash", &input);
        assert!(again.is_none());
        // The streamed block then refines rather than announcing it again.
        let refined = c.on_message(&stream(json!({
            "type": "content_block_start", "index": 0,
            "content_block": { "type": "tool_use", "id": "t9", "name": "Bash", "input": {} },
        })));
        assert_eq!(refined[0]["sessionUpdate"], "tool_call_update");
    }

    #[test]
    fn the_result_reports_usage_with_the_models_window() {
        let mut c = conv();
        c.on_message(&stream(json!({
            "type": "message_start",
            "message": { "model": "claude-opus-5-5", "usage": { "input_tokens": 100, "cache_read_input_tokens": 50 } },
        })));
        let updates = c.on_message(&json!({
            "type": "result", "subtype": "success", "total_cost_usd": 0.5,
            "modelUsage": { "claude-opus-5-5[1m]": { "contextWindow": 1000000 } },
        }));
        assert_eq!(updates[0]["used"], 150);
        assert_eq!(updates[0]["size"], 1_000_000);
        assert_eq!(updates[0]["cost"]["amount"], 0.5);
        assert!(c.set_context_window(1_000_000).is_none());
        assert_eq!(c.set_context_window(500_000).unwrap()["size"], 500_000);
    }
}
