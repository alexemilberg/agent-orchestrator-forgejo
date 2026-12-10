//! A scripted ACP agent for tests and demos. It costs no tokens and needs no
//! login. Point the daemon at it with `AORS_CLAUDE_ACP_COMMAND=<path to this
//! binary>`. What a turn does depends on the prompt:
//!
//! - contains "edits": reports that many edits (the first number in the
//!   prompt, else 7) to `src/module_<n>.rs` as `diff` content, without
//!   writing them; the first file is new;
//! - contains "permission": asks before an edit, then reports the outcome;
//! - contains "slow": streams "tick" every 50 ms until cancelled (10 s max);
//! - contains "fail": answers the prompt with a JSON-RPC error;
//! - contains "exit": exits mid-turn, as a crashed agent would;
//! - contains "child": starts a long-lived child process (this binary with
//!   `--sleep`) and replies "child <pid>", to test process-tree cleanup;
//! - as Cursor, contains "cursortask", "cursorplan" or "cursorask": sends that
//!   `cursor/…` request (unprefixed, as Cursor sends it) and replies with the answer it got;
//! - contains "exitplan": leaves plan mode on its own (`current_mode_update`
//!   and `config_option_update` to `default`), as Claude Code does;
//! - anything else: a thought, a file read, then streamed text echoing the
//!   prompt, and a `usage_update` (12,000 more tokens of a 200,000 window).
//!
//! Like Claude Code it offers `mode` and `model` settings (`configOptions` on
//! `session/new`, `session/resume` and `session/load`), changed with
//! `session/set_config_option`; an unknown option or value is an error.
//! Started as `opencode acp`, `cursor-agent acp` or `grok agent stdio` (point
//! `AORS_{OPENCODE,CURSOR,GROK}_EXECUTABLE` at it) it plays that agent: see
//! [`persona`].
//!
//! Sessions it creates are remembered under the temp directory, keyed by the
//! working folder, so a later process can `session/resume` or `session/load`
//! them and the files are not uncommitted work in the chat's worktree. An
//! unknown id is "resource not found" (-32002), as when an agent has lost a
//! conversation. `session/load` replays one update ("REPLAYED") before
//! answering. If `no-resume` exists in that bookkeeping folder, it advertises
//! only `loadSession`, not `sessionCapabilities.resume`. Replies in a reopened
//! session start with "(resumed) ".
//!
//! Started as Claude Code's usage probe (`--input-format stream-json`, as
//! `AORS_CLAUDE_EXECUTABLE`), it answers a `get_usage` control request with a
//! Pro plan at 17% of its session and 62% of its week, and adds a line to
//! `probes` in `CLAUDE_CONFIG_DIR` (when set) for each answer. With
//! `signed-out` in that folder it answers as a signed-out Claude Code.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, oneshot};

#[derive(Clone, Default)]
struct Agent {
    out: Arc<Mutex<Option<tokio::io::Stdout>>>,
    waiting: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    cancelled: Arc<AtomicBool>,
    counter: Arc<AtomicU64>,
    /// Sessions this process reopened (`session/resume` or `session/load`);
    /// replies in them start with "(resumed) ".
    resumed: Arc<Mutex<HashSet<String>>>,
    /// Each session's model, mode and tokens used.
    settings: Arc<Mutex<HashMap<String, Settings>>>,
}

struct Settings {
    model: String,
    mode: String,
    used: u64,
    /// `_meta.autoMode` on the session's last open (Grok's auto mode).
    auto_mode: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let p = persona();
        Self {
            model: p.models[0].0.clone(),
            mode: p.default_mode.clone(),
            used: 0,
            auto_mode: false,
        }
    }
}

/// Who the agent plays, from how it was started:
///
/// - Claude Code (the default).
/// - OpenCode (`acp` with `OPENCODE_CONFIG_CONTENT`): its modes are `build`,
///   `plan` and the primary agents in that config, starting on its
///   `default_agent`, and its models are `provider/model` ids.
/// - Cursor (`[--auto-review|--force] acp`): modes `agent`, `plan`, `ask`;
///   it can `session/load` but not `session/resume`.
/// - Grok (`agent [--always-approve] stdio`): no `mode` option at all.
///
/// A prompt containing "flags" is answered with the arguments the agent was
/// started with and whether its session had `_meta.autoMode`.
struct Persona {
    modes: Vec<(String, String)>,
    models: Vec<(String, String)>,
    default_mode: String,
    can_resume: bool,
    /// Keeps a session only once it had a prompt, and answers an unknown one
    /// with "invalid params … not found" (Cursor).
    saves_on_prompt: bool,
}

fn persona() -> &'static Persona {
    static PERSONA: std::sync::OnceLock<Persona> = std::sync::OnceLock::new();
    PERSONA.get_or_init(|| {
        let owned = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|(v, n)| (v.to_string(), n.to_string()))
                .collect()
        };
        let args: Vec<String> = std::env::args().skip(1).collect();
        let has = |a: &str| args.iter().any(|x| x == a);
        if has("stdio") {
            return Persona {
                modes: Vec::new(),
                models: owned(&[("grok-4.7", "Grok 4.7"), ("grok-4.6", "Grok 4.6")]),
                default_mode: String::new(),
                can_resume: true,
                saves_on_prompt: false,
            };
        }
        if !has("acp") {
            return Persona {
                modes: owned(MODES),
                models: owned(MODELS),
                default_mode: "default".into(),
                can_resume: true,
                saves_on_prompt: false,
            };
        }
        let Some(config) = std::env::var("OPENCODE_CONFIG_CONTENT")
            .ok()
            .and_then(|c| serde_json::from_str::<Value>(&c).ok())
        else {
            return Persona {
                modes: owned(&[("agent", "Agent"), ("plan", "Plan"), ("ask", "Ask")]),
                models: owned(&[("default[]", "Auto"), ("gpt-6[fast=true]", "GPT-6")]),
                default_mode: "agent".into(),
                can_resume: false,
                saves_on_prompt: true,
            };
        };
        let mut modes = owned(&[("build", "build"), ("plan", "plan")]);
        if let Some(agents) = config["agent"].as_object() {
            for (name, agent) in agents {
                if agent["mode"] == "primary" {
                    modes.push((name.clone(), name.clone()));
                }
            }
        }
        Persona {
            modes,
            models: owned(&[
                ("anthropic/claude-sonnet", "Anthropic/Claude Sonnet"),
                ("openai/gpt-5", "OpenAI/GPT-5"),
            ]),
            default_mode: config["default_agent"].as_str().unwrap_or("build").into(),
            can_resume: true,
            saves_on_prompt: false,
        }
    })
}

const MODES: &[(&str, &str)] = &[
    ("default", "Manual"),
    ("acceptEdits", "Accept Edits"),
    ("plan", "Plan Mode"),
    ("bypassPermissions", "Bypass Permissions"),
];
const MODELS: &[(&str, &str)] = &[
    ("default", "Default (recommended)"),
    ("opus", "Opus"),
    ("haiku", "Haiku"),
];
const CONTEXT_WINDOW: u64 = 200_000;

/// The `clientCapabilities` the client sent with `initialize`.
static CLIENT_CAPABILITIES: std::sync::OnceLock<Value> = std::sync::OnceLock::new();

fn choices(list: &[(String, String)]) -> Value {
    list.iter()
        .map(|(value, name)| json!({ "value": value, "name": name }))
        .collect()
}

/// The `configOptions` for a session's settings.
fn catalog(s: &Settings) -> Value {
    let p = persona();
    let mut options = Vec::new();
    if !p.modes.is_empty() {
        options.push(json!({ "id": "mode", "name": "Mode", "description": "Session permission mode", "category": "mode",
          "type": "select", "currentValue": s.mode, "options": choices(&p.modes) }));
    }
    options.push(json!({ "id": "model", "name": "Model", "description": "AI model to use", "category": "model",
          "type": "select", "currentValue": s.model, "options": choices(&p.models) }));
    Value::Array(options)
}

impl Agent {
    /// Runs `f` on the session's settings (created at their defaults).
    async fn with_settings<T>(&self, session: &str, f: impl FnOnce(&mut Settings) -> T) -> T {
        f(self
            .settings
            .lock()
            .await
            .entry(session.to_string())
            .or_default())
    }

    /// `session/set_config_option`: the new catalog, or why not.
    async fn set_option(&self, params: &Value) -> Result<Value, String> {
        let session = params["sessionId"].as_str().unwrap_or("");
        let value = params["value"].as_str().unwrap_or("").to_string();
        let id = params["configId"].as_str().unwrap_or("").to_string();
        self.with_settings(session, |s| {
            match id.as_str() {
                "model" if persona().models.iter().any(|(v, _)| *v == value) => s.model = value,
                "mode" if persona().modes.iter().any(|(v, _)| *v == value) => s.mode = value,
                "model" | "mode" => return Err(format!("Invalid value for {id}: {value}")),
                _ => return Err(format!("Unknown config option: {id}")),
            }
            Ok(catalog(s))
        })
        .await
    }

    async fn send(&self, message: Value) {
        let mut line = serde_json::to_vec(&message).expect("json");
        line.push(b'\n');
        let mut out = self.out.lock().await;
        let out = out.get_or_insert_with(tokio::io::stdout);
        let _ = out.write_all(&line).await;
        let _ = out.flush().await;
    }

    async fn answer(&self, id: &Value, result: Value) {
        self.send(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
            .await;
    }

    async fn update(&self, session: &str, update: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": session, "update": update } }))
            .await;
    }

    async fn text(&self, session: &str, kind: &str, text: &str) {
        self.update(
            session,
            json!({ "sessionUpdate": kind, "content": { "type": "text", "text": text } }),
        )
        .await;
    }

    fn next(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::Relaxed) + 1
    }

    async fn turn(&self, id: Value, session: String, prompt: String) {
        self.cancelled.store(false, Ordering::SeqCst);
        if persona().saves_on_prompt {
            remember(&session);
        }
        // Cursor's own requests (as Cursor): the reply says what came back.
        if persona().saves_on_prompt {
            let request = if prompt.contains("cursortask") {
                Some((
                    "cursor/task",
                    json!({ "toolCallId": "task-1", "description": "Look around" }),
                ))
            } else if prompt.contains("cursorplan") {
                Some((
                    "cursor/create_plan",
                    json!({
                        "toolCallId": "plan-1", "name": "Add auth", "overview": "Login first",
                        "plan": "# Add auth",
                        "todos": [
                            { "id": "1", "content": "Schema", "status": "completed" },
                            { "id": "2", "content": "Routes", "status": "pending" }
                        ]
                    }),
                ))
            } else if prompt.contains("cursorask") {
                Some((
                    "cursor/ask_question",
                    json!({
                        "toolCallId": "ask-1", "title": "A few choices",
                        "questions": [
                            { "id": "db", "prompt": "Which database?", "options": [
                                { "id": "pg", "label": "Postgres" }, { "id": "sqlite", "label": "SQLite" } ] },
                            { "id": "extras", "prompt": "Extras?", "allowMultiple": true, "options": [
                                { "id": "auth", "label": "Auth" }, { "id": "logs", "label": "Logs" } ] }
                        ]
                    }),
                ))
            } else {
                None
            };
            if let Some((method, mut params)) = request {
                // Like Cursor: no question or plan tool unless the client said
                // it handles them (it asks in plain text instead).
                let caps = CLIENT_CAPABILITIES.get().cloned().unwrap_or(Value::Null);
                let offered = match method {
                    "cursor/ask_question" => caps["elicitation"]["form"].is_object(),
                    "cursor/create_plan" => caps["planCapabilities"].is_object(),
                    _ => true,
                };
                if !offered {
                    self.text(
                        &session,
                        "agent_message_chunk",
                        &format!("{method}: not offered"),
                    )
                    .await;
                    self.answer(&id, json!({ "stopReason": "end_turn" })).await;
                    return;
                }
                params["sessionId"] = json!(session);
                let request_id = format!("ext-{}", self.next());
                let (tx, rx) = oneshot::channel();
                self.waiting.lock().await.insert(request_id.clone(), tx);
                self.send(json!({ "jsonrpc": "2.0", "id": request_id, "method": method, "params": params }))
                    .await;
                let answer = rx.await.unwrap_or(Value::Null);
                self.text(
                    &session,
                    "agent_message_chunk",
                    &format!("{method}: {answer}"),
                )
                .await;
                self.answer(&id, json!({ "stopReason": "end_turn" })).await;
                return;
            }
        }
        if prompt.contains("flags") {
            let args: Vec<String> = std::env::args().skip(1).collect();
            let auto = self.with_settings(&session, |s| s.auto_mode).await;
            self.text(
                &session,
                "agent_message_chunk",
                &format!("flags: {} auto: {auto}", args.join(" ")),
            )
            .await;
            self.answer(&id, json!({ "stopReason": "end_turn" })).await;
            return;
        }
        if prompt.contains("child") {
            let exe = std::env::current_exe().expect("own path");
            let pid = std::process::Command::new(exe)
                .arg("--sleep")
                .spawn()
                .map(|c| c.id().to_string())
                .unwrap_or_else(|e| format!("failed: {e}"));
            self.text(&session, "agent_message_chunk", &format!("child {pid}"))
                .await;
            self.answer(&id, json!({ "stopReason": "end_turn" })).await;
            return;
        }
        if prompt.contains("exitplan") {
            let options = self
                .with_settings(&session, |s| {
                    s.mode = "default".into();
                    catalog(s)
                })
                .await;
            self.update(
                &session,
                json!({ "sessionUpdate": "current_mode_update", "currentModeId": "default" }),
            )
            .await;
            self.update(
                &session,
                json!({ "sessionUpdate": "config_option_update", "configOptions": options }),
            )
            .await;
            self.text(&session, "agent_message_chunk", "Left plan mode.")
                .await;
            self.answer(&id, json!({ "stopReason": "end_turn" })).await;
            return;
        }
        if prompt.contains("fail") {
            self.send(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": "The fake agent failed on purpose" } }))
                .await;
            return;
        }
        if prompt.contains("exit") {
            self.text(&session, "agent_message_chunk", "Exiting now.")
                .await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            std::process::exit(3);
        }
        if prompt.contains("slow") {
            for _ in 0..200 {
                if self.cancelled.load(Ordering::SeqCst) {
                    self.answer(&id, json!({ "stopReason": "cancelled" })).await;
                    return;
                }
                self.text(&session, "agent_message_chunk", "tick ").await;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            self.answer(&id, json!({ "stopReason": "end_turn" })).await;
            return;
        }
        if prompt.contains("edits") {
            // "make 3 edits": that many edit tool calls (7 without a number).
            let count = prompt
                .split_whitespace()
                .find_map(|w| w.parse::<usize>().ok())
                .unwrap_or(7);
            let root = std::env::current_dir().unwrap_or_default();
            for i in 1..=count {
                let tool = format!("tool-{}", self.next());
                let path = root
                    .join("src")
                    .join(format!("module_{i}.rs"))
                    .to_string_lossy()
                    .into_owned();
                // The first file is new; the others gain `i` lines and lose one.
                let diff = if i == 1 {
                    json!({ "type": "diff", "path": path, "oldText": null, "newText": "pub fn one() {}\n" })
                } else {
                    let added: String = (0..i).map(|n| format!("pub fn f{n}() {{}}\n")).collect();
                    json!({ "type": "diff", "path": path, "oldText": "// old\nfn keep() {}\n", "newText": format!("fn keep() {{}}\n{added}") })
                };
                self.update(&session, json!({
                    "sessionUpdate": "tool_call", "toolCallId": tool, "title": format!("Edit src/module_{i}.rs"),
                    "kind": "edit", "status": "pending", "locations": [{ "path": path }], "content": [diff]
                }))
                .await;
                self.update(&session, json!({ "sessionUpdate": "tool_call_update", "toolCallId": tool, "status": "completed" }))
                    .await;
            }
            self.text(
                &session,
                "agent_message_chunk",
                &format!("Edited {count} files."),
            )
            .await;
            self.answer(&id, json!({ "stopReason": "end_turn" })).await;
            return;
        }
        if prompt.contains("permission") {
            let tool = format!("tool-{}", self.next());
            self.update(&session, json!({ "sessionUpdate": "tool_call", "toolCallId": tool, "title": "Edit README.md", "kind": "edit", "status": "pending" }))
                .await;
            let request_id = format!("perm-{}", self.next());
            let (tx, rx) = oneshot::channel();
            self.waiting.lock().await.insert(request_id.clone(), tx);
            self.send(json!({
                "jsonrpc": "2.0", "id": request_id, "method": "session/request_permission",
                "params": {
                    "sessionId": session,
                    "toolCall": { "toolCallId": tool, "title": "Edit README.md", "kind": "edit" },
                    "options": [
                        { "optionId": "allow", "name": "Allow", "kind": "allow_once" },
                        { "optionId": "reject", "name": "Reject", "kind": "reject_once" }
                    ]
                }
            }))
            .await;
            let answer = rx.await.unwrap_or(Value::Null);
            let outcome = &answer["outcome"];
            if outcome["outcome"] == "cancelled" {
                self.update(&session, json!({ "sessionUpdate": "tool_call_update", "toolCallId": tool, "status": "failed" }))
                    .await;
                self.answer(&id, json!({ "stopReason": "cancelled" })).await;
                return;
            }
            if outcome["optionId"] == "allow" {
                self.update(&session, json!({ "sessionUpdate": "tool_call_update", "toolCallId": tool, "status": "completed" }))
                    .await;
                self.text(&session, "agent_message_chunk", "Edited README.md.")
                    .await;
            } else {
                self.update(&session, json!({ "sessionUpdate": "tool_call_update", "toolCallId": tool, "status": "failed" }))
                    .await;
                self.text(&session, "agent_message_chunk", "Skipped the edit.")
                    .await;
            }
            self.answer(&id, json!({ "stopReason": "end_turn" })).await;
            return;
        }

        self.text(&session, "agent_thought_chunk", "Thinking about it")
            .await;
        let tool = format!("tool-{}", self.next());
        self.update(&session, json!({
            "sessionUpdate": "tool_call", "toolCallId": tool, "title": "Read README.md", "kind": "read",
            "status": "pending", "locations": [{ "path": "README.md" }]
        }))
        .await;
        self.update(&session, json!({ "sessionUpdate": "tool_call_update", "toolCallId": tool, "status": "completed" }))
            .await;
        let opening = if self.resumed.lock().await.contains(&session) {
            "(resumed) You said: "
        } else {
            "You said: "
        };
        for chunk in [opening, prompt.as_str(), "."] {
            self.text(&session, "agent_message_chunk", chunk).await;
        }
        let title: String = prompt
            .split_whitespace()
            .take(4)
            .collect::<Vec<_>>()
            .join(" ");
        self.update(
            &session,
            json!({ "sessionUpdate": "session_info_update", "title": format!("Fake: {title}") }),
        )
        .await;
        let used = self
            .with_settings(&session, |s| {
                s.used += 12_000;
                s.used
            })
            .await;
        self.update(
            &session,
            json!({ "sessionUpdate": "usage_update", "used": used, "size": CONTEXT_WINDOW }),
        )
        .await;
        self.answer(&id, json!({ "stopReason": "end_turn" })).await;
    }
}

/// Bookkeeping for the process's working folder: `<temp>/aors-fake-acp/<fnv of
/// the canonical path>/`, holding `sessions` and an optional `no-resume`.
/// The key must match `fake_bookkeeping` in `tests/api.rs`.
fn bookkeeping_dir() -> std::path::PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let abs = std::fs::canonicalize(&cwd).unwrap_or(cwd);
    let key = format!("{:016x}", fnv1a(abs.as_os_str().as_encoded_bytes()));
    let dir = std::env::temp_dir().join("aors-fake-acp").join(key);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn remember(session: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(bookkeeping_dir().join("sessions"))
    {
        let _ = writeln!(f, "{session}");
    }
}

fn known(session: &str) -> bool {
    std::fs::read_to_string(bookkeeping_dir().join("sessions"))
        .is_ok_and(|all| all.lines().any(|l| l == session))
}

fn resume_disabled() -> bool {
    !persona().can_resume || bookkeeping_dir().join("no-resume").is_file()
}

fn main() {
    // The long-lived child of a "child" turn: it only waits to be killed.
    if std::env::args().any(|a| a == "--sleep") {
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    if std::env::args().any(|a| a == "--input-format") {
        runtime.block_on(usage_probe());
    } else {
        runtime.block_on(serve());
    }
}

/// Plays Claude Code's stream-json mode far enough to answer `get_usage`.
async fn usage_probe() {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(std::path::PathBuf::from);
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if msg["type"] != "control_request" || msg["request"]["subtype"] != "get_usage" {
            continue;
        }
        let signed_out = dir.as_ref().is_some_and(|d| d.join("signed-out").exists());
        let resets =
            |hours: i64| (chrono::Utc::now() + chrono::Duration::hours(hours)).to_rfc3339();
        let usage = if signed_out {
            json!({ "subscription_type": null, "rate_limits_available": false, "rate_limits": null })
        } else {
            json!({
                "subscription_type": "pro",
                "rate_limits_available": true,
                "rate_limits": {
                    "five_hour": { "utilization": 17, "resets_at": resets(2) },
                    "seven_day": { "utilization": 62, "resets_at": resets(30) },
                    "seven_day_opus": null,
                    "seven_day_sonnet": null,
                },
            })
        };
        if let Some(dir) = &dir {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("probes"))
            {
                let _ = writeln!(f, "probe");
            }
        }
        let answer = json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": msg["request_id"], "response": usage },
        });
        let mut out = tokio::io::stdout();
        let _ = out.write_all(format!("{answer}\n").as_bytes()).await;
        let _ = out.flush().await;
    }
}

async fn serve() {
    let agent = Agent::default();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = message.get("id").cloned().filter(|v| !v.is_null());
        match (message["method"].as_str(), id) {
            (Some("initialize"), Some(id)) => {
                let _ = CLIENT_CAPABILITIES.set(message["params"]["clientCapabilities"].clone());
                agent
                    .answer(&id, json!({
                        "protocolVersion": 1,
                        "agentCapabilities": if resume_disabled() {
                            json!({ "loadSession": true })
                        } else {
                            json!({ "loadSession": true, "sessionCapabilities": { "resume": {} } })
                        },
                        "agentInfo": { "name": "fake-acp-agent", "version": env!("CARGO_PKG_VERSION") }
                    }))
                    .await;
            }
            (Some("session/new"), Some(id)) => {
                let session = format!("fake-session-{}-{}", std::process::id(), agent.next());
                if !persona().saves_on_prompt {
                    remember(&session);
                }
                let auto = message["params"]["_meta"]["autoMode"] == true;
                let options = agent
                    .with_settings(&session, |s| {
                        s.auto_mode = auto;
                        catalog(s)
                    })
                    .await;
                agent
                    .answer(
                        &id,
                        json!({ "sessionId": session, "configOptions": options }),
                    )
                    .await;
            }
            (Some(method @ ("session/resume" | "session/load")), Some(id)) => {
                let session = message["params"]["sessionId"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                if !known(&session) {
                    let error = if persona().saves_on_prompt {
                        json!({ "code": -32602, "message": "Invalid params", "data": { "message": format!("Session \"{session}\" not found") } })
                    } else {
                        json!({ "code": -32002, "message": format!("Resource not found: {session}") })
                    };
                    agent
                        .send(json!({ "jsonrpc": "2.0", "id": id, "error": error }))
                        .await;
                } else {
                    if method == "session/load" {
                        agent
                            .text(&session, "agent_message_chunk", "REPLAYED")
                            .await;
                    }
                    agent.resumed.lock().await.insert(session.clone());
                    let auto = message["params"]["_meta"]["autoMode"] == true;
                    let options = agent
                        .with_settings(&session, |s| {
                            s.auto_mode = auto;
                            catalog(s)
                        })
                        .await;
                    agent.answer(&id, json!({ "configOptions": options })).await;
                }
            }
            (Some("session/prompt"), Some(id)) => {
                let session = message["params"]["sessionId"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                let prompt = message["params"]["prompt"][0]["text"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                let agent = agent.clone();
                tokio::spawn(async move { agent.turn(id, session, prompt).await });
            }
            (Some("session/set_config_option"), Some(id)) => {
                match agent.set_option(&message["params"]).await {
                    Ok(options) => agent.answer(&id, json!({ "configOptions": options })).await,
                    Err(message) => {
                        agent
                            .send(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32602, "message": message } }))
                            .await;
                    }
                }
            }
            (Some("session/cancel"), None) => agent.cancelled.store(true, Ordering::SeqCst),
            (Some(_), Some(id)) => {
                agent
                    .send(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Method not found" } }))
                    .await;
            }
            // An answer to one of our requests (a decision; an error as `{"error": …}`).
            (None, Some(id)) => {
                let key = id
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| id.to_string());
                if let Some(tx) = agent.waiting.lock().await.remove(&key) {
                    let answer = match message.get("error") {
                        Some(error) => json!({ "error": error }),
                        None => message.get("result").cloned().unwrap_or(Value::Null),
                    };
                    let _ = tx.send(answer);
                }
            }
            _ => {}
        }
    }
}
