//! What the chat's Details rail shows, worked out from the conversation
//! snapshot and the session (after the main app's session inspector).
//! Everything here is already in the snapshot; the rail needs no endpoint
//! of its own.

use std::collections::HashMap;

use chrono::{DateTime, Local, Utc};

use crate::api::{Activity, Conversation, PlanEntry, SessionView, Turn};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Working,
    Waiting,
    Starting,
    Idle,
    Asleep,
    Ended,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatStatus {
    pub tone: StatusTone,
    pub label: &'static str,
    /// One line on what that means for the reader, when it is not obvious.
    pub hint: Option<&'static str>,
}

/// The newest turn.
#[derive(Clone, Debug, PartialEq)]
pub struct TurnSummary {
    pub id: String,
    pub state: String,
    /// When it started running (or was asked for, while it waits its turn).
    pub started_at: String,
    pub completed_at: Option<String>,
    /// Tool calls in this turn: commands, edits, other tools.
    pub tools: usize,
    pub running: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanSummary {
    pub entries: Vec<PlanEntry>,
    pub done: usize,
    pub total: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    /// Relative to the chat's worktree when it is inside it.
    pub path: String,
    pub edits: usize,
    /// The newest edit is still running.
    pub running: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedTone {
    Now,
    Good,
    Warn,
    Bad,
    Neutral,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedKind {
    Command,
    FileChange,
    McpTool,
    Approval,
    Turn,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeedEvent {
    pub key: String,
    /// The activity to scroll to in the chat, when there is one.
    pub activity_id: Option<String>,
    pub kind: FeedKind,
    pub label: String,
    pub tone: FeedTone,
    pub at: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Inspector {
    pub status: ChatStatus,
    pub turn: Option<TurnSummary>,
    pub turn_count: usize,
    pub plan: Option<PlanSummary>,
    pub files: Vec<ChangedFile>,
    pub commands: usize,
    /// Newest first, at most [`FEED_LIMIT`].
    pub feed: Vec<FeedEvent>,
    pub feed_total: usize,
}

/// The rail shows only the newest few; the chat has the rest.
pub const FEED_LIMIT: usize = 5;

fn is_tool(kind: &str) -> bool {
    matches!(kind, "command" | "file_change" | "mcp_tool")
}

pub fn chat_status(session: &SessionView, conversation: Option<&Conversation>) -> ChatStatus {
    let status = |tone, label, hint| ChatStatus { tone, label, hint };
    if session.is_terminated {
        return status(StatusTone::Ended, "Ended", Some("This chat has ended."));
    }
    if session.provision_error.is_some() {
        return status(
            StatusTone::Ended,
            "Did not start",
            Some("The agent could not be started."),
        );
    }
    if conversation.is_some_and(Conversation::pending_approval) {
        return status(
            StatusTone::Waiting,
            "Waiting for you",
            Some("Claude Code asks for permission."),
        );
    }
    let controller = conversation.map_or("connecting", |c| c.controller.as_str());
    if controller == "busy" || conversation.is_some_and(Conversation::running) {
        return status(StatusTone::Working, "Working", None);
    }
    match controller {
        "connecting" => status(StatusTone::Starting, "Starting", None),
        "hibernated" | "stopped" => status(
            StatusTone::Asleep,
            "Not running",
            Some("A message starts the agent again and resumes the chat."),
        ),
        _ => status(StatusTone::Idle, "Ready", None),
    }
}

/// The steps of the newest plan the agent reported, if it made one.
pub fn latest_plan(activities: &[Activity]) -> Option<PlanSummary> {
    let plan = activities
        .iter()
        .filter(|a| a.activity_kind == "plan")
        .max_by(|a, b| a.sequence.total_cmp(&b.sequence))?;
    let entries = plan.detail.as_ref()?.entries.clone();
    if entries.is_empty() {
        return None;
    }
    let done = entries.iter().filter(|e| e.status == "completed").count();
    Some(PlanSummary {
        total: entries.len(),
        entries,
        done,
    })
}

/// A path as the reader knows it: inside the worktree, relative to it; forward slashes.
pub fn display_path(path: &str, root: Option<&str>) -> String {
    let p = path.replace('\\', "/");
    let Some(root) = root else { return p };
    let r = root.replace('\\', "/");
    let r = r.trim_end_matches('/');
    let drive = r.len() >= 3
        && r.as_bytes()[1] == b':'
        && r.as_bytes()[2] == b'/'
        && r.as_bytes()[0].is_ascii_alphabetic();
    let prefix = format!("{r}/");
    let matches = if drive {
        p.to_lowercase().starts_with(&prefix.to_lowercase())
    } else {
        p.starts_with(&prefix)
    };
    if matches {
        p[prefix.len()..].to_owned()
    } else {
        p
    }
}

/// The files an edit touched: the tool call's locations, or, for an agent
/// that gives none, the path in its title ("Edit src/lib.rs").
fn edited_paths(activity: &Activity) -> Vec<String> {
    let locations: Vec<String> = activity
        .detail
        .as_ref()
        .map(|d| {
            d.locations
                .iter()
                .filter_map(|l| l.as_str())
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if !locations.is_empty() {
        return locations;
    }
    let summary = activity.summary.trim();
    let mut words = summary.splitn(2, char::is_whitespace);
    let verb = words.next().unwrap_or("").to_lowercase();
    if !matches!(
        verb.as_str(),
        "edit" | "write" | "create" | "delete" | "move" | "update"
    ) {
        return Vec::new();
    }
    let rest = words.next().unwrap_or("").trim_start();
    let rest = rest.strip_prefix('`').unwrap_or(rest);
    let path: String = rest
        .chars()
        .take_while(|c| *c != '`' && !c.is_whitespace())
        .collect();
    if path.is_empty() {
        Vec::new()
    } else {
        vec![path]
    }
}

/// Files edited in this chat, most recently edited first. Failed and cancelled edits do not count.
pub fn changed_files(activities: &[Activity], root: Option<&str>) -> Vec<ChangedFile> {
    let mut files: Vec<(ChangedFile, f64)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for a in activities {
        if a.activity_kind != "file_change" || a.status == "failed" || a.status == "cancelled" {
            continue;
        }
        for raw in edited_paths(a) {
            let path = display_path(&raw, root);
            let i = *index.entry(path.clone()).or_insert_with(|| {
                files.push((
                    ChangedFile {
                        path,
                        edits: 0,
                        running: false,
                    },
                    -1.0,
                ));
                files.len() - 1
            });
            let (file, last) = &mut files[i];
            file.edits += 1;
            if a.sequence > *last {
                *last = a.sequence;
                file.running = a.status == "running" || a.status == "pending";
            }
        }
    }
    files.sort_by(|a, b| b.1.total_cmp(&a.1));
    files.into_iter().map(|(f, _)| f).collect()
}

fn activity_tone(a: &Activity) -> FeedTone {
    if a.activity_kind == "approval" {
        if a.status == "pending" {
            return FeedTone::Warn;
        }
        return if a.chosen().is_some_and(|o| o.kind.starts_with("allow")) {
            FeedTone::Good
        } else {
            FeedTone::Neutral
        };
    }
    match a.status.as_str() {
        "running" | "pending" => FeedTone::Now,
        "completed" => FeedTone::Good,
        "failed" => FeedTone::Bad,
        _ => FeedTone::Neutral,
    }
}

fn approval_label(a: &Activity) -> String {
    if a.status == "pending" {
        return format!("Asks to: {}", a.summary);
    }
    match a.chosen() {
        Some(chosen) if a.status == "resolved" => format!("{}: {}", chosen.name, a.summary),
        _ => format!("No decision: {}", a.summary),
    }
}

pub fn parse_time(iso: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

/// Milliseconds between two timestamps, when both parse.
pub fn millis_between(start: &str, end: &str) -> Option<i64> {
    Some((parse_time(end)? - parse_time(start)?).num_milliseconds())
}

fn turn_event(turn: &Turn) -> Option<FeedEvent> {
    if !matches!(
        turn.state.as_str(),
        "completed" | "failed" | "interrupted" | "cancelled"
    ) {
        return None;
    }
    let completed = turn.completed_at.as_ref()?;
    let took = turn
        .started_at
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|started| {
            format!(
                " in {}",
                format_duration(millis_between(started, completed).unwrap_or(-1))
            )
        })
        .unwrap_or_default();
    let label = match turn.state.as_str() {
        "completed" => format!("Turn finished{took}"),
        "failed" => match turn.error_message.as_deref().filter(|m| !m.is_empty()) {
            Some(message) => format!("Turn failed: {message}"),
            None => "Turn failed".into(),
        },
        _ if turn.failure_code.as_deref() == Some("DAEMON_RESTARTED") => {
            "Turn stopped when the daemon restarted".into()
        }
        _ => "Turn stopped".into(),
    };
    Some(FeedEvent {
        key: format!("turn-{}", turn.id),
        activity_id: None,
        kind: FeedKind::Turn,
        label,
        tone: match turn.state.as_str() {
            "completed" => FeedTone::Good,
            "failed" => FeedTone::Bad,
            _ => FeedTone::Neutral,
        },
        at: completed.clone(),
    })
}

/// Tool calls, permission requests and turn ends, newest first. Thinking,
/// plans and notes stay in the chat.
pub fn activity_feed(conversation: Option<&Conversation>) -> Vec<FeedEvent> {
    let Some(c) = conversation else {
        return Vec::new();
    };
    let mut events: Vec<(f64, FeedEvent)> = Vec::new();
    for a in &c.activities {
        let kind = match a.activity_kind.as_str() {
            "command" => FeedKind::Command,
            "file_change" => FeedKind::FileChange,
            "mcp_tool" => FeedKind::McpTool,
            "approval" => FeedKind::Approval,
            _ => continue,
        };
        events.push((
            a.sequence,
            FeedEvent {
                key: a.id.clone(),
                activity_id: Some(a.id.clone()),
                kind,
                label: if kind == FeedKind::Approval {
                    approval_label(a)
                } else {
                    a.summary.clone()
                },
                tone: activity_tone(a),
                at: a.created_at.clone(),
            },
        ));
    }
    // A turn's end sorts after everything in it, so it lands on top of its own work.
    let mut last_in_turn: HashMap<&str, f64> = HashMap::new();
    let sequenced = c
        .activities
        .iter()
        .map(|a| (a.turn_id.as_deref(), a.sequence))
        .chain(
            c.messages
                .iter()
                .map(|m| (m.turn_id.as_deref(), m.sequence)),
        );
    for (turn, sequence) in sequenced {
        if let Some(turn) = turn {
            let entry = last_in_turn.entry(turn).or_insert(0.0);
            *entry = entry.max(sequence);
        }
    }
    for turn in &c.turns {
        if let Some(event) = turn_event(turn) {
            let last = last_in_turn.get(turn.id.as_str()).copied().unwrap_or(0.0);
            events.push((last.max(turn.anchor_sequence) + 0.5, event));
        }
    }
    events.sort_by(|a, b| b.0.total_cmp(&a.0));
    events.into_iter().map(|(_, e)| e).collect()
}

fn latest_turn(c: &Conversation) -> Option<TurnSummary> {
    let turn = c.turns.iter().reduce(|best, t| {
        if t.anchor_sequence > best.anchor_sequence {
            t
        } else {
            best
        }
    })?;
    Some(TurnSummary {
        id: turn.id.clone(),
        state: turn.state.clone(),
        started_at: turn
            .started_at
            .clone()
            .unwrap_or_else(|| turn.requested_at.clone()),
        completed_at: turn.completed_at.clone(),
        tools: c
            .activities
            .iter()
            .filter(|a| a.turn_id.as_deref() == Some(turn.id.as_str()) && is_tool(&a.activity_kind))
            .count(),
        running: turn.state == "running",
    })
}

pub fn build(session: &SessionView, conversation: Option<&Conversation>) -> Inspector {
    let activities = conversation.map_or(&[][..], |c| &c.activities);
    let mut feed = activity_feed(conversation);
    let feed_total = feed.len();
    feed.truncate(FEED_LIMIT);
    Inspector {
        status: chat_status(session, conversation),
        turn: conversation.and_then(latest_turn),
        turn_count: conversation.map_or(0, |c| c.turns.len()),
        plan: latest_plan(activities),
        files: changed_files(activities, session.folder()),
        commands: activities
            .iter()
            .filter(|a| a.activity_kind == "command")
            .count(),
        feed,
        feed_total,
    }
}

/// 4s, 2m 05s, 1h 12m.
pub fn format_duration(ms: i64) -> String {
    if ms < 0 {
        return "0s".into();
    }
    let s = ms / 1000;
    if s < 60 {
        return format!("{s}s");
    }
    let m = s / 60;
    if m < 60 {
        return format!("{m}m {:02}s", s % 60);
    }
    format!("{}h {:02}m", m / 60, m % 60)
}

/// A clock time for the feed: 14:05 today, else with the day ("Dec 7 14:05").
pub fn feed_time(iso: &str) -> String {
    feed_time_at(iso, Local::now())
}

pub fn feed_time_at(iso: &str, now: DateTime<Local>) -> String {
    let Some(at) = parse_time(iso) else {
        return String::new();
    };
    let at = at.with_timezone(&Local);
    if at.date_naive() == now.date_naive() {
        at.format("%H:%M").to_string()
    } else {
        at.format("%b %-d %H:%M").to_string()
    }
}

/// What to say after a chat ends, and the folder to open when it is still on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeOutcome {
    pub message: &'static str,
    pub folder: Option<String>,
}

/// The stored worktree result, as a sentence. A live chat has nothing to
/// report yet. A chat that ran in the project folder has no worktree result.
pub fn worktree_outcome(session: &SessionView) -> Option<WorktreeOutcome> {
    let workspace = session.workspace.as_ref()?;
    if !session.is_terminated || workspace.kind != "worktree" {
        return None;
    }
    match workspace.state.as_str() {
        "kept" => Some(WorktreeOutcome {
            message: "The worktree was kept because it has uncommitted changes.",
            folder: workspace.path.clone(),
        }),
        "removed" => Some(WorktreeOutcome {
            message: if workspace.note.as_deref() == Some("The branch was kept") {
                "The worktree was removed. The branch was kept."
            } else {
                "The worktree was removed."
            },
            folder: None,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{ActivityDetail, ApprovalOption, Message, Workspace};
    use serde_json::json;

    fn session() -> SessionView {
        SessionView {
            id: "s".into(),
            project_id: "p".into(),
            status: "idle".into(),
            display_status: "Idle".into(),
            workspace_path: Some("C:\\wt\\s".into()),
            ..Default::default()
        }
    }

    fn act(id: &str, sequence: f64, kind: &str, status: &str, summary: &str) -> Activity {
        Activity {
            id: id.into(),
            sequence,
            revision: 1,
            activity_kind: kind.into(),
            status: status.into(),
            summary: summary.into(),
            created_at: "2026-12-07T10:00:00Z".into(),
            turn_id: Some("t1".into()),
            ..Default::default()
        }
    }

    fn with_detail(mut a: Activity, detail: ActivityDetail) -> Activity {
        a.detail = Some(detail);
        a
    }

    fn locations(paths: &[&str]) -> ActivityDetail {
        ActivityDetail {
            locations: paths.iter().map(|p| json!(p)).collect(),
            ..Default::default()
        }
    }

    fn conv(controller: &str) -> Conversation {
        Conversation {
            controller: controller.into(),
            ..Default::default()
        }
    }

    #[test]
    fn puts_a_pending_permission_request_above_working() {
        let mut c = conv("busy");
        c.activities
            .push(act("a", 1.0, "approval", "pending", "Edit x"));
        assert_eq!(chat_status(&session(), Some(&c)).tone, StatusTone::Waiting);
    }

    #[test]
    fn reads_busy_connecting_asleep_ready_and_ended() {
        let s = session();
        assert_eq!(
            chat_status(&s, Some(&conv("busy"))).tone,
            StatusTone::Working
        );
        assert_eq!(chat_status(&s, None).tone, StatusTone::Starting);
        assert_eq!(
            chat_status(&s, Some(&conv("hibernated"))).tone,
            StatusTone::Asleep
        );
        assert_eq!(chat_status(&s, Some(&conv("ready"))).tone, StatusTone::Idle);
        let ended = SessionView {
            is_terminated: true,
            ..session()
        };
        assert_eq!(
            chat_status(&ended, Some(&conv("busy"))).tone,
            StatusTone::Ended
        );
    }

    #[test]
    fn takes_the_newest_plan() {
        let entry = |content: &str, status: &str| PlanEntry {
            content: content.into(),
            status: status.into(),
        };
        let old = with_detail(
            act("p1", 1.0, "plan", "completed", "Plan"),
            ActivityDetail {
                entries: vec![entry("old", "pending")],
                ..Default::default()
            },
        );
        let new = with_detail(
            act("p2", 3.0, "plan", "completed", "Plan"),
            ActivityDetail {
                entries: vec![entry("a", "completed"), entry("b", "in_progress")],
                ..Default::default()
            },
        );
        let plan = latest_plan(&[old, new]).unwrap();
        assert_eq!(
            plan.entries,
            vec![entry("a", "completed"), entry("b", "in_progress")]
        );
        assert_eq!((plan.done, plan.total), (1, 2));
        assert_eq!(latest_plan(&[]), None);
    }

    #[test]
    fn makes_worktree_paths_relative() {
        assert_eq!(
            display_path("c:\\WT\\s\\src\\lib.rs", Some("C:\\wt\\s")),
            "src/lib.rs"
        );
        assert_eq!(
            display_path("/home/a/wt/s/x.ts", Some("/home/a/wt/s/")),
            "x.ts"
        );
        assert_eq!(
            display_path("/elsewhere/x.ts", Some("/home/a/wt/s")),
            "/elsewhere/x.ts"
        );
        assert_eq!(
            display_path("/home/a/wt/s2/x.ts", Some("/home/a/wt/s")),
            "/home/a/wt/s2/x.ts"
        );
    }

    #[test]
    fn groups_edits_by_file() {
        let files = changed_files(
            &[
                with_detail(
                    act("e1", 1.0, "file_change", "completed", "Edit a"),
                    locations(&["C:\\wt\\s\\src\\a.rs"]),
                ),
                with_detail(
                    act("e2", 2.0, "file_change", "failed", "Edit b"),
                    locations(&["C:\\wt\\s\\src\\b.rs"]),
                ),
                act("e3", 3.0, "file_change", "completed", "Edit src/lib.rs"),
                with_detail(
                    act("e4", 4.0, "file_change", "running", "Edit a"),
                    locations(&["C:\\wt\\s\\src\\a.rs"]),
                ),
                act("c1", 5.0, "command", "completed", "ls"),
            ],
            Some("C:\\wt\\s"),
        );
        assert_eq!(
            files,
            vec![
                ChangedFile {
                    path: "src/a.rs".into(),
                    edits: 2,
                    running: true
                },
                ChangedFile {
                    path: "src/lib.rs".into(),
                    edits: 1,
                    running: false
                },
            ]
        );
    }

    #[test]
    fn lists_tools_permissions_and_turn_ends_newest_first() {
        let c = Conversation {
            turns: vec![Turn {
                id: "t1".into(),
                state: "completed".into(),
                started_at: Some("2026-12-07T10:00:00Z".into()),
                completed_at: Some("2026-12-07T10:01:05Z".into()),
                anchor_sequence: 1.0,
                ..Default::default()
            }],
            messages: vec![Message {
                id: "m".into(),
                sequence: 7.0,
                role: "assistant".into(),
                text: "done".into(),
                turn_id: Some("t1".into()),
                ..Default::default()
            }],
            activities: vec![
                act("r", 2.0, "reasoning", "completed", "Thinking"),
                act("c", 3.0, "command", "completed", "cargo test"),
                with_detail(
                    act("x", 4.0, "approval", "resolved", "Edit a"),
                    ActivityDetail {
                        options: vec![ApprovalOption {
                            id: "ok".into(),
                            name: "Allow".into(),
                            kind: "allow_once".into(),
                        }],
                        decision: Some("ok".into()),
                        ..Default::default()
                    },
                ),
                act("p", 5.0, "plan", "completed", "Plan"),
                act("e", 6.0, "file_change", "failed", "Edit a"),
            ],
            ..Default::default()
        };
        let feed: Vec<_> = activity_feed(Some(&c))
            .into_iter()
            .map(|e| (e.key, e.label, e.tone))
            .collect();
        assert_eq!(
            feed,
            vec![
                (
                    "turn-t1".into(),
                    "Turn finished in 1m 05s".into(),
                    FeedTone::Good
                ),
                ("e".into(), "Edit a".into(), FeedTone::Bad),
                ("x".into(), "Allow: Edit a".into(), FeedTone::Good),
                ("c".into(), "cargo test".into(), FeedTone::Good),
            ]
        );
    }

    #[test]
    fn summarises_the_newest_turn() {
        let mut c = conv("busy");
        c.turns = vec![
            Turn {
                id: "t0".into(),
                state: "completed".into(),
                anchor_sequence: 1.0,
                ..Default::default()
            },
            Turn {
                id: "t1".into(),
                state: "running".into(),
                requested_at: "r".into(),
                started_at: Some("s".into()),
                anchor_sequence: 3.0,
                ..Default::default()
            },
        ];
        let mut c0 = act("c0", 2.0, "command", "completed", "ls");
        c0.turn_id = Some("t0".into());
        c.activities = vec![
            c0,
            act("c1", 4.0, "command", "running", "cargo build"),
            act("th", 5.0, "reasoning", "completed", "Thinking"),
        ];
        let model = build(&session(), Some(&c));
        let turn = model.turn.unwrap();
        assert_eq!(
            (
                turn.id.as_str(),
                turn.started_at.as_str(),
                turn.tools,
                turn.running
            ),
            ("t1", "s", 1, true)
        );
        assert_eq!(model.turn_count, 2);
        assert_eq!(model.commands, 2);
    }

    #[test]
    fn keeps_the_newest_five_and_counts_the_rest() {
        let mut c = conv("ready");
        c.activities = (0..8)
            .map(|i| {
                act(
                    &format!("c{i}"),
                    f64::from(i + 1),
                    "command",
                    "completed",
                    &format!("cmd {i}"),
                )
            })
            .collect();
        let model = build(&session(), Some(&c));
        let keys: Vec<_> = model.feed.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["c7", "c6", "c5", "c4", "c3"]);
        assert_eq!(model.feed_total, 8);
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(4_200), "4s");
        assert_eq!(format_duration(125_000), "2m 05s");
        assert_eq!(format_duration(4_320_000), "1h 12m");
        assert_eq!(format_duration(-1), "0s");
    }

    #[test]
    fn shows_feed_times_with_the_day_when_not_today() {
        let now = parse_time("2026-12-07T12:00:00Z")
            .unwrap()
            .with_timezone(&Local);
        let today = now.format("%Y-%m-%dT%H:%M:%S%:z").to_string();
        assert_eq!(feed_time_at(&today, now), now.format("%H:%M").to_string());
        let earlier = (now - chrono::Duration::days(3))
            .format("%Y-%m-%dT%H:%M:%S%:z")
            .to_string();
        assert!(feed_time_at(&earlier, now).contains(' '));
        assert_eq!(feed_time_at("nope", now), "");
    }

    fn ended(workspace: Workspace) -> SessionView {
        SessionView {
            is_terminated: true,
            status: "terminated".into(),
            workspace: Some(workspace),
            ..Default::default()
        }
    }

    fn worktree(state: &str, path: Option<&str>, note: Option<&str>) -> Workspace {
        Workspace {
            kind: "worktree".into(),
            path: path.map(Into::into),
            state: state.into(),
            note: note.map(Into::into),
            ..Default::default()
        }
    }

    #[test]
    fn says_what_happened_to_the_worktree() {
        assert_eq!(
            worktree_outcome(&ended(worktree("removed", Some("/wt/app-1"), None))),
            Some(WorktreeOutcome {
                message: "The worktree was removed.",
                folder: None
            })
        );
        assert_eq!(
            worktree_outcome(&ended(worktree(
                "removed",
                None,
                Some("The branch was kept")
            )))
            .unwrap()
            .message,
            "The worktree was removed. The branch was kept."
        );
        assert_eq!(
            worktree_outcome(&ended(worktree(
                "kept",
                Some("/wt/app-1"),
                Some("uncommitted changes")
            ))),
            Some(WorktreeOutcome {
                message: "The worktree was kept because it has uncommitted changes.",
                folder: Some("/wt/app-1".into())
            })
        );
        let mut live = ended(worktree("removed", None, None));
        live.is_terminated = false;
        assert_eq!(worktree_outcome(&live), None);
        let project = ended(Workspace {
            kind: "project".into(),
            state: "ready".into(),
            ..Default::default()
        });
        assert_eq!(worktree_outcome(&project), None);
    }
}
