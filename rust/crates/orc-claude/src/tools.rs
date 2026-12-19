//! What a Claude Code tool call looks like in ACP: its title, kind,
//! locations and content, and what its result adds. Follows
//! `claude-agent-acp`'s `tools.ts`, so the daemon sees the same shapes from
//! either driver.

use std::path::Path;

use serde_json::{Map, Value, json};

/// A tool call's ACP fields.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolInfo {
    pub title: String,
    /// `read`, `edit`, `search`, `execute`, `think`, `fetch`, `switch_mode` or `other`.
    pub kind: &'static str,
    pub content: Vec<Value>,
    pub locations: Vec<Value>,
}

impl ToolInfo {
    /// Adds the fields to an ACP tool call (or tool call update) object.
    pub fn write_into(&self, update: &mut Map<String, Value>) {
        update.insert("title".into(), json!(self.title));
        update.insert("kind".into(), json!(self.kind));
        update.insert("content".into(), Value::Array(self.content.clone()));
        update.insert("locations".into(), Value::Array(self.locations.clone()));
    }
}

/// An ACP text content block for a tool call.
pub fn text_content(text: impl Into<String>) -> Value {
    json!({ "type": "content", "content": { "type": "text", "text": text.into() } })
}

/// `file_path` relative to `cwd` when it is inside it.
pub fn display_path(file_path: &str, cwd: Option<&Path>) -> String {
    if let Some(cwd) = cwd
        && let Ok(rel) = Path::new(file_path).strip_prefix(cwd)
    {
        let rel = rel.to_string_lossy();
        if !rel.is_empty() {
            return rel.into_owned();
        }
    }
    file_path.to_string()
}

fn str_of<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input[key].as_str().filter(|s| !s.is_empty())
}

/// The ACP fields for a `tool_use` named `name` with `input`.
pub fn tool_info(name: &str, input: &Value, cwd: Option<&Path>) -> ToolInfo {
    let info = |title: String, kind, content, locations| ToolInfo {
        title,
        kind,
        content,
        locations,
    };
    match name {
        "Agent" | "Task" => info(
            str_of(input, "description").unwrap_or("Task").to_string(),
            "think",
            str_of(input, "prompt")
                .map(text_content)
                .into_iter()
                .collect(),
            vec![],
        ),
        "Bash" => info(
            str_of(input, "command").unwrap_or("Terminal").to_string(),
            "execute",
            str_of(input, "description")
                .map(text_content)
                .into_iter()
                .collect(),
            vec![],
        ),
        "Read" => {
            let offset = input["offset"].as_u64();
            let limit = match (input["limit"].as_u64().filter(|l| *l > 0), offset) {
                (Some(limit), _) => {
                    let start = offset.unwrap_or(1);
                    format!(" ({start} - {})", start + limit - 1)
                }
                (None, Some(offset)) if offset > 0 => format!(" (from line {offset})"),
                _ => String::new(),
            };
            let path = str_of(input, "file_path");
            info(
                format!(
                    "Read {}{limit}",
                    path.map(|p| display_path(p, cwd))
                        .unwrap_or_else(|| "File".into())
                ),
                "read",
                vec![],
                path.map(|p| json!({ "path": p, "line": offset.unwrap_or(1) }))
                    .into_iter()
                    .collect(),
            )
        }
        "Write" => {
            let path = str_of(input, "file_path");
            let content = match (path, input["content"].as_str()) {
                (Some(p), text) => vec![json!({
                    "type": "diff", "path": p, "oldText": null, "newText": text.unwrap_or(""),
                })],
                (None, Some(text)) if !text.is_empty() => vec![text_content(text)],
                _ => vec![],
            };
            info(
                path.map(|p| format!("Write {}", display_path(p, cwd)))
                    .unwrap_or_else(|| "Preparing file…".into()),
                "edit",
                content,
                path.map(|p| json!({ "path": p })).into_iter().collect(),
            )
        }
        "Edit" => {
            let path = str_of(input, "file_path");
            let old = str_of(input, "old_string");
            let new = str_of(input, "new_string");
            let content = match path {
                Some(p) if old.is_some() || new.is_some() => vec![json!({
                    "type": "diff", "path": p, "oldText": old, "newText": new.unwrap_or(""),
                })],
                _ => vec![],
            };
            info(
                path.map(|p| format!("Edit {}", display_path(p, cwd)))
                    .unwrap_or_else(|| "Edit".into()),
                "edit",
                content,
                path.map(|p| json!({ "path": p })).into_iter().collect(),
            )
        }
        "Glob" => {
            let mut label = "Find".to_string();
            if let Some(p) = str_of(input, "path") {
                label.push_str(&format!(" `{p}`"));
            }
            if let Some(p) = str_of(input, "pattern") {
                label.push_str(&format!(" `{p}`"));
            }
            info(
                label,
                "search",
                vec![],
                str_of(input, "path")
                    .map(|p| json!({ "path": p }))
                    .into_iter()
                    .collect(),
            )
        }
        "Grep" => info(grep_label(input), "search", vec![], vec![]),
        "WebFetch" => info(
            str_of(input, "url")
                .map(|u| format!("Fetch {u}"))
                .unwrap_or_else(|| "Fetch".into()),
            "fetch",
            str_of(input, "prompt")
                .map(text_content)
                .into_iter()
                .collect(),
            vec![],
        ),
        "WebSearch" => {
            let mut label = str_of(input, "query")
                .map(|q| format!("\"{q}\""))
                .unwrap_or_else(|| "Web search".into());
            for (key, word) in [
                ("allowed_domains", "allowed"),
                ("blocked_domains", "blocked"),
            ] {
                let domains: Vec<&str> = input[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                if !domains.is_empty() {
                    label.push_str(&format!(" ({word}: {})", domains.join(", ")));
                }
            }
            info(label, "fetch", vec![], vec![])
        }
        "TodoWrite" => {
            let title = match input["todos"].as_array() {
                Some(todos) => format!(
                    "Update TODOs: {}",
                    todos
                        .iter()
                        .map(|t| t["content"].as_str().unwrap_or(""))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                None => "Update TODOs".into(),
            };
            info(title, "think", vec![], vec![])
        }
        "TaskCreate" => info(
            str_of(input, "subject")
                .map(|s| format!("Create task: {s}"))
                .unwrap_or_else(|| "Create task".into()),
            "think",
            vec![],
            vec![],
        ),
        "TaskUpdate" => info(
            str_of(input, "subject")
                .map(|s| format!("Update task: {s}"))
                .unwrap_or_else(|| "Update task".into()),
            "think",
            vec![],
            vec![],
        ),
        "TaskList" => info("List tasks".into(), "think", vec![], vec![]),
        "TaskGet" => info("Get task".into(), "think", vec![], vec![]),
        "ExitPlanMode" => info(
            "Ready to code?".into(),
            "switch_mode",
            str_of(input, "plan")
                .map(text_content)
                .into_iter()
                .collect(),
            vec![],
        ),
        // The first question names it; the rest shows in the client's form.
        "AskUserQuestion" => {
            let count = input["questions"].as_array().map_or(0, Vec::len);
            let first = input["questions"][0]["question"]
                .as_str()
                .filter(|q| !q.trim().is_empty());
            let title = match (first, count) {
                (Some(q), 1) => q.to_string(),
                (Some(q), n) => format!("{q} (+{} more)", n - 1),
                (None, _) => "Questions for you".into(),
            };
            info(title, "other", vec![], vec![])
        }
        "Skill" => info(
            str_of(input, "skill")
                .map(|s| format!("Load skill: {s}"))
                .unwrap_or_else(|| "Load skill".into()),
            "other",
            vec![],
            vec![],
        ),
        _ => info(
            if name.is_empty() {
                "Unknown Tool".into()
            } else {
                name.to_string()
            },
            "other",
            vec![],
            vec![],
        ),
    }
}

fn grep_label(input: &Value) -> String {
    let mut label = "grep".to_string();
    if input["-i"].as_bool() == Some(true) {
        label.push_str(" -i");
    }
    if input["-n"].as_bool() == Some(true) {
        label.push_str(" -n");
    }
    for flag in ["-A", "-B", "-C"] {
        if !input[flag].is_null() {
            label.push_str(&format!(" {flag} {}", scalar(&input[flag])));
        }
    }
    match input["output_mode"].as_str() {
        Some("files_with_matches") => label.push_str(" -l"),
        Some("count") => label.push_str(" -c"),
        _ => {}
    }
    if !input["head_limit"].is_null() {
        label.push_str(&format!(" | head -{}", scalar(&input["head_limit"])));
    }
    if let Some(glob) = str_of(input, "glob") {
        label.push_str(&format!(" --include=\"{glob}\""));
    }
    if let Some(t) = str_of(input, "type") {
        label.push_str(&format!(" --type={t}"));
    }
    if input["multiline"].as_bool() == Some(true) {
        label.push_str(" -P");
    }
    if let Some(p) = str_of(input, "pattern") {
        label.push_str(&format!(" \"{p}\""));
    }
    if let Some(p) = str_of(input, "path") {
        label.push_str(&format!(" {p}"));
    }
    label
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `TodoWrite`'s to-dos as ACP plan entries.
pub fn plan_entries(input: &Value) -> Option<Vec<Value>> {
    let todos = input["todos"].as_array()?;
    Some(
        todos
            .iter()
            .map(|todo| {
                let status = todo["status"].as_str().unwrap_or("pending");
                let content = match todo["activeForm"].as_str() {
                    Some(active) if status == "in_progress" && !active.is_empty() => active,
                    _ => todo["content"].as_str().unwrap_or(""),
                };
                json!({ "content": content, "status": status, "priority": "medium" })
            })
            .collect(),
    )
}

/// Wraps `text` in a code fence longer than any fence inside it.
pub fn markdown_escape(text: &str) -> String {
    let mut fence = "```".to_string();
    for line in text.lines() {
        let ticks = line.chars().take_while(|c| *c == '`').count();
        while ticks >= 3 && ticks >= fence.len() {
            fence.push('`');
        }
    }
    let newline = if text.ends_with('\n') { "" } else { "\n" };
    format!("{fence}\n{text}{newline}{fence}")
}

/// The text of one result content block (a string, or `{type: "text"}`; other
/// blocks are described briefly).
fn block_text(block: &Value) -> String {
    match block["type"].as_str() {
        Some("text") => block["text"].as_str().unwrap_or("").to_string(),
        Some("image") => "[image]".into(),
        Some("tool_reference") => {
            format!("Tool: {}", block["tool_name"].as_str().unwrap_or(""))
        }
        _ => block.to_string(),
    }
}

/// A result's content as ACP content blocks; error text is fenced.
fn content_update(content: &Value, is_error: bool) -> Vec<Value> {
    let wrap = |text: String| {
        if is_error {
            format!("```\n{text}\n```")
        } else {
            text
        }
    };
    match content {
        Value::String(s) if !s.is_empty() => vec![text_content(wrap(s.clone()))],
        Value::Array(blocks) => blocks
            .iter()
            .map(|b| text_content(wrap(block_text(b))))
            .collect(),
        Value::Object(_) if content.get("type").is_some() => {
            vec![text_content(wrap(block_text(content)))]
        }
        _ => vec![],
    }
}

/// The fields a tool's result adds to its call (`content`, `title`,
/// `locations`), from the `tool_result` block and the structured
/// `tool_use_result` Claude Code sends beside it.
pub fn result_update(
    tool_name: &str,
    tool_input: &Value,
    result: &Value,
    tool_use_result: &Value,
) -> Map<String, Value> {
    let mut update = Map::new();
    let content = &result["content"];
    let is_error = result["is_error"].as_bool().unwrap_or(false);
    let structured = tool_use_result.is_object().then_some(tool_use_result);
    if is_error && !content_update(content, true).is_empty() {
        update.insert("content".into(), json!(content_update(content, true)));
        return update;
    }
    match tool_name {
        "Read" => {
            let file = structured.map(|s| &s["file"]);
            let text = file
                .and_then(|f| f["content"].as_str())
                .filter(|t| !t.is_empty());
            if let (Some(file), Some(text), true) =
                (file, text, structured.is_some_and(|s| s["type"] == "text"))
            {
                let start = file["startLine"]
                    .as_u64()
                    .or_else(|| tool_input["offset"].as_u64())
                    .unwrap_or(1);
                let mut numbered = text
                    .strip_suffix('\n')
                    .unwrap_or(text)
                    .split('\n')
                    .enumerate()
                    .map(|(i, line)| format!("{}\t{line}", start + i as u64))
                    .collect::<Vec<_>>()
                    .join("\n");
                if file["truncatedByTokenCap"].as_bool() == Some(true) {
                    let detail = match (file["numLines"].as_u64(), file["totalLines"].as_u64()) {
                        (Some(n), Some(t)) => format!(": showing {n} of {t} lines"),
                        _ => String::new(),
                    };
                    numbered.push_str(&format!("\n[File truncated{detail}]"));
                }
                update.insert(
                    "content".into(),
                    json!([text_content(markdown_escape(&numbered))]),
                );
            } else {
                let blocks: Vec<Value> = match content {
                    Value::String(s) if !s.is_empty() => vec![text_content(markdown_escape(s))],
                    Value::Array(blocks) => blocks
                        .iter()
                        .map(|b| match b["type"].as_str() {
                            Some("text") => {
                                text_content(markdown_escape(b["text"].as_str().unwrap_or("")))
                            }
                            _ => text_content(block_text(b)),
                        })
                        .collect(),
                    _ => vec![],
                };
                if !blocks.is_empty() {
                    update.insert("content".into(), json!(blocks));
                }
            }
        }
        "Bash" => {
            let mut output = String::new();
            if let Some(s) = structured.filter(|s| {
                s["stdout"].is_string()
                    && s["stderr"].is_string()
                    && s["isImage"].as_bool() != Some(true)
                    && s.get("backgroundTaskId").is_none()
            }) {
                output = [s["stdout"].as_str(), s["stderr"].as_str()]
                    .into_iter()
                    .flatten()
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                if s["interrupted"].as_bool() == Some(true) {
                    output = join_nonempty(&output, "[Command was aborted before completion]");
                }
                if let Some(path) = s["persistedOutputPath"].as_str() {
                    let size = s["persistedOutputSize"]
                        .as_u64()
                        .map(|n| format!(" ({n} bytes total)"))
                        .unwrap_or_default();
                    output = join_nonempty(
                        &output,
                        &format!("[Output truncated{size}: full output saved to {path}]"),
                    );
                }
            } else {
                match content {
                    Value::String(s) => output = s.clone(),
                    Value::Array(blocks) if !blocks.is_empty() => {
                        if blocks.iter().all(|b| b["text"].is_string()) {
                            output = blocks
                                .iter()
                                .filter_map(|b| b["text"].as_str())
                                .collect::<Vec<_>>()
                                .join("\n");
                        } else {
                            update.insert("content".into(), json!(content_update(content, false)));
                            return update;
                        }
                    }
                    _ => {}
                }
            }
            if !output.trim().is_empty() {
                update.insert(
                    "content".into(),
                    json!([text_content(format!(
                        "```console\n{}\n```",
                        output.trim_end()
                    ))]),
                );
            }
        }
        "Edit" | "Write" => {
            // The diff comes from Claude Code's structured patch: every
            // replacement site, with context.
            if let Some(s) = structured.and_then(Value::as_object) {
                let (diffs, locations) = patch_diffs(s);
                if !diffs.is_empty() {
                    update.insert("content".into(), Value::Array(diffs));
                    update.insert("locations".into(), Value::Array(locations));
                }
            }
        }
        "Skill" => {}
        "ExitPlanMode" => {
            update.insert("title".into(), json!("Exited Plan Mode"));
        }
        _ => {
            let blocks = content_update(content, is_error);
            if !blocks.is_empty() {
                update.insert("content".into(), json!(blocks));
            }
        }
    }
    update
}

fn join_nonempty(a: &str, b: &str) -> String {
    [a, b]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// ACP `diff` blocks (and locations) from an Edit or Write result's
/// `structuredPatch`: one per hunk, its old and new text with context.
pub fn patch_diffs(result: &Map<String, Value>) -> (Vec<Value>, Vec<Value>) {
    let Some(path) = result.get("filePath").and_then(Value::as_str) else {
        return (vec![], vec![]);
    };
    let mut diffs = Vec::new();
    let mut locations = Vec::new();
    for hunk in result
        .get("structuredPatch")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let mut old = Vec::new();
        let mut new = Vec::new();
        for line in hunk["lines"].as_array().into_iter().flatten() {
            let line = line.as_str().unwrap_or("");
            let mut chars = line.chars();
            let marker = chars.next();
            let rest = chars.as_str();
            match marker {
                Some('-') => old.push(rest),
                Some('+') => new.push(rest),
                _ => {
                    old.push(rest);
                    new.push(rest);
                }
            }
        }
        if old.is_empty() && new.is_empty() {
            continue;
        }
        locations.push(json!({ "path": path, "line": hunk["newStart"] }));
        let old = old.join("\n");
        diffs.push(json!({
            "type": "diff",
            "path": path,
            "oldText": if old.is_empty() { Value::Null } else { json!(old) },
            "newText": new.join("\n"),
        }));
    }
    (diffs, locations)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_kinds_follow_the_adapter() {
        let cwd = Path::new("/repo");
        let read = tool_info(
            "Read",
            &json!({ "file_path": "/repo/src/a.rs", "offset": 10, "limit": 5 }),
            Some(cwd),
        );
        assert_eq!(read.kind, "read");
        assert_eq!(
            read.title,
            format!("Read {} (10 - 14)", Path::new("src/a.rs").display())
        );
        assert_eq!(
            read.locations,
            vec![json!({ "path": "/repo/src/a.rs", "line": 10 })]
        );

        let bash = tool_info(
            "Bash",
            &json!({ "command": "ls", "description": "List" }),
            None,
        );
        assert_eq!((bash.title.as_str(), bash.kind), ("ls", "execute"));
        assert_eq!(bash.content, vec![text_content("List")]);

        let grep = tool_info(
            "Grep",
            &json!({ "pattern": "fn", "-i": true, "output_mode": "count", "path": "src" }),
            None,
        );
        assert_eq!(grep.title, "grep -i -c \"fn\" src");

        assert_eq!(tool_info("mcp__x__y", &json!({}), None).title, "mcp__x__y");
        assert_eq!(tool_info("Edit", &json!({}), None).title, "Edit");
    }

    #[test]
    fn edits_and_writes_carry_diffs() {
        let edit = tool_info(
            "Edit",
            &json!({ "file_path": "/r/a.txt", "old_string": "a", "new_string": "b" }),
            None,
        );
        assert_eq!(
            edit.content,
            vec![json!({ "type": "diff", "path": "/r/a.txt", "oldText": "a", "newText": "b" })]
        );
        let write = tool_info(
            "Write",
            &json!({ "file_path": "/r/n.txt", "content": "hi" }),
            None,
        );
        assert_eq!(write.content[0]["oldText"], Value::Null);
        assert_eq!(write.content[0]["newText"], "hi");
    }

    #[test]
    fn a_structured_patch_becomes_one_diff_per_hunk() {
        let result = json!({
            "filePath": "/r/a.rs",
            "structuredPatch": [
                { "oldStart": 1, "newStart": 1, "lines": [" keep", "-old", "+new"] },
                { "oldStart": 9, "newStart": 9, "lines": ["+added"] },
            ],
        });
        let (diffs, locations) = patch_diffs(result.as_object().unwrap());
        assert_eq!(diffs.len(), 2);
        assert_eq!(diffs[0]["oldText"], "keep\nold");
        assert_eq!(diffs[0]["newText"], "keep\nnew");
        assert_eq!(diffs[1]["oldText"], Value::Null);
        assert_eq!(locations[1]["line"], 9);
    }

    #[test]
    fn results_map_like_the_adapter() {
        let bash = result_update(
            "Bash",
            &json!({}),
            &json!({ "content": "x" }),
            &json!({ "stdout": "out", "stderr": "", "interrupted": false }),
        );
        assert_eq!(
            bash["content"][0]["content"]["text"],
            "```console\nout\n```"
        );

        let read = result_update(
            "Read",
            &json!({}),
            &json!({ "content": "ignored" }),
            &json!({ "type": "text", "file": { "content": "a\nb\n", "startLine": 3 } }),
        );
        assert_eq!(
            read["content"][0]["content"]["text"],
            "```\n3\ta\n4\tb\n```"
        );

        let failed = result_update(
            "Edit",
            &json!({}),
            &json!({ "content": "no such file", "is_error": true }),
            &Value::Null,
        );
        assert_eq!(
            failed["content"][0]["content"]["text"],
            "```\nno such file\n```"
        );

        let other = result_update(
            "Glob",
            &json!({}),
            &json!({ "content": "a.rs" }),
            &Value::Null,
        );
        assert_eq!(other["content"][0]["content"]["text"], "a.rs");
    }

    #[test]
    fn todos_become_plan_entries() {
        let entries = plan_entries(&json!({ "todos": [
            { "content": "Write", "status": "in_progress", "activeForm": "Writing" },
            { "content": "Test", "status": "pending", "activeForm": "Testing" },
        ] }))
        .unwrap();
        assert_eq!(entries[0]["content"], "Writing");
        assert_eq!(entries[1]["content"], "Test");
        assert_eq!(entries[1]["priority"], "medium");
    }

    #[test]
    fn fences_grow_past_fences_inside() {
        assert_eq!(markdown_escape("a"), "```\na\n```");
        assert_eq!(markdown_escape("```x\n"), "````\n```x\n````");
    }
}
