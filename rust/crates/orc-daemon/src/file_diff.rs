//! One file's edits in a chat, for showing its diff:
//! `GET /api/v1/sessions/{id}/conversation/file-diff?path=&turnId=`.
//!
//! An edit tool call keeps the text before and after each of its edits in its
//! activity's `detail.edits` (see [`tool_edits_value`]). The snapshot leaves
//! that out, since it can be large; this endpoint reads it back for one path,
//! in the order the edits happened, optionally for one turn only.
//!
//! A tool call from before the text was kept falls back on its raw input when
//! that has Claude Code's shapes (`Edit`, `MultiEdit`, `Write`). Otherwise the
//! edit still shows, marked `omitted`, so the diff never silently skips one.

use chrono::{DateTime, Utc};
use orc_acp::FileDiff;
use orc_store::conversation::ActivityRecord;
use serde::Serialize;
use serde_json::{Value, json};

/// Past this many bytes (before and after together) an edit's text is not
/// kept; its line counts still are.
pub const MAX_EDIT_TEXT: usize = 256 * 1024;

/// The `detail.edits` value for a tool call's edits: each one's path and its
/// text before and after (`oldText` is null for a file the edit created).
pub fn tool_edits_value(diffs: &[FileDiff]) -> Value {
    let edits: Vec<Value> = diffs
        .iter()
        .map(|d| {
            let size = d.new_text.len() + d.old_text.as_ref().map_or(0, String::len);
            if size > MAX_EDIT_TEXT {
                json!({ "path": d.path, "omitted": true })
            } else {
                json!({ "path": d.path, "oldText": d.old_text, "newText": d.new_text })
            }
        })
        .collect();
    json!(edits)
}

/// One edit of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEdit {
    pub activity_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub at: DateTime<Utc>,
    /// `added`, `modified` or `deleted`.
    pub status: String,
    /// The text the edit replaced; absent for a file it created, or when omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    /// The text after the edit; absent when omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_text: Option<String>,
    /// The edit happened but its text was not kept (too large, or recorded
    /// before the text was kept, by an agent whose input is not understood).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub omitted: bool,
}

/// `path` names the same file as `candidate`: equal, or one is the other with
/// leading folders cut at a `/` (a path relative to the worktree against the
/// agent's absolute one). Backslashes count as slashes; a drive path folds case.
pub fn same_file(path: &str, candidate: &str) -> bool {
    let norm = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_string();
    let drive =
        |s: &str| s.len() >= 2 && s.as_bytes()[1] == b':' && s.as_bytes()[0].is_ascii_alphabetic();
    let (mut a, mut b) = (norm(path), norm(candidate));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if drive(&a) || drive(&b) {
        a = a.to_lowercase();
        b = b.to_lowercase();
    }
    if a == b {
        return true;
    }
    let (short, long) = if a.len() < b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    // A relative path can match an absolute one; two absolute paths must be equal.
    !short.starts_with('/')
        && !drive(short)
        && long.ends_with(short.as_str())
        && long.as_bytes()[long.len() - short.len() - 1] == b'/'
}

fn status_of(old: Option<&str>, new: &str) -> &'static str {
    match old {
        None => "added",
        Some(_) if new.is_empty() => "deleted",
        Some(_) => "modified",
    }
}

/// The paths a tool call names: its edits, its counts, its locations and its raw input.
fn named_paths(detail: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["edits", "diff"] {
        if let Some(list) = detail[key].as_array() {
            out.extend(
                list.iter()
                    .filter_map(|e| e["path"].as_str().map(str::to_string)),
            );
        }
    }
    if let Some(list) = detail["locations"].as_array() {
        out.extend(list.iter().filter_map(|l| l.as_str().map(str::to_string)));
    }
    for key in ["file_path", "path", "filePath"] {
        if let Some(p) = detail["rawInput"][key].as_str() {
            out.push(p.to_string());
        }
    }
    out
}

/// Text pairs from Claude Code's raw tool input, for a tool call recorded
/// before its edits' text was kept: `Edit` (`old_string`/`new_string`),
/// `MultiEdit` (`edits`), `Write` (`content`).
fn raw_input_edits(raw: &Value) -> Vec<(Option<String>, String)> {
    let text = |v: &Value| v.as_str().map(str::to_string);
    if let (Some(old), Some(new)) = (text(&raw["old_string"]), text(&raw["new_string"])) {
        return vec![(Some(old), new)];
    }
    if let Some(edits) = raw["edits"].as_array() {
        let pairs: Vec<_> = edits
            .iter()
            .filter_map(|e| Some((Some(text(&e["old_string"])?), text(&e["new_string"])?)))
            .collect();
        if !pairs.is_empty() {
            return pairs;
        }
    }
    if let Some(content) = text(&raw["content"]) {
        return vec![(None, content)];
    }
    Vec::new()
}

/// The edits of `path` in these activities, in the order they happened.
/// `turn`: only that turn's. A failed or cancelled tool call changed nothing.
pub fn file_edits(activities: &[ActivityRecord], path: &str, turn: Option<&str>) -> Vec<FileEdit> {
    let mut ordered: Vec<&ActivityRecord> = activities
        .iter()
        .filter(|a| a.activity_kind == "file_change")
        .filter(|a| a.status != "failed" && a.status != "cancelled")
        .filter(|a| turn.is_none_or(|t| a.turn_id.as_deref() == Some(t)))
        .collect();
    ordered.sort_by_key(|a| a.sequence);

    let mut out = Vec::new();
    for a in ordered {
        let edit =
            |status: &str, old: Option<String>, new: Option<String>, omitted: bool| FileEdit {
                activity_id: a.id.clone(),
                turn_id: a.turn_id.clone(),
                at: a.created_at,
                status: status.to_string(),
                old_text: old,
                new_text: new,
                omitted,
            };
        if let Some(kept) = a.detail["edits"].as_array() {
            let mut last: Option<(Option<&str>, Option<&str>)> = None;
            for e in kept
                .iter()
                .filter(|e| e["path"].as_str().is_some_and(|p| same_file(path, p)))
            {
                let (old, new) = (e["oldText"].as_str(), e["newText"].as_str());
                // An agent may send the same edit again in one update.
                if last == Some((old, new)) {
                    continue;
                }
                last = Some((old, new));
                if e["omitted"].as_bool() == Some(true) {
                    out.push(edit(&stat_status(&a.detail, path), None, None, true));
                } else {
                    let new = new.unwrap_or("");
                    out.push(edit(
                        status_of(old, new),
                        old.map(str::to_string),
                        Some(new.to_string()),
                        false,
                    ));
                }
            }
            continue;
        }
        if !named_paths(&a.detail).iter().any(|p| same_file(path, p)) {
            continue;
        }
        let raw = &a.detail["rawInput"];
        let raw_path = ["file_path", "path", "filePath"]
            .iter()
            .find_map(|k| raw[*k].as_str());
        let pairs = if raw_path.is_none_or(|p| same_file(path, p)) {
            raw_input_edits(raw)
        } else {
            Vec::new()
        };
        if pairs.is_empty() {
            out.push(edit(&stat_status(&a.detail, path), None, None, true));
        }
        for (old, new) in pairs {
            out.push(edit(status_of(old.as_deref(), &new), old, Some(new), false));
        }
    }
    out
}

/// How the tool call's counts say the file changed, or `modified`.
fn stat_status(detail: &Value, path: &str) -> String {
    detail["diff"]
        .as_array()
        .and_then(|files| {
            files
                .iter()
                .filter(|f| f["path"].as_str().is_some_and(|p| same_file(path, p)))
                .find_map(|f| f["status"].as_str())
        })
        .unwrap_or("modified")
        .to_string()
}

/// Drops the kept edit text from an activity's detail, for the snapshot.
pub fn without_edit_text(detail: &Value) -> Value {
    match detail.as_object() {
        Some(map) if map.contains_key("edits") => {
            let mut map = map.clone();
            map.remove("edits");
            Value::Object(map)
        }
        _ => detail.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn activity(seq: i64, turn: &str, status: &str, detail: Value) -> ActivityRecord {
        ActivityRecord {
            id: format!("act-{seq}"),
            session_id: "s".into(),
            turn_id: Some(turn.into()),
            sequence: seq,
            revision: 1,
            activity_kind: "file_change".into(),
            status: status.into(),
            summary: String::new(),
            detail,
            request_id: String::new(),
            provider_item_id: String::new(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn diff(path: &str, old: Option<&str>, new: &str) -> FileDiff {
        FileDiff {
            path: path.into(),
            old_text: old.map(str::to_string),
            new_text: new.into(),
        }
    }

    #[test]
    fn paths_match_relative_to_absolute() {
        assert!(same_file("/r/src/a.rs", "/r/src/a.rs"));
        assert!(same_file("src/a.rs", "/r/src/a.rs"));
        assert!(same_file("src/a.rs", "C:\\r\\src\\a.rs"));
        assert!(same_file("C:/R/src/a.rs", "c:\\r\\src\\a.rs"));
        assert!(same_file("Src/A.rs", "C:\\r\\src\\a.rs"));
        assert!(!same_file("a.rs", "/r/src/ba.rs"));
        assert!(
            !same_file("/x/src/a.rs", "/r/src/a.rs"),
            "two absolute paths must be equal"
        );
        assert!(!same_file("", "/r/a.rs"));
    }

    #[test]
    fn kept_edits_come_back_in_order_for_one_turn() {
        let activities = [
            activity(
                3,
                "t1",
                "completed",
                json!({ "edits": tool_edits_value(&[diff("/r/a.rs", Some("b\n"), "c\n")]) }),
            ),
            activity(
                1,
                "t1",
                "completed",
                json!({ "edits": tool_edits_value(&[
                diff("/r/a.rs", None, "a\nb\n"),
                diff("/r/other.rs", None, "x\n"),
            ]) }),
            ),
            activity(
                2,
                "t1",
                "failed",
                json!({ "edits": tool_edits_value(&[diff("/r/a.rs", Some("a\n"), "z\n")]) }),
            ),
            activity(
                4,
                "t2",
                "completed",
                json!({ "edits": tool_edits_value(&[diff("/r/a.rs", Some("c\n"), "")]) }),
            ),
        ];
        let short = |edits: Vec<FileEdit>| -> Vec<(String, String, Option<String>)> {
            edits
                .into_iter()
                .map(|e| (e.activity_id, e.status, e.new_text))
                .collect()
        };
        assert_eq!(
            short(file_edits(&activities, "a.rs", Some("t1"))),
            [
                ("act-1".into(), "added".into(), Some("a\nb\n".into())),
                ("act-3".into(), "modified".into(), Some("c\n".into())),
            ]
        );
        let all = file_edits(&activities, "/r/a.rs", None);
        assert_eq!(all.len(), 3);
        assert_eq!(all[2].status, "deleted");
    }

    #[test]
    fn an_older_edit_falls_back_on_claude_codes_raw_input() {
        let activities = [
            activity(
                1,
                "t1",
                "completed",
                json!({
                    "rawInput": { "file_path": "/r/a.rs", "old_string": "x", "new_string": "y" },
                    "diff": [{ "path": "/r/a.rs", "status": "modified", "additions": 1, "deletions": 1 }],
                }),
            ),
            activity(
                2,
                "t1",
                "completed",
                json!({
                    "rawInput": { "file_path": "/r/a.rs", "edits": [
                        { "old_string": "1", "new_string": "2" },
                        { "old_string": "3", "new_string": "4" },
                    ] },
                }),
            ),
            activity(
                3,
                "t1",
                "completed",
                json!({ "rawInput": { "file_path": "/r/a.rs", "content": "all\n" } }),
            ),
            activity(
                4,
                "t1",
                "completed",
                json!({ "locations": ["/r/a.rs"], "rawInput": { "cmd": "?" } }),
            ),
        ];
        let edits = file_edits(&activities, "/r/a.rs", None);
        let short: Vec<_> = edits
            .iter()
            .map(|e| (e.old_text.as_deref(), e.new_text.as_deref(), e.omitted))
            .collect();
        assert_eq!(
            short,
            [
                (Some("x"), Some("y"), false),
                (Some("1"), Some("2"), false),
                (Some("3"), Some("4"), false),
                (None, Some("all\n"), false),
                (None, None, true),
            ]
        );
    }

    #[test]
    fn a_huge_edit_keeps_only_its_path() {
        let big = "x".repeat(MAX_EDIT_TEXT + 1);
        let kept = tool_edits_value(&[diff("/r/big.txt", None, &big)]);
        assert_eq!(kept, json!([{ "path": "/r/big.txt", "omitted": true }]));
        let activities = [activity(
            1,
            "t1",
            "completed",
            json!({
                "edits": kept,
                "diff": [{ "path": "/r/big.txt", "status": "added", "additions": 1, "deletions": 0 }],
            }),
        )];
        let edits = file_edits(&activities, "/r/big.txt", None);
        assert_eq!(edits.len(), 1);
        assert!(edits[0].omitted);
        assert_eq!(edits[0].status, "added");
    }

    #[test]
    fn the_snapshot_leaves_the_text_out() {
        let detail = json!({ "text": "t", "edits": [{ "path": "a" }] });
        assert_eq!(without_edit_text(&detail), json!({ "text": "t" }));
        assert_eq!(without_edit_text(&json!({ "a": 1 })), json!({ "a": 1 }));
    }
}
