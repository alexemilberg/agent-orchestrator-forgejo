//! What a turn changed on disk, as the Go API reports it
//! (`ConversationTurnDiff`): per file, its path, how it changed, and how many
//! lines were added and removed.
//!
//! An ACP agent reports each edit as `diff` content on its tool call (the text
//! before and after). Each tool call keeps its own counts in its activity's
//! `detail.diff`; a turn's summary adds up its tool calls' counts per path when
//! the snapshot is read, so it needs no column of its own and survives a
//! restart mid-turn. As the Go driver: within one tool call the last edit of a
//! path wins (an agent re-sends the whole content); across tool calls the
//! counts add up.
//!
//! Only what the agent reports through its edit tools counts. A file changed
//! by a shell command does not show, as in the Go daemon's ACP driver.

use std::collections::HashMap;

use orc_acp::FileDiff;
use orc_store::conversation::ActivityRecord;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// One changed file (`ConversationDiffFile`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffFile {
    pub path: String,
    /// `added`, `modified` or `deleted`.
    pub status: String,
    pub additions: u64,
    pub deletions: u64,
}

/// The files one tool call edited, one entry per path (its last edit wins).
pub fn tool_files(diffs: &[FileDiff]) -> Vec<DiffFile> {
    let mut out: Vec<DiffFile> = Vec::new();
    for diff in diffs {
        let file = file_stat(diff);
        match out.iter_mut().find(|f| f.path == file.path) {
            Some(seen) => *seen = file,
            None => out.push(file),
        }
    }
    out
}

/// The `detail.diff` value for a tool call's edits.
pub fn tool_files_value(diffs: &[FileDiff]) -> Value {
    json!(tool_files(diffs))
}

fn file_stat(diff: &FileDiff) -> DiffFile {
    let status = match &diff.old_text {
        None => "added",
        Some(_) if diff.new_text.is_empty() => "deleted",
        Some(_) => "modified",
    };
    let (additions, deletions) = line_delta(diff.old_text.as_deref().unwrap_or(""), &diff.new_text);
    DiffFile {
        path: diff.path.clone(),
        status: status.into(),
        additions,
        deletions,
    }
}

/// Past this many line comparisons the middle of an edit counts as wholly
/// replaced rather than being matched line by line.
const MAX_COMPARISONS: usize = 16_000_000;

/// Lines added and removed going from `old` to `new`.
pub fn line_delta(old: &str, new: &str) -> (u64, u64) {
    if old == new {
        return (0, 0);
    }
    let old = split_lines(old);
    let new = split_lines(new);
    // An edit usually touches a few lines of a long file: what both sides
    // share at the start and the end is unchanged, and leaves little to match.
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[prefix..], &new[prefix..]);
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old, new) = (&old[..old.len() - suffix], &new[..new.len() - suffix]);
    if old.is_empty() || new.is_empty() || old.len().saturating_mul(new.len()) > MAX_COMPARISONS {
        return (new.len() as u64, old.len() as u64);
    }
    let common = lcs_len(old, new);
    ((new.len() - common) as u64, (old.len() - common) as u64)
}

fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.split('\n').collect()
}

fn lcs_len(a: &[&str], b: &[&str]) -> usize {
    let mut prev = vec![0usize; b.len() + 1];
    let mut curr = vec![0usize; b.len() + 1];
    for x in a {
        for (j, y) in b.iter().enumerate() {
            curr[j + 1] = if x == y {
                prev[j] + 1
            } else {
                prev[j + 1].max(curr[j])
            };
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

/// Each turn's changed files (`ConversationTurnDiff`), by turn id, from its
/// tool calls in the order they happened. A failed or cancelled tool call
/// changed nothing. Turns without an edit are absent.
pub fn turn_diffs(activities: &[ActivityRecord]) -> HashMap<String, Value> {
    let mut by_turn: HashMap<&str, Vec<DiffFile>> = HashMap::new();
    let mut ordered: Vec<&ActivityRecord> = activities.iter().collect();
    ordered.sort_by_key(|a| a.sequence);
    for activity in ordered {
        let Some(turn) = activity.turn_id.as_deref() else {
            continue;
        };
        if activity.status == "failed" || activity.status == "cancelled" {
            continue;
        }
        let Ok(files) = serde_json::from_value::<Vec<DiffFile>>(activity.detail["diff"].clone())
        else {
            continue;
        };
        let turn_files = by_turn.entry(turn).or_default();
        for file in files {
            match turn_files.iter_mut().find(|f| f.path == file.path) {
                Some(seen) => {
                    seen.additions += file.additions;
                    seen.deletions += file.deletions;
                    // A file this turn created stays created however often it
                    // is edited after, unless it is deleted again.
                    if !(seen.status == "added" && file.status == "modified") {
                        seen.status = file.status;
                    }
                }
                None => turn_files.push(file),
            }
        }
    }
    by_turn
        .into_iter()
        .filter(|(_, files)| !files.is_empty())
        .map(|(turn, files)| (turn.to_string(), json!({ "files": files })))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn diff(path: &str, old: Option<&str>, new: &str) -> FileDiff {
        FileDiff {
            path: path.into(),
            old_text: old.map(str::to_string),
            new_text: new.into(),
        }
    }

    #[test]
    fn line_deltas() {
        assert_eq!(line_delta("a\nb\n", "a\nb\n"), (0, 0));
        assert_eq!(line_delta("", "a\nb\nc\n"), (3, 0));
        assert_eq!(line_delta("a\nb\n", ""), (0, 2));
        assert_eq!(line_delta("a\nb\nc\n", "a\nB\nc\n"), (1, 1));
        assert_eq!(line_delta("a\nb\nc\n", "a\nc\n"), (0, 1));
        assert_eq!(line_delta("x\na\ny\nb\nz\n", "x\nb\ny\na\nz\n"), (2, 2));
        // A missing final newline is not a changed line.
        assert_eq!(line_delta("a\nb", "a\nb\nc"), (1, 0));
    }

    #[test]
    fn a_huge_rewrite_counts_without_matching_every_line() {
        let old: String = (0..5000).map(|i| format!("old {i}\n")).collect();
        let new: String = (0..5000).map(|i| format!("new {i}\n")).collect();
        assert_eq!(line_delta(&old, &new), (5000, 5000));
    }

    #[test]
    fn a_tool_call_keeps_its_last_edit_of_a_path() {
        let files = tool_files(&[
            diff("/r/a.rs", Some("a\n"), "b\n"),
            diff("/r/new.rs", None, "x\ny\n"),
            diff("/r/a.rs", Some("a\n"), "b\nc\n"),
            diff("/r/gone.rs", Some("x\n"), ""),
        ]);
        let short: Vec<_> = files
            .iter()
            .map(|f| (f.path.as_str(), f.status.as_str(), f.additions, f.deletions))
            .collect();
        assert_eq!(
            short,
            [
                ("/r/a.rs", "modified", 2, 1),
                ("/r/new.rs", "added", 2, 0),
                ("/r/gone.rs", "deleted", 0, 1),
            ]
        );
    }

    fn activity(seq: i64, turn: &str, status: &str, diffs: &[FileDiff]) -> ActivityRecord {
        ActivityRecord {
            id: format!("act-{seq}"),
            session_id: "s".into(),
            turn_id: Some(turn.into()),
            sequence: seq,
            revision: 1,
            activity_kind: "file_change".into(),
            status: status.into(),
            summary: String::new(),
            detail: if diffs.is_empty() {
                json!({})
            } else {
                json!({ "diff": tool_files_value(diffs) })
            },
            request_id: String::new(),
            provider_item_id: String::new(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn a_turn_adds_up_its_edits_per_path() {
        let activities = [
            activity(5, "t1", "completed", &[diff("/r/b.rs", Some("1\n"), "2\n")]),
            activity(2, "t1", "completed", &[diff("/r/new.rs", None, "x\n")]),
            activity(
                3,
                "t1",
                "failed",
                &[diff("/r/rejected.rs", Some("a\n"), "b\n")],
            ),
            activity(
                4,
                "t1",
                "running",
                &[diff("/r/new.rs", Some("x\n"), "x\ny\n")],
            ),
            activity(6, "t1", "completed", &[]),
            activity(7, "t2", "cancelled", &[diff("/r/c.rs", Some("a\n"), "b\n")]),
        ];
        let diffs = turn_diffs(&activities);
        assert_eq!(
            diffs["t1"],
            json!({ "files": [
                { "path": "/r/new.rs", "status": "added", "additions": 2, "deletions": 0 },
                { "path": "/r/b.rs", "status": "modified", "additions": 1, "deletions": 1 },
            ] })
        );
        assert!(
            !diffs.contains_key("t2"),
            "a turn whose only edit was cancelled changed nothing"
        );
    }
}
