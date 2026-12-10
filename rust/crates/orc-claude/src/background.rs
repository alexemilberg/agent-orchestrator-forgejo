//! Claude Code's background work, for the extension requests orc's runtime
//! patches added to `claude-agent-acp` (`_ao/session/background_tasks`,
//! `_ao/session/background_task_output`, `_ao/session/stop_background_task`
//! and `_ao/session/can_hibernate`).
//!
//! The background set comes from `background_tasks_changed` (a full
//! snapshot); `task_started`, `task_updated` and `task_notification` enrich
//! it and end tasks, which stay listed for 30 seconds after. A background
//! shell's output file is named in the result that launched it ("Output is
//! being written to: <path>") or in its end notice.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// How long an ended task stays listed.
const RECENT: Duration = Duration::from_secs(30);
/// Claude Code starts a cycle of its own shortly after a task ends (to answer
/// its notification); until then the session is not idle for good.
const CYCLE_HOLD: Duration = Duration::from_secs(10);
const MAX_KNOWN: usize = 512;
const MAX_RECENT: usize = 128;

#[derive(Debug, Clone)]
struct Task {
    id: String,
    run_id: Option<String>,
    kind: &'static str,
    description: String,
    state: String,
    started_at: String,
    ended_at: Option<String>,
    ended: Option<Instant>,
    ambient: bool,
    background: bool,
}

#[derive(Debug, Default)]
pub struct Background {
    /// Every task seen lately, by id.
    known: HashMap<String, Task>,
    /// Ids in the latest snapshot.
    native: HashSet<String>,
    /// Running background tasks, in order.
    live: Vec<String>,
    /// Ended background tasks, in order.
    recent: Vec<Task>,
    /// A snapshot arrived: an empty list now means none.
    ready: bool,
    /// Tasks started and not yet ended (foreground ones too).
    started: HashSet<String>,
    task_ended: Option<Instant>,
    /// Background launches: their command and output file.
    launches: HashMap<String, (Option<String>, Option<PathBuf>)>,
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn same_run(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

impl Background {
    /// Takes a `system` message about tasks (others are ignored).
    pub fn observe(&mut self, message: &Value) {
        let subtype = message["subtype"].as_str().unwrap_or("");
        let task_id = message["task_id"].as_str().unwrap_or("").to_string();
        let run_id = message["run_id"].as_str();
        self.prune();
        match subtype {
            "background_tasks_changed" => {
                for id in self.native.drain() {
                    if let Some(t) = self.known.get_mut(&id) {
                        t.ended = Some(Instant::now());
                    }
                }
                self.live.clear();
                for task in message["tasks"].as_array().into_iter().flatten() {
                    let Some(id) = task["task_id"].as_str() else {
                        continue;
                    };
                    let previous = self.known.get(id);
                    let same = same_run(
                        task["run_id"].as_str(),
                        previous.and_then(|p| p.run_id.as_deref()),
                    );
                    let record = Task {
                        id: id.to_string(),
                        run_id: task["run_id"]
                            .as_str()
                            .map(str::to_string)
                            .or_else(|| previous.filter(|_| same).and_then(|p| p.run_id.clone())),
                        kind: match task["task_type"].as_str() {
                            Some("local_bash") => "shell",
                            Some("local_agent") => "agent",
                            _ => "other",
                        },
                        description: task["description"].as_str().unwrap_or("").to_string(),
                        state: "running".into(),
                        started_at: previous
                            .filter(|_| same)
                            .map(|p| p.started_at.clone())
                            .unwrap_or_else(now_iso),
                        ended_at: None,
                        ended: None,
                        ambient: task["ambient"] == true
                            || (same && previous.is_some_and(|p| p.ambient)),
                        background: true,
                    };
                    self.native.insert(record.id.clone());
                    self.recent.retain(|t| t.id != record.id);
                    if !record.ambient {
                        self.live.push(record.id.clone());
                    }
                    self.known.insert(record.id.clone(), record);
                }
                self.ready = true;
            }
            "task_started" => {
                self.started.insert(task_id.clone());
                let replace = self
                    .known
                    .get(&task_id)
                    .is_none_or(|t| !same_run(run_id, t.run_id.as_deref()));
                if replace {
                    self.known.insert(
                        task_id.clone(),
                        Task {
                            id: task_id.clone(),
                            run_id: run_id.map(str::to_string),
                            kind: "other",
                            description: message["description"].as_str().unwrap_or("").to_string(),
                            state: "running".into(),
                            started_at: now_iso(),
                            ended_at: None,
                            ended: None,
                            ambient: false,
                            background: false,
                        },
                    );
                }
                if let Some(t) = self.known.get_mut(&task_id) {
                    t.ambient |= message["ambient"] == true || message["skip_transcript"] == true;
                    if t.ambient {
                        self.live.retain(|id| *id != task_id);
                    }
                }
            }
            "task_updated" | "task_notification" => {
                let status = if subtype == "task_notification" {
                    message["status"].as_str()
                } else {
                    message["patch"]["status"].as_str()
                };
                let ended = matches!(status, Some("completed" | "failed" | "killed" | "stopped"));
                if ended && self.started.remove(&task_id) {
                    self.task_ended = Some(Instant::now());
                }
                let Some(record) = self.known.get(&task_id).cloned() else {
                    return;
                };
                if !record.background || !same_run(run_id, record.run_id.as_deref()) {
                    return;
                }
                if subtype == "task_notification"
                    && record.kind == "shell"
                    && let Some(path) = message["output_file"].as_str().filter(|p| !p.is_empty())
                {
                    self.launches.entry(task_id.clone()).or_default().1 = Some(PathBuf::from(path));
                }
                if ended {
                    self.live.retain(|id| *id != task_id);
                    if !record.ambient && !self.recent.iter().any(|t| t.id == task_id) {
                        let state = if status == Some("killed") {
                            "stopped"
                        } else {
                            status.unwrap_or("completed")
                        };
                        self.recent.push(Task {
                            state: state.to_string(),
                            ended_at: Some(now_iso()),
                            ended: Some(Instant::now()),
                            ..record
                        });
                    }
                }
            }
            _ => {}
        }
        while self.recent.len() > MAX_RECENT {
            self.recent.remove(0);
        }
    }

    fn prune(&mut self) {
        let now = Instant::now();
        self.recent
            .retain(|t| t.ended.is_none_or(|e| now.duration_since(e) < RECENT));
        let native = &self.native;
        self.known.retain(|id, t| {
            native.contains(id) || t.ended.is_none_or(|e| now.duration_since(e) < RECENT)
        });
        if self.known.len() > MAX_KNOWN {
            let extra: Vec<String> = self
                .known
                .keys()
                .filter(|id| !self.native.contains(*id))
                .take(self.known.len() - MAX_KNOWN)
                .cloned()
                .collect();
            for id in extra {
                self.known.remove(&id);
            }
        }
    }

    /// Records a background launch from its tool result: the command and,
    /// when the result names it, the output file (`<task id>.output`).
    pub fn note_launch(&mut self, command: Option<&str>, result_text: &str) {
        let Some(task_id) = launched_task_id(result_text) else {
            return;
        };
        let path = output_path(result_text, &format!("{task_id}.output"));
        let entry = self.launches.entry(task_id).or_default();
        if let Some(command) = command {
            entry.0 = Some(command.to_string());
        }
        if path.is_some() {
            entry.1 = path.map(PathBuf::from);
        }
    }

    /// `_ao/session/background_tasks`: `None` before the first snapshot
    /// (no events does not prove there are none).
    pub fn snapshot(&mut self) -> Option<Value> {
        if !self.ready {
            return None;
        }
        self.prune();
        let live = self.live.iter().filter_map(|id| self.known.get(id));
        let tasks: Vec<Value> = live
            .chain(self.recent.iter())
            .map(|t| {
                json!({
                    "id": t.id, "runId": t.run_id, "kind": t.kind, "description": t.description,
                    "command": self.launches.get(&t.id).and_then(|l| l.0.clone()),
                    "state": t.state, "startedAt": t.started_at, "endedAt": t.ended_at,
                    "stoppable": t.state == "running",
                })
            })
            .collect();
        Some(json!({ "tasks": tasks }))
    }

    pub fn is_live(&self, task_id: &str) -> bool {
        self.live.iter().any(|id| id == task_id)
    }

    /// The output file Claude Code named for a task (never a path from a request).
    pub fn output_file(&self, task_id: &str) -> Option<PathBuf> {
        self.launches.get(task_id).and_then(|l| l.1.clone())
    }

    /// Whether the session may be put to sleep: Claude Code idle, no task
    /// running, and none ended so recently that a follow-up cycle may start.
    pub fn can_hibernate(&self, claude_idle: bool) -> bool {
        let cycle_pending = self.task_ended.is_some_and(|e| e.elapsed() < CYCLE_HOLD);
        claude_idle && !cycle_pending && self.started.is_empty()
    }
}

/// The task id a background launch's result names ("... with ID: b8k2x").
fn launched_task_id(text: &str) -> Option<String> {
    let at = text.find("with ID: ")? + "with ID: ".len();
    let id: String = text[at..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    (!id.is_empty()).then_some(id)
}

fn is_path_root(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with('/')
        || path.starts_with("\\\\")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'\\' || b[2] == b'/'))
}

/// The output file a launch result names: from "written to:" to the first
/// `file_name` after it, else from the nearest path root before it. Paths may
/// hold spaces (a Windows profile such as `C:\Users\Jane Doe`).
pub fn output_path(text: &str, file_name: &str) -> Option<String> {
    let ends_at = |line: &str, from: usize| {
        let mut search = from;
        while let Some(found) = line[search..].find(file_name) {
            let end = search + found;
            if end > 0 && matches!(line.as_bytes()[end - 1], b'/' | b'\\') {
                return Some(end + file_name.len());
            }
            search = end + 1;
        }
        None
    };
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(at) = lower.find("written to:") {
            let start = at + "written to:".len();
            let start = start + line[start..].len() - line[start..].trim_start().len();
            if let Some(end) = ends_at(line, start) {
                let path = line[start..end].trim_start_matches(['\'', '"', '(']);
                if is_path_root(path) {
                    return Some(path.to_string());
                }
            }
            continue;
        }
        let Some(end) = ends_at(line, 0) else {
            continue;
        };
        let head = &line[..end];
        let mut starts: Vec<usize> = vec![0];
        for (i, c) in head.char_indices() {
            if matches!(c, ' ' | '\t' | '\'' | '"' | '(') {
                starts.push(i + 1);
            }
        }
        for start in starts.into_iter().rev() {
            if is_path_root(&head[start..]) {
                return Some(head[start..].to_string());
            }
        }
    }
    None
}

/// The tail of a task's output file (at most `max_bytes`, starting on a whole
/// line): `{output, truncated}`. `None` when it is gone, not a regular file, a
/// symlink, or on a network share.
pub fn read_output(path: &Path, max_bytes: u64) -> Option<Value> {
    use std::io::{Read, Seek, SeekFrom};
    let text = path.to_string_lossy();
    if text.starts_with("\\\\") || text.starts_with("//") {
        return None;
    }
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let start = size.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let mut output = String::from_utf8_lossy(&bytes).into_owned();
    if start > 0
        && let Some(at) = output.trim_end_matches(['\r', '\n']).find('\n')
    {
        output = output[at + 1..].to_string();
    }
    Some(json!({ "output": output, "truncated": start > 0 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot_ids(b: &mut Background) -> Vec<(String, String)> {
        b.snapshot().unwrap()["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                (
                    t["id"].as_str().unwrap().into(),
                    t["state"].as_str().unwrap().into(),
                )
            })
            .collect()
    }

    #[test]
    fn tasks_run_end_and_stay_listed() {
        let mut b = Background::default();
        assert!(b.snapshot().is_none(), "unknown until a snapshot");
        assert!(b.can_hibernate(true));
        b.observe(&json!({ "subtype": "task_started", "task_id": "b1", "description": "sleep" }));
        assert!(!b.can_hibernate(true), "a task runs");
        b.observe(&json!({ "subtype": "background_tasks_changed",
            "tasks": [{ "task_id": "b1", "task_type": "local_bash", "description": "sleep 60" }] }));
        assert_eq!(snapshot_ids(&mut b), [("b1".into(), "running".into())]);
        assert!(b.is_live("b1"));
        b.note_launch(
            Some("sleep 60"),
            "Command running in background with ID: b1. Output is being written to: C:\\Users\\Jane Doe\\tasks\\b1.output",
        );
        assert_eq!(
            b.output_file("b1"),
            Some(PathBuf::from("C:\\Users\\Jane Doe\\tasks\\b1.output"))
        );
        b.observe(
            &json!({ "subtype": "task_notification", "task_id": "b1", "status": "killed",
            "output_file": "/tmp/b1.output" }),
        );
        assert_eq!(snapshot_ids(&mut b), [("b1".into(), "stopped".into())]);
        assert!(!b.is_live("b1"));
        assert!(!b.can_hibernate(true), "a follow-up cycle may start");
        assert!(!b.can_hibernate(false));
        assert_eq!(b.snapshot().unwrap()["tasks"][0]["command"], "sleep 60");
    }

    #[test]
    fn output_paths_are_found_in_launch_text() {
        assert_eq!(
            output_path(
                "Output is being written to: /tmp/a b/x1.output.",
                "x1.output"
            )
            .as_deref(),
            Some("/tmp/a b/x1.output")
        );
        assert_eq!(
            output_path("see '/tmp/t/x1.output' for details", "x1.output").as_deref(),
            Some("/tmp/t/x1.output")
        );
        assert_eq!(output_path("x1.output", "x1.output"), None);
        assert_eq!(
            launched_task_id("with ID: abc-1. Output"),
            Some("abc-1".into())
        );
    }

    #[test]
    fn output_tails_start_on_a_whole_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.output");
        std::fs::write(&path, "first line\nsecond line\nthird\n").unwrap();
        let all = read_output(&path, 1024).unwrap();
        assert_eq!(all["truncated"], false);
        let tail = read_output(&path, 15).unwrap();
        assert_eq!(tail["output"], "third\n");
        assert_eq!(tail["truncated"], true);
        assert!(read_output(&dir.path().join("gone"), 10).is_none());
        assert!(read_output(dir.path(), 10).is_none());
    }
}
