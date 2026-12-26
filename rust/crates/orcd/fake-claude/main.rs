//! A scripted Claude Code for tests and demos of `orcd claude-acp`. It speaks
//! Claude Code's headless stream-json protocol, costs no tokens and needs no
//! login. Point the daemon at it with
//! `ORC_CLAUDE_EXECUTABLE=<path to this binary>`.
//!
//! A turn replays one of the scenarios in `scenarios/` (stream-json in the
//! shapes Claude Code sends), chosen by the prompt:
//!
//! - contains "permission": a Write that asks first (`can_use_tool`); the
//!   rest of the turn follows the answer;
//! - contains "elsewhere": a Read of `/etc/passwd` that asks first, then "Read
//!   it." or "Refused.";
//! - contains "hooked": the same for `{{cwd}}/note.txt`, `{{cwd}}/../note.txt`
//!   and `/etc/passwd`, with only the PreToolUse hook asked;
//! - contains "fenced": a bot's Write in its folder, one beside it and a Grep
//!   of `/etc` with the PreToolUse hook asked, then a Bash and a Write that ask
//!   for permission: "Yes." or "No." for each;
//! - contains "plugged": asks for permission for a tool of the server `notes`
//!   and one of a server `other`: "Yes." or "No." for each;
//! - contains "revisit": as "browse", without the search;
//! - contains "browse": a web search, then asks for permission to open the page
//!   it found, `https://given.example/` and the address the search was for:
//!   "Yes." or "No." for each;
//! - contains "noted": asks the UserPromptSubmit hook twice and echoes the
//!   context each answer adds;
//! - contains "edit": an Edit (with Claude Code's structured patch) of
//!   `src/lib.rs` and a TodoWrite plan;
//! - contains "question": asks two questions (AskUserQuestion, `can_use_tool`),
//!   one single-choice and one multi-select, and echoes the answers it gets
//!   (`{{answers}}`, the allow's `updatedInput.answers` as JSON) or "Skipped.";
//! - contains "plan": enters plan mode (EnterPlanMode), then asks to leave
//!   it (ExitPlanMode, `can_use_tool`) and follows the answer;
//! - contains "tasks": a task list (TaskCreate, TaskUpdate);
//! - contains "background": starts a background shell (task events, its
//!   output file in the temp directory); `stop_task` stops it;
//! - contains "compact": compacts the conversation (status, boundary);
//! - contains "notice": first a cycle of Claude Code's own (a result from a
//!   task notification), then the answer;
//! - contains "noresult": streams, then goes idle without a result;
//! - contains "slow": streams "tick " every 50 ms until interrupted (10 s max);
//! - contains "fail": an API error (`is_error` result);
//! - contains "exit": exits mid-turn, as a crash would;
//! - anything else: thinking, a Read of README.md, then text echoing the prompt.
//!
//! Scenario lines are emitted as they are, with `{{session}}`, `{{cwd}}`,
//! `{{prompt}}`, `{{uuid}}` and `{{resumed}}` ("(resumed) " in a resumed
//! session) filled in. Lines with `"fake"` are directives (`ask`, `ticks`,
//! `exit`); a line with `"fake_if": "allow"` or `"deny"` is emitted only when
//! the last permission answer was that.
//!
//! With `CLAUDE_CONFIG_DIR` set it keeps a transcript there as Claude Code
//! does (`projects/<cwd, sanitized>/<id>.jsonl`: the messages, `last-prompt`,
//! and an `ai-title` "Fake: <first prompt>"), and says `idle` after each
//! turn. It never writes to the real `~/.claude`. It remembers the model and
//! mode it was told (`set_model`, `set_permission_mode`); `get_context_usage`
//! reports a 200,000-token window for haiku, 1,000,000 otherwise.
//!
//! Conversations are remembered (an empty file per session id) under the
//! temp directory, keyed by the working folder, so `--resume` works across processes; resuming an unknown
//! id fails as Claude Code does ("No conversation found", exit 1). Control
//! requests: `initialize`, `get_context_usage`, `interrupt`,
//! `set_permission_mode` and `set_model` are answered; others are errors.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc, oneshot};

const SCENARIOS: &[(&str, &str)] = &[
    ("permission", include_str!("scenarios/permission.jsonl")),
    ("hooked", include_str!("scenarios/hooked.jsonl")),
    ("fenced", include_str!("scenarios/fenced.jsonl")),
    ("plugged", include_str!("scenarios/plugged.jsonl")),
    ("browse", include_str!("scenarios/browse.jsonl")),
    ("revisit", include_str!("scenarios/revisit.jsonl")),
    ("noted", include_str!("scenarios/noted.jsonl")),
    ("elsewhere", include_str!("scenarios/elsewhere.jsonl")),
    ("edit", include_str!("scenarios/edit.jsonl")),
    ("question", include_str!("scenarios/question.jsonl")),
    ("plan", include_str!("scenarios/plan.jsonl")),
    ("tasks", include_str!("scenarios/tasks.jsonl")),
    ("background", include_str!("scenarios/background.jsonl")),
    ("compact", include_str!("scenarios/compact.jsonl")),
    ("notice", include_str!("scenarios/notice.jsonl")),
    ("noresult", include_str!("scenarios/noresult.jsonl")),
    ("slow", include_str!("scenarios/slow.jsonl")),
    ("fail", include_str!("scenarios/fail.jsonl")),
    ("exit", include_str!("scenarios/exit.jsonl")),
];
const HELLO: &str = include_str!("scenarios/hello.jsonl");

#[derive(Clone)]
struct Fake {
    out: Arc<Mutex<tokio::io::Stdout>>,
    waiting: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    interrupted: Arc<AtomicBool>,
    counter: Arc<AtomicU64>,
    model: Arc<std::sync::Mutex<String>>,
    mode: Arc<std::sync::Mutex<String>>,
    transcript: Option<Arc<std::sync::Mutex<Transcript>>>,
    /// Context in use after the last result (what `get_context_usage` says).
    used: Arc<AtomicU64>,
    /// Where scenario files go (`{{tmp}}`).
    scratch: PathBuf,
    session: String,
}

/// Claude Code's transcript of this session, kept only under `CLAUDE_CONFIG_DIR`.
struct Transcript {
    path: PathBuf,
    session: String,
    cwd: String,
    last: Option<String>,
}

impl Transcript {
    fn open(session: &str, cwd: &std::path::Path) -> Option<Self> {
        let config = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty())?;
        let cwd = cwd.to_string_lossy().into_owned();
        let folder: String = cwd
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let dir = PathBuf::from(config).join("projects").join(folder);
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(format!("{session}.jsonl"));
        // Pick up the chain where an earlier process left it.
        let last = std::fs::read_to_string(&path).ok().and_then(|text| {
            text.lines()
                .rev()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .find_map(|e| e["uuid"].as_str().map(str::to_string))
        });
        Some(Self {
            path,
            session: session.to_string(),
            cwd,
            last,
        })
    }

    fn append(&mut self, entry: Value) {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = writeln!(file, "{entry}");
        }
    }

    /// Records a conversation message, chained to the one before.
    fn message(&mut self, kind: &str, message: &Value, tool_use_result: &Value) {
        let uuid = uuid::Uuid::new_v4().to_string();
        let mut entry = json!({
            "parentUuid": self.last, "isSidechain": false, "type": kind, "message": message,
            "uuid": uuid, "sessionId": self.session, "cwd": self.cwd,
        });
        if !tool_use_result.is_null() {
            entry["toolUseResult"] = tool_use_result.clone();
        }
        self.append(entry);
        self.last = Some(uuid);
    }

    fn has_title(&self) -> bool {
        std::fs::read_to_string(&self.path).is_ok_and(|t| t.contains("\"ai-title\""))
    }
}

/// The model id a choice runs.
fn resolved(model: &str) -> &'static str {
    match model {
        "haiku" => "claude-haiku-5-5",
        _ => "claude-opus-5-5",
    }
}

impl Fake {
    /// Sends a conversation message and records it in the transcript.
    async fn say(&self, message: &Value) {
        if let Some(t) = &self.transcript
            && (message["type"] == "assistant" || message["type"] == "user")
        {
            let kind = message["type"].as_str().unwrap_or("");
            t.lock().expect("transcript").message(
                kind,
                &message["message"],
                &message["tool_use_result"],
            );
        }
        self.send(message).await;
    }

    async fn send(&self, message: &Value) {
        let mut line = serde_json::to_vec(message).expect("json");
        line.push(b'\n');
        let mut out = self.out.lock().await;
        let _ = out.write_all(&line).await;
        let _ = out.flush().await;
    }

    async fn respond(&self, request_id: &Value, response: Result<Value, &str>) {
        let response = match response {
            Ok(r) => json!({ "subtype": "success", "request_id": request_id, "response": r }),
            Err(e) => json!({ "subtype": "error", "request_id": request_id, "error": e }),
        };
        self.send(&json!({ "type": "control_response", "response": response }))
            .await;
    }

    /// Asks a control request of the client and waits for its answer.
    async fn ask(&self, request: Value) -> Value {
        let id = format!("fake-{}", self.counter.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().await.insert(id.clone(), tx);
        self.send(&json!({ "type": "control_request", "request_id": id, "request": request }))
            .await;
        rx.await.unwrap_or(Value::Null)
    }
}

/// Where conversations started in `cwd` are remembered: the temp directory,
/// keyed by FNV-1a of the folder (outside the chat's worktree, so they are not
/// uncommitted work there).
fn bookkeeping_dir(cwd: &std::path::Path) -> PathBuf {
    let abs = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let mut hash = 0xcbf29ce484222325u64;
    for byte in abs.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    std::env::temp_dir()
        .join("orcd-fake-claude")
        .join(format!("{hash:016x}"))
}

/// `--name=value` or `--name value`.
fn arg(args: &[String], name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    args.iter().enumerate().find_map(|(i, a)| {
        a.strip_prefix(&prefix)
            .map(str::to_string)
            .or_else(|| (a == name).then(|| args.get(i + 1).cloned()).flatten())
    })
}

/// `value` as it goes inside a JSON string.
fn json_inner(value: &str) -> String {
    let quoted = serde_json::to_string(value).expect("json");
    quoted[1..quoted.len() - 1].to_string()
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cwd = std::env::current_dir().expect("cwd");
    let dir = bookkeeping_dir(&cwd);
    let _ = std::fs::create_dir_all(&dir);
    let (session, resumed) = match (arg(&args, "--resume"), arg(&args, "--session-id")) {
        (Some(id), _) => {
            if !dir.join(&id).exists() {
                println!(
                    "{}",
                    json!({ "type": "result", "subtype": "error_during_execution", "is_error": true,
                            "duration_ms": 0, "num_turns": 0, "stop_reason": null, "session_id": id,
                            "total_cost_usd": 0, "errors": [] })
                );
                eprintln!("No conversation found with session ID: {id}");
                std::process::exit(1);
            }
            (id, true)
        }
        (None, Some(id)) => (id, false),
        (None, None) => (uuid::Uuid::new_v4().to_string(), false),
    };

    let fake = Fake {
        out: Arc::new(Mutex::new(tokio::io::stdout())),
        waiting: Arc::new(Mutex::new(HashMap::new())),
        interrupted: Arc::new(AtomicBool::new(false)),
        counter: Arc::new(AtomicU64::new(1)),
        model: Arc::new(std::sync::Mutex::new(
            arg(&args, "--model").unwrap_or_else(|| "default".into()),
        )),
        mode: Arc::new(std::sync::Mutex::new(
            arg(&args, "--permission-mode").unwrap_or_else(|| "default".into()),
        )),
        transcript: Transcript::open(&session, &cwd).map(|t| Arc::new(std::sync::Mutex::new(t))),
        used: Arc::new(AtomicU64::new(18_000)),
        scratch: dir.clone(),
        session: session.clone(),
    };
    let (prompts, mut queue) = mpsc::unbounded_channel::<String>();
    let reader = fake.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match message["type"].as_str() {
                Some("control_request") => {
                    let id = &message["request_id"];
                    let request = &message["request"];
                    let answer = match request["subtype"].as_str() {
                        Some("initialize") => Ok(json!({
                            "commands": [{ "name": "compact", "description": "Compact the conversation", "argumentHint": "" }],
                            "agents": [],
                            "output_style": "default",
                            "available_output_styles": ["default"],
                            "models": [
                                { "value": "default", "displayName": "Default (recommended)", "description": "Opus 5.5",
                                  "resolvedModel": "claude-opus-5-5", "supportsAutoMode": true,
                                  "supportsEffort": true, "supportedEffortLevels": ["low", "medium", "high"], "supportsFastMode": true },
                                { "value": "opus", "displayName": "Opus 5.5", "description": "For complex work",
                                  "resolvedModel": "claude-opus-5-5", "supportsAutoMode": true,
                                  "supportsEffort": true, "supportedEffortLevels": ["low", "medium", "high"], "supportsFastMode": true },
                                { "value": "haiku", "displayName": "Haiku 5.5", "description": "Fastest",
                                  "resolvedModel": "claude-haiku-5-5" },
                            ],
                            "account": {},
                            "current_permission_mode": reader.mode.lock().expect("mode").clone(),
                            "fast_mode_state": "off",
                        })),
                        Some("get_context_usage") => {
                            let model = reader.model.lock().expect("model").clone();
                            let window = if model == "haiku" { 200_000 } else { 1_000_000 };
                            Ok(json!({
                                "totalTokens": reader.used.load(Ordering::SeqCst), "maxTokens": window, "rawMaxTokens": window,
                                "percentage": 2, "model": resolved(&model), "categories": [],
                            }))
                        }
                        Some("interrupt") => {
                            reader.interrupted.store(true, Ordering::SeqCst);
                            Ok(json!({}))
                        }
                        Some("stop_task") => {
                            let task = request["task_id"].as_str().unwrap_or("").to_string();
                            let output = reader.scratch.join(format!("{task}.output"));
                            reader
                                .send(&json!({ "type": "system", "subtype": "task_notification", "task_id": task,
                                    "status": "stopped", "output_file": output.to_string_lossy(), "summary": "stopped",
                                    "session_id": reader.session, "uuid": uuid::Uuid::new_v4().to_string() }))
                                .await;
                            reader
                                .send(&json!({ "type": "system", "subtype": "background_tasks_changed", "tasks": [],
                                    "session_id": reader.session, "uuid": uuid::Uuid::new_v4().to_string() }))
                                .await;
                            Ok(json!({}))
                        }
                        Some("apply_flag_settings") => Ok(json!({})),
                        Some("set_model") => {
                            *reader.model.lock().expect("model") =
                                request["model"].as_str().unwrap_or("default").to_string();
                            Ok(json!({}))
                        }
                        Some("set_permission_mode") => {
                            *reader.mode.lock().expect("mode") =
                                request["mode"].as_str().unwrap_or("default").to_string();
                            Ok(json!({}))
                        }
                        _ => Err("Unsupported control request subtype"),
                    };
                    reader.respond(id, answer).await;
                }
                Some("control_response") => {
                    let response = &message["response"];
                    let id = response["request_id"].as_str().unwrap_or("").to_string();
                    if let Some(tx) = reader.waiting.lock().await.remove(&id) {
                        let _ = tx.send(response.clone());
                    }
                }
                Some("user") => {
                    // --replay-user-messages: echo the prompt back.
                    let mut echo = message.clone();
                    echo["isReplay"] = json!(true);
                    reader.send(&echo).await;
                    let text = message["message"]["content"][0]["text"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    let _ = prompts.send(text);
                }
                _ => {}
            }
        }
    });

    while let Some(prompt) = queue.recv().await {
        // The conversation now exists, so it can be resumed.
        let _ = std::fs::write(dir.join(&session), "");
        let script = SCENARIOS
            .iter()
            .find(|(word, _)| prompt.contains(word))
            .map(|(_, s)| *s)
            .unwrap_or(HELLO);
        fake.interrupted.store(false, Ordering::SeqCst);
        let first = fake
            .transcript
            .as_ref()
            .is_some_and(|t| !t.lock().expect("transcript").has_title());
        if let Some(t) = &fake.transcript {
            t.lock().expect("transcript").message(
                "user",
                &json!({ "role": "user", "content": prompt }),
                &Value::Null,
            );
        }
        fake.send(
            &json!({ "type": "system", "subtype": "session_state_changed", "state": "running",
                           "session_id": session, "uuid": uuid::Uuid::new_v4().to_string() }),
        )
        .await;
        run(&fake, script, &session, &cwd, &prompt, resumed).await;
        if let Some(t) = &fake.transcript {
            let mut t = t.lock().expect("transcript");
            t.append(json!({ "type": "last-prompt", "lastPrompt": prompt, "sessionId": session }));
            if first {
                t.append(json!({ "type": "ai-title", "aiTitle": format!("Fake: {prompt}"), "sessionId": session }));
            }
        }
        fake.send(
            &json!({ "type": "system", "subtype": "session_state_changed", "state": "idle",
                           "session_id": session, "uuid": uuid::Uuid::new_v4().to_string() }),
        )
        .await;
    }
}

async fn run(
    fake: &Fake,
    script: &str,
    session: &str,
    cwd: &std::path::Path,
    prompt: &str,
    resumed: bool,
) {
    let cwd = json_inner(&cwd.to_string_lossy());
    let prompt = json_inner(prompt);
    let mut decision = "allow";
    // The answers to the last AskUserQuestion, as JSON (`{{answers}}`).
    let mut answers = String::new();
    for line in script.lines().filter(|l| !l.trim().is_empty()) {
        if fake.interrupted.load(Ordering::SeqCst) {
            break;
        }
        let line = line
            .replace("{{session}}", session)
            .replace("{{cwd}}", &cwd)
            .replace("{{prompt}}", &prompt)
            .replace("{{resumed}}", if resumed { "(resumed) " } else { "" })
            .replace("{{tmp}}", &json_inner(&fake.scratch.to_string_lossy()))
            .replace("{{answers}}", &json_inner(&answers))
            .replace("{{uuid}}", &uuid::Uuid::new_v4().to_string());
        let mut message: Value = serde_json::from_str(&line).expect("scenario line");
        if let Some(only) = message.as_object_mut().and_then(|m| m.remove("fake_if"))
            && only != decision
        {
            continue;
        }
        match message["fake"].as_str() {
            Some("ask") => {
                // As Claude Code does when its settings allow the tool: only hooks are asked.
                if message["hook"].is_string() {
                    let answer = fake
                        .ask(json!({
                            "subtype": "hook_callback",
                            "callback_id": message["hook"],
                            "input": { "hook_event_name": "PreToolUse", "tool_name": message["tool_name"], "tool_input": message["input"] },
                            "tool_use_id": message["tool_use_id"],
                        }))
                        .await;
                    let output = &answer["response"]["hookSpecificOutput"];
                    decision = if output["permissionDecision"] == "deny" {
                        "deny"
                    } else {
                        "allow"
                    };
                    continue;
                }
                let answer = fake
                    .ask(json!({
                        "subtype": "can_use_tool",
                        "tool_name": message["tool_name"],
                        "input": message["input"],
                        "tool_use_id": message["tool_use_id"],
                        "permission_suggestions": message["permission_suggestions"],
                    }))
                    .await;
                decision = if answer["subtype"] == "success"
                    && answer["response"]["behavior"] == "allow"
                {
                    "allow"
                } else {
                    "deny"
                };
                answers = answer["response"]["updatedInput"]["answers"].to_string();
            }
            Some("prompt-hook") => {
                let answer = fake
                    .ask(json!({
                        "subtype": "hook_callback",
                        "callback_id": message["hook"],
                        "input": { "hook_event_name": "UserPromptSubmit", "prompt": prompt },
                    }))
                    .await;
                answers = answer["response"]["hookSpecificOutput"]["additionalContext"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
            }
            Some("ticks") => {
                for _ in 0..200 {
                    if fake.interrupted.load(Ordering::SeqCst) {
                        break;
                    }
                    fake.send(&json!({
                        "type": "stream_event",
                        "event": { "type": "content_block_delta", "index": 0,
                                   "delta": { "type": "text_delta", "text": "tick " } },
                        "parent_tool_use_id": null, "session_id": session,
                    }))
                    .await;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                break;
            }
            Some("exit") => std::process::exit(3),
            Some("write") => {
                let path = message["path"].as_str().unwrap_or("");
                let _ = std::fs::write(path, message["content"].as_str().unwrap_or(""));
            }
            Some(other) => panic!("unknown directive {other}"),
            None => {
                // What get_context_usage reports from now on.
                if message["type"] == "result" && message["origin"].is_null() {
                    let u = &message["usage"];
                    let total = [
                        "input_tokens",
                        "output_tokens",
                        "cache_read_input_tokens",
                        "cache_creation_input_tokens",
                    ]
                    .iter()
                    .filter_map(|k| u[*k].as_u64())
                    .sum::<u64>();
                    if total > 0 {
                        fake.used.store(total, Ordering::SeqCst);
                    }
                }
                fake.say(&message).await
            }
        }
    }
    if fake.interrupted.load(Ordering::SeqCst) || script.contains("\"ticks\"") {
        fake.send(&json!({
            "type": "result", "subtype": "error_during_execution", "is_error": false,
            "duration_ms": 10, "duration_api_ms": 0, "num_turns": 1, "stop_reason": null,
            "session_id": session, "total_cost_usd": 0, "errors": [],
            "usage": { "input_tokens": 0, "output_tokens": 0 },
        }))
        .await;
    }
}
