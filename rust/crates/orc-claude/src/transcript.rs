//! Claude Code's transcript of a session: one JSON object per line in
//! `<config>/projects/<cwd, sanitized>/<session id>.jsonl`, where `<config>`
//! is `CLAUDE_CONFIG_DIR` or `~/.claude`. We read it for the session's title
//! and to replay its history (`session/load`), as the Agent SDK's
//! `getSessionInfo` and `getSessionMessages` do.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// Longest folder name Claude Code keeps unhashed.
const MAX_SANITIZED: usize = 200;
/// Longest title we send.
const MAX_TITLE: usize = 256;
/// Longest first prompt used as a title.
const MAX_PROMPT_TITLE: usize = 200;

/// Claude Code's configuration folder.
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".claude")))
}

/// A folder path as Claude Code names its project folder: everything but
/// ASCII letters and digits becomes `-`. (Longer names also get a hash we do
/// not reproduce; [`find`] looks for those.)
pub fn sanitize(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The transcript of session `id` started in `cwd`, if there is one.
pub fn find(cwd: &Path, id: &str) -> Option<PathBuf> {
    let projects = config_dir()?.join("projects");
    let file = format!("{id}.jsonl");
    let name = sanitize(&cwd.to_string_lossy());
    if name.len() <= MAX_SANITIZED {
        let path = projects.join(&name).join(&file);
        if path.is_file() {
            return Some(path);
        }
    }
    // A long (hashed) or differently spelled folder: look for the file.
    std::fs::read_dir(&projects)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path().join(&file))
        .find(|p| p.is_file())
}

/// Every entry of a transcript (lines that are not JSON are skipped).
pub fn read(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// Whitespace collapsed, at most [`MAX_TITLE`] characters.
fn clean_title(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate(&collapsed, MAX_TITLE)
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out = out.trim_end().to_string();
    out.push('…');
    out
}

/// The session's title: one the user set (`/rename`), else the one Claude
/// Code generated, else the last prompt, a summary, or the first prompt.
pub fn title(entries: &[Value]) -> Option<String> {
    let last = |key: &str| {
        entries
            .iter()
            .rev()
            .find_map(|e| e[key].as_str().filter(|s| !s.trim().is_empty()))
            .map(str::to_string)
    };
    let summary = || {
        entries
            .iter()
            .rev()
            .filter(|e| e["type"] == "summary")
            .find_map(|e| e["summary"].as_str().map(str::to_string))
    };
    last("customTitle")
        .or_else(|| last("aiTitle"))
        .or_else(|| last("lastPrompt"))
        .or_else(summary)
        .or_else(|| first_prompt(entries))
        .map(|t| clean_title(&t))
        .filter(|t| !t.is_empty())
}

/// The first thing the user typed (a command's name when that is all).
fn first_prompt(entries: &[Value]) -> Option<String> {
    let mut command = None;
    for e in entries {
        if e["type"] != "user"
            || e["isMeta"].as_bool() == Some(true)
            || e["isCompactSummary"].as_bool() == Some(true)
        {
            continue;
        }
        let content = &e["message"]["content"];
        let texts: Vec<&str> = match content {
            Value::String(s) => vec![s.as_str()],
            Value::Array(blocks) => {
                if blocks.iter().any(|b| b["type"] == "tool_result") {
                    continue;
                }
                blocks
                    .iter()
                    .filter(|b| b["type"] == "text")
                    .filter_map(|b| b["text"].as_str())
                    .collect()
            }
            _ => continue,
        };
        for text in texts {
            let text = text.replace('\n', " ");
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            if let Some(name) = between(text, "<command-name>", "</command-name>") {
                command.get_or_insert_with(|| name.trim().to_string());
                continue;
            }
            if is_markup(text) || text.starts_with("[Request interrupted by user") {
                continue;
            }
            return Some(truncate(text, MAX_PROMPT_TITLE + 1));
        }
    }
    command
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let end = text[start..].find(close)? + start;
    Some(&text[start..end])
}

/// Starts with a tag such as `<system-reminder>`.
fn is_markup(text: &str) -> bool {
    let Some(rest) = text.trim_start().strip_prefix('<') else {
        return false;
    };
    let mut chars = rest.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && rest
            .chars()
            .find(|c| !(c.is_ascii_alphanumeric() || *c == '_' || *c == '-'))
            .is_some_and(|c| c == '>' || c.is_whitespace())
}

/// The conversation's messages, oldest first: the chain of `user` and
/// `assistant` entries that leads to the latest one (so rewound branches are
/// left out), without meta messages, compaction summaries or side chains.
pub fn main_chain(entries: &[Value]) -> Vec<&Value> {
    let by_uuid: HashMap<&str, &Value> = entries
        .iter()
        .filter_map(|e| e["uuid"].as_str().map(|u| (u, e)))
        .collect();
    let is_message = |e: &Value| {
        (e["type"] == "user" || e["type"] == "assistant")
            && e["isSidechain"].as_bool() != Some(true)
    };
    let Some(mut entry) = entries.iter().rev().find(|e| is_message(e)) else {
        return vec![];
    };
    let mut chain = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        if let Some(uuid) = entry["uuid"].as_str()
            && !seen.insert(uuid)
        {
            break;
        }
        chain.push(entry);
        match entry["parentUuid"].as_str().and_then(|p| by_uuid.get(p)) {
            Some(parent) => entry = parent,
            None => break,
        }
    }
    chain.reverse();
    chain
        .into_iter()
        .filter(|e| {
            is_message(e)
                && e["isMeta"].as_bool() != Some(true)
                && e["isCompactSummary"].as_bool() != Some(true)
        })
        .collect()
}

/// What each web search in the transcript found, as Claude Code's own
/// structured result.
pub fn searches(entries: &[Value]) -> Vec<&Value> {
    let blocks = |e: &'_ Value| e["message"]["content"].as_array().cloned();
    let asked: std::collections::HashSet<String> = entries
        .iter()
        .filter(|e| e["type"] == "assistant")
        .flat_map(|e| blocks(e).unwrap_or_default())
        .filter(|b| b["type"] == "tool_use" && b["name"] == "WebSearch")
        .filter_map(|b| b["id"].as_str().map(str::to_string))
        .collect();
    entries
        .iter()
        .filter(|e| e["type"] == "user" && e["toolUseResult"].is_object())
        .filter(|e| {
            blocks(e).unwrap_or_default().iter().any(|b| {
                b["type"] == "tool_result"
                    && b["tool_use_id"]
                        .as_str()
                        .is_some_and(|id| asked.contains(id))
            })
        })
        .map(|e| &e["toolUseResult"])
        .collect()
}

/// Tags local commands wrap their name and output in, as `claude-agent-acp`
/// strips them.
const MARKERS: &[&str] = &[
    "command-name",
    "command-message",
    "command-args",
    "local-command-stdout",
    "local-command-stderr",
];

/// `text` without local-command markers (`<command-name>…</command-name>`, ...).
pub fn strip_markers(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    'scan: while let Some(at) = rest.find('<') {
        for tag in MARKERS {
            let open = format!("<{tag}>");
            let close = format!("</{tag}>");
            if rest[at..].starts_with(&open)
                && let Some(end) = rest[at + open.len()..].find(&close)
            {
                out.push_str(&rest[..at]);
                rest = &rest[at + open.len() + end + close.len()..];
                continue 'scan;
            }
        }
        out.push_str(&rest[..=at]);
        rest = &rest[at + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn folders_are_named_like_claude_code_names_them() {
        assert_eq!(sanitize(r"C:\Users\Alex\.orc\wt"), "C--Users-Alex--orc-wt");
        assert_eq!(sanitize("/home/a/my repo"), "-home-a-my-repo");
    }

    #[test]
    fn titles_prefer_the_users_then_claudes_then_prompts() {
        let first = json!({ "type": "user", "message": { "content": "Fix   the\nbug" } });
        assert_eq!(
            title(std::slice::from_ref(&first)).as_deref(),
            Some("Fix the bug")
        );
        let last = json!({ "type": "last-prompt", "lastPrompt": "Later" });
        let ai = json!({ "type": "ai-title", "aiTitle": "Bug fix" });
        let custom = json!({ "type": "custom-title", "customTitle": "Mine" });
        assert_eq!(
            title(&[first.clone(), last.clone()]).as_deref(),
            Some("Later")
        );
        assert_eq!(
            title(&[first.clone(), ai.clone(), last.clone()]).as_deref(),
            Some("Bug fix")
        );
        assert_eq!(title(&[first, custom, ai, last]).as_deref(), Some("Mine"));
        let reminder = json!({ "type": "user", "message": { "content": "<system-reminder>x</system-reminder>" } });
        let command = json!({ "type": "user", "message": { "content": "<command-name>/cost</command-name>" } });
        assert_eq!(title(&[reminder, command]).as_deref(), Some("/cost"));
        let long = "x".repeat(300);
        assert_eq!(
            title(&[json!({ "type": "custom-title", "customTitle": long })])
                .unwrap()
                .chars()
                .count(),
            256
        );
        assert_eq!(title(&[]), None);
    }

    #[test]
    fn the_main_chain_skips_rewound_branches_and_meta() {
        let entries = vec![
            json!({ "type": "user", "uuid": "a", "parentUuid": null, "message": { "content": "hi" } }),
            json!({ "type": "assistant", "uuid": "b", "parentUuid": "a", "message": { "content": [] } }),
            json!({ "type": "user", "uuid": "c", "parentUuid": "b", "message": { "content": "abandoned" } }),
            json!({ "type": "attachment", "uuid": "d", "parentUuid": "b" }),
            json!({ "type": "user", "uuid": "e", "parentUuid": "d", "isMeta": true, "message": { "content": "meta" } }),
            json!({ "type": "user", "uuid": "f", "parentUuid": "e", "message": { "content": "kept" } }),
            json!({ "type": "ai-title", "aiTitle": "t" }),
        ];
        let uuids: Vec<&str> = main_chain(&entries)
            .iter()
            .map(|e| e["uuid"].as_str().unwrap())
            .collect();
        assert_eq!(uuids, ["a", "b", "f"]);
    }

    #[test]
    fn local_command_markers_are_stripped() {
        assert_eq!(
            strip_markers(
                "<command-name>/cost</command-name> <b>keep</b><local-command-stdout>$1</local-command-stdout>"
            ),
            " <b>keep</b>"
        );
        assert_eq!(
            strip_markers("a < b <command-name>open"),
            "a < b <command-name>open"
        );
    }
}
