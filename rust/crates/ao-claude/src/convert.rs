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
        let results = blocks.iter().filter(|b| b["type"] == "tool_result").count();
        let structured = if results == 1 {
            &message["tool_use_result"]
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
