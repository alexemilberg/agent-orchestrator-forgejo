//! The ACP agent: JSON-RPC over our stdin and stdout, one Claude Code
//! process per session.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::background::{self, Background};
use crate::cli::{self, Claude, Event, Start};
use crate::convert::{Converter, text_chunk};
use crate::fence;
use crate::settings::{
    self, EFFORT_CONFIG_ID, FAST_CONFIG_ID, MODE_CONFIG_ID, MODEL_CONFIG_ID, Settings,
    fast_off_explanation,
};
use crate::transcript;
use crate::web;

/// The ACP protocol version we speak.
const PROTOCOL_VERSION: u64 = 1;

/// JSON-RPC error codes.
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
const METHOD_NOT_FOUND: i64 = -32601;
const AUTH_REQUIRED: i64 = -32000;
/// ACP "resource not found": we do not have that session.
pub const RESOURCE_NOT_FOUND: i64 = -32002;

/// How long a cancelled turn may take to wind down before we call it
/// cancelled anyway (Claude Code wedged, e.g. on a hung background task).
const FORCE_CANCEL_GRACE: Duration = Duration::from_secs(30);

/// The options an `AskUserQuestion` request offers: send the answers, or skip.
const QUESTION_ANSWER: &str = "answer";
const QUESTION_SKIP: &str = "skip";

/// Result origins of cycles Claude Code runs on its own (a finished task's
/// notification, a peer's message): their results answer no prompt unless
/// they name it.
const AUTONOMOUS_ORIGINS: &[&str] = &[
    "task-notification",
    "peer",
    "coordinator",
    "observer",
    "observer-activity",
];

/// A turn Claude Code finished without a result.
const TURN_NO_RESULT: &str = "The turn ended without a result: the agent went idle while this prompt was still in flight \
    (e.g. the model stream dropped mid-turn). Any partial output may be incomplete; please retry.";

/// A JSON-RPC error.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self::new(INTERNAL_ERROR, message)
    }

    fn to_wire(&self) -> Value {
        json!({ "code": self.code, "message": self.message })
    }
}

/// Where Claude Code is.
#[derive(Debug, Clone, Default)]
pub struct Config {
    /// The `claude` executable; found on `PATH` (then `~/.local/bin`) when unset.
    pub claude_executable: Option<PathBuf>,
}

impl Config {
    /// `CLAUDE_CODE_EXECUTABLE`, as the Agent SDK reads it.
    pub fn from_env() -> Self {
        Self {
            claude_executable: std::env::var_os("CLAUDE_CODE_EXECUTABLE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
        }
    }

    fn executable(&self) -> Result<PathBuf, RpcError> {
        self.claude_executable
            .clone()
            .or_else(|| find_on_path("claude"))
            .or_else(|| {
                let name = if cfg!(windows) { "claude.exe" } else { "claude" };
                let path = std::env::home_dir()?.join(".local").join("bin").join(name);
                path.is_file().then_some(path)
            })
            .ok_or_else(|| {
                RpcError::internal(
                    "Claude Code is not installed. Install it and sign in, or set CLAUDE_CODE_EXECUTABLE.",
                )
            })
    }
}

/// The first `name` on `PATH` (with the usual extensions on Windows).
fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let extensions: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    std::env::split_paths(&path).find_map(|dir| {
        extensions
            .iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|candidate| candidate.is_file())
    })
}

// ── The connection to the client ────────────────────────────────────────────

type Answer = Result<Value, RpcError>;

struct Conn {
    out: mpsc::UnboundedSender<Value>,
    pending: Mutex<HashMap<i64, oneshot::Sender<Answer>>>,
    next_id: AtomicI64,
}

impl Conn {
    fn send(&self, message: Value) {
        let _ = self.out.send(message);
    }

    fn reply(&self, id: Value, answer: Answer) {
        self.send(match answer {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(err) => json!({ "jsonrpc": "2.0", "id": id, "error": err.to_wire() }),
        });
    }

    fn update(&self, session_id: &str, update: Value) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": { "sessionId": session_id, "update": update },
        }));
    }

    async fn request(&self, method: &str, params: Value) -> Answer {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().expect("pending lock").insert(id, tx);
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        rx.await
            .unwrap_or_else(|_| Err(RpcError::internal("the client went away")))
    }

    fn resolve(&self, id: i64, answer: Answer) {
        if let Some(tx) = self.pending.lock().expect("pending lock").remove(&id) {
            let _ = tx.send(answer);
        }
    }
}

// ── Sessions ────────────────────────────────────────────────────────────────

struct Turn {
    seq: u64,
    /// The prompt's uuid, which Claude Code echoes and names in its result.
    uuid: String,
    done: oneshot::Sender<Answer>,
    /// The client's note beside the prompt (`_meta.orc.context`), until the
    /// prompt hook takes it.
    context: Option<String>,
    cancelled: bool,
    /// Claude Code took the prompt (echoed it back).
    echoed: bool,
    /// ... and has started running since.
    running: bool,
}

struct State {
    converter: Converter,
    turn: Option<Turn>,
    /// The running Claude Code and its generation; `None` once it exited.
    claude: Option<(u64, Claude)>,
    /// Permission questions waiting for the client, by Claude Code's request id.
    asking: HashMap<String, tokio::task::AbortHandle>,
    /// Model and permission mode; known once Claude Code first started.
    settings: Option<Settings>,
    /// The slash commands Claude Code offers, as ACP `availableCommands`.
    commands: Value,
    /// The title last sent.
    title: Option<String>,
    /// Background work, for the `_ao/session/*` requests.
    background: Background,
    /// Claude Code's last `session_state_changed` state.
    claude_state: Option<String>,
    /// A compaction is running.
    compacting: bool,
}

struct Session {
    id: String,
    cwd: PathBuf,
    executable: PathBuf,
    /// A coding session, a plain chat or a bot (`_meta.orc.profile`).
    profile: cli::Profile,
    /// Who a bot is (`_meta.orc.instructions`).
    instructions: String,
    mcp_servers: Vec<cli::McpServer>,
    /// The plugins' tools a bot uses without asking (`_meta.orc.allowedTools`).
    allowed_tools: Vec<String>,
    /// The chat's attached files (`_meta.orc.filesDir`).
    files_dir: Option<PathBuf>,
    /// A bot that reads private things through its plugins, or did before
    /// (`_meta.orc.guardPages`): what it read stays in the conversation. The
    /// user is asked about the web pages it opens (see [`web`]).
    guard_pages: bool,
    conn: Arc<Conn>,
    state: Mutex<State>,
    /// One prompt at a time; later ones wait their turn.
    prompting: tokio::sync::Mutex<()>,
    generation: AtomicU64,
    turns: AtomicU64,
}

impl Session {
    fn new(
        id: String,
        cwd: PathBuf,
        executable: PathBuf,
        meta: &Value,
        mcp_servers: Vec<cli::McpServer>,
        conn: Arc<Conn>,
    ) -> Arc<Self> {
        let orc = &meta["orc"];
        let profile = cli::Profile::from_meta(meta);
        let mut converter = Converter::new(cwd.clone());
        // Addresses the user wrote earlier in this conversation.
        if profile == cli::Profile::Bot {
            converter
                .pages
                .add_text(orc["given"].as_str().unwrap_or(""));
        }
        let has_plugins = mcp_servers.iter().any(|s| s.name != cli::ORC_SERVER);
        Arc::new(Self {
            state: Mutex::new(State {
                converter,
                turn: None,
                claude: None,
                asking: HashMap::new(),
                settings: None,
                commands: json!([]),
                title: None,
                background: Background::default(),
                claude_state: None,
                compacting: false,
            }),
            id,
            cwd,
            executable,
            guard_pages: profile.is_bot() && (has_plugins || orc["guardPages"] == true),
            profile,
            instructions: orc["instructions"].as_str().unwrap_or("").to_string(),
            mcp_servers,
            allowed_tools: orc["allowedTools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect(),
            files_dir: orc["filesDir"]
                .as_str()
                .filter(|d| Path::new(d).is_absolute())
                .map(PathBuf::from),
            conn,
            prompting: tokio::sync::Mutex::new(()),
            generation: AtomicU64::new(0),
            turns: AtomicU64::new(0),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("session state lock")
    }

    /// Whether the session may switch to `bypassPermissions`: never for a
    /// plain chat or a bot (what they may do is fixed). The launch flag and the
    /// modes offered both follow this, so they always agree.
    fn allow_bypass(&self) -> bool {
        self.profile == cli::Profile::Code && settings::allow_bypass()
    }

    /// The hooks Claude Code calls us for. A plain chat's every Read comes by:
    /// the user's own settings can allow Read everywhere, and then no
    /// permission is asked. So does every prompt, to be given its note: in the
    /// prompt itself it would show up in titles and in commands' arguments.
    /// A bot's file tools come by to be kept to its folder.
    fn hooks(&self) -> Value {
        match self.profile {
            cli::Profile::Chat => json!({
                "PreToolUse": [{ "matcher": "Read", "hookCallbackIds": [READ_HOOK] }],
                "UserPromptSubmit": [{ "hookCallbackIds": [PROMPT_HOOK] }],
            }),
            cli::Profile::Bot | cli::Profile::BotTask => json!({
                "PreToolUse": [
                    { "matcher": fence::FILE_TOOLS, "hookCallbackIds": [FILE_HOOK] },
                    { "matcher": "mcp__.*", "hookCallbackIds": [PLUGIN_HOOK] },
                    { "matcher": "WebFetch", "hookCallbackIds": [WEB_HOOK] },
                ],
                "UserPromptSubmit": [{ "hookCallbackIds": [PROMPT_HOOK] }],
            }),
            cli::Profile::Code => json!({}),
        }
    }

    /// Whether a tool call is a plain chat's Read of something that is not
    /// one of its attached files.
    fn read_outside(&self, tool: &str, input: &Value) -> bool {
        self.profile == cli::Profile::Chat
            && tool == "Read"
            && !self.files_dir.as_deref().is_some_and(|dir| {
                input["file_path"]
                    .as_str()
                    .is_some_and(|p| is_inside(Path::new(p), dir))
            })
    }

    /// Whether a bot's tool call is a file tool that keeps to its folder.
    fn in_bot_folder(&self, tool: &str, input: &Value) -> bool {
        self.profile.is_bot() && fence::allows(tool, input, &self.cwd, self.files_dir.as_deref())
    }

    /// Whether a tool call opens a web page that must be looked at first.
    fn guards_page(&self, tool: &str) -> bool {
        self.guard_pages && tool == "WebFetch"
    }

    fn knows_page(&self, input: &Value) -> bool {
        let url = input["url"].as_str().unwrap_or("");
        self.state().converter.pages.has(url)
    }

    /// Whether a bot's tool is one of a plugin's: a tool server of the session
    /// other than orc's own. Those act on the world outside, so the user is
    /// asked, but for the ones that only read.
    fn is_plugin_tool(&self, tool: &str) -> bool {
        self.profile.is_bot()
            && self.mcp_servers.iter().any(|server| {
                server.name != cli::ORC_SERVER
                    && tool
                        .strip_prefix("mcp__")
                        .and_then(|rest| rest.strip_prefix(server.name.as_str()))
                        .is_some_and(|rest| rest.starts_with("__"))
            })
    }

    fn running(&self) -> Option<Claude> {
        self.state().claude.as_ref().map(|(_, c)| c.clone())
    }

    /// Starts Claude Code on this session's conversation and waits until it
    /// answers `initialize`.
    async fn start(self: &Arc<Self>, start: Start) -> Result<Claude, RpcError> {
        // Started again (after a crash): with the settings it had.
        let known = self.state().settings.clone();
        let opts = cli::Options {
            executable: self.executable.clone(),
            cwd: self.cwd.clone(),
            start: start.clone(),
            permission_mode: known.as_ref().map(|s| s.mode.clone()),
            model: known.as_ref().map(|s| s.model.clone()),
            // A chat's tools only read the web: nothing to bypass.
            allow_bypass: self.allow_bypass(),
            profile: self.profile,
            mcp_servers: self.mcp_servers.clone(),
            files_dir: self.files_dir.clone(),
            instructions: self.instructions.clone(),
            guard_pages: self.guard_pages,
        };
        let (claude, events) = cli::spawn(&opts).map_err(|e| {
            RpcError::internal(format!(
                "Could not start Claude Code ({}): {e}",
                self.executable.display()
            ))
        })?;
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        self.state().claude = Some((generation, claude.clone()));
        tokio::spawn(self.clone().pump(generation, claude.clone(), events));

        let init = match claude
            .request(json!({ "subtype": "initialize", "hooks": self.hooks() }))
            .await
        {
            Ok(init) => init,
            Err(err) => {
                claude.kill().await;
                let stderr = claude.stderr_tail();
                if matches!(start, Start::Resume(_))
                    && (err.contains("No conversation found")
                        || stderr.contains("No conversation found"))
                {
                    return Err(RpcError::new(
                        RESOURCE_NOT_FOUND,
                        format!("Resource not found: {}", start.session_id()),
                    ));
                }
                return Err(RpcError::internal(format!(
                    "Claude Code did not start: {err}"
                )));
            }
        };
        {
            let mut state = self.state();
            if state.settings.is_none() {
                state.settings = Some(Settings::from_initialize(&init, self.allow_bypass()));
            }
            state.commands = available_commands(&init["commands"]);
        }
        // Started again: its effort and fast mode too.
        if let Some(known) = &known {
            let mut flags = serde_json::Map::new();
            if known.effort != "default" {
                flags.insert("effortLevel".into(), json!(known.effort));
            }
            if known.fast {
                flags.insert("fastMode".into(), json!(true));
            }
            if !flags.is_empty() {
                let _ = claude
                    .request(json!({ "subtype": "apply_flag_settings", "settings": flags }))
                    .await;
            }
        }
        // The model it really runs and its window; this costs no tokens.
        self.probe_context(&claude, true).await;
        Ok(claude)
    }

    /// Asks Claude Code for its context usage: the window size (and, when
    /// `learn_model`, which model runs). Sends a usage update when the
    /// window changes what the client was told.
    async fn probe_context(&self, claude: &Claude, learn_model: bool) {
        let asked = claude.request(json!({ "subtype": "get_context_usage" }));
        let Ok(Ok(usage)) = tokio::time::timeout(Duration::from_secs(5), asked).await else {
            return;
        };
        let update = {
            let mut state = self.state();
            if learn_model
                && let (Some(live), Some(settings)) =
                    (usage["model"].as_str(), state.settings.as_mut())
            {
                settings.note_live_model(live);
            }
            usage["rawMaxTokens"]
                .as_u64()
                .and_then(|size| state.converter.set_context_window(size))
        };
        if let Some(update) = update {
            self.conn.update(&self.id, update);
        }
    }

    /// The settings catalog as ACP `configOptions`.
    fn config_options(&self) -> Value {
        self.state()
            .settings
            .as_ref()
            .map(Settings::config_options)
            .unwrap_or_else(|| json!([]))
    }

    /// Tells the client the mode changed on Claude Code's side.
    fn announce_mode(&self, mode: &str) {
        self.conn.update(
            &self.id,
            json!({ "sessionUpdate": "current_mode_update", "currentModeId": mode }),
        );
        self.conn.update(
            &self.id,
            json!({ "sessionUpdate": "config_option_update", "configOptions": self.config_options() }),
        );
    }

    /// `session/set_config_option`: the new catalog.
    async fn set_option(self: &Arc<Self>, id: &str, value: &Value) -> Answer {
        // Fast mode may come as a switch.
        let value = match value {
            Value::Bool(on) => json!(if *on { "on" } else { "off" }),
            other => other.clone(),
        };
        let Some(value) = value.as_str() else {
            return Err(RpcError::new(
                INVALID_PARAMS,
                format!("{id} takes a string"),
            ));
        };
        let claude = self.ensure_running().await?;
        let mut next = self
            .state()
            .settings
            .clone()
            .ok_or_else(|| RpcError::internal("Claude Code has not started"))?;
        let invalid = |e: String| RpcError::new(INVALID_PARAMS, e);
        let refused =
            |e: String| RpcError::internal(format!("Claude Code did not take the setting: {e}"));
        match id {
            MODE_CONFIG_ID => {
                next.set_mode(value).map_err(invalid)?;
                claude
                    .request(json!({ "subtype": "set_permission_mode", "mode": value }))
                    .await
                    .map_err(refused)?;
            }
            EFFORT_CONFIG_ID => {
                next.set_effort(value).map_err(invalid)?;
                let level = if value == "default" {
                    Value::Null
                } else {
                    json!(value)
                };
                claude
                    .request(json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": level } }))
                    .await
                    .map_err(refused)?;
            }
            FAST_CONFIG_ID => {
                let on = match value {
                    "on" => true,
                    "off" => false,
                    other => {
                        return Err(invalid(format!(
                            "Invalid value for config option fast: {other}"
                        )));
                    }
                };
                next.set_fast(on).map_err(invalid)?;
                claude
                    .request(
                        json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": on } }),
                    )
                    .await
                    .map_err(refused)?;
            }
            MODEL_CONFIG_ID => {
                let effort = next.effort.clone();
                let downgraded = next.set_model(value).map_err(invalid)?;
                claude
                    .request(json!({ "subtype": "set_model", "model": value }))
                    .await
                    .map_err(refused)?;
                if next.effort != effort {
                    claude
                        .request(json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": null } }))
                        .await
                        .map_err(refused)?;
                }
                if downgraded {
                    claude
                        .request(json!({ "subtype": "set_permission_mode", "mode": "default" }))
                        .await
                        .map_err(refused)?;
                }
            }
            other => {
                return Err(RpcError::new(
                    INVALID_PARAMS,
                    format!("Unknown config option: {other}"),
                ));
            }
        }
        self.state().settings = Some(next);
        if id == MODEL_CONFIG_ID {
            self.probe_context(&claude, false).await;
        }
        Ok(json!({ "configOptions": self.config_options() }))
    }

    /// Sends the session's title when Claude Code's transcript has a new one.
    fn refresh_title(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move {
            let (cwd, id) = (me.cwd.clone(), me.id.clone());
            let title = tokio::task::spawn_blocking(move || {
                transcript::find(&cwd, &id).and_then(|p| transcript::title(&transcript::read(&p)))
            })
            .await
            .ok()
            .flatten();
            let Some(title) = title else { return };
            {
                let mut state = me.state();
                if state.title.as_ref() == Some(&title) {
                    return;
                }
                state.title = Some(title.clone());
            }
            me.conn.update(
                &me.id,
                json!({ "sessionUpdate": "session_info_update", "title": title }),
            );
        });
    }

    /// Replays the conversation from Claude Code's transcript (`session/load`).
    async fn replay(&self) {
        let entries = self.transcript().await;
        let mut converter = Converter::new(self.cwd.clone());
        for entry in transcript::main_chain(&entries) {
            for update in converter.replay(entry) {
                self.conn.update(&self.id, update);
            }
        }
    }

    /// Every entry of Claude Code's transcript of this conversation.
    async fn transcript(&self) -> Vec<Value> {
        let (cwd, id) = (self.cwd.clone(), self.id.clone());
        tokio::task::spawn_blocking(move || {
            transcript::find(&cwd, &id)
                .map(|p| transcript::read(&p))
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default()
    }

    /// Takes the pages that searches found before this conversation was
    /// reopened, so that they still open unasked.
    async fn recall_searches(&self) {
        let entries = self.transcript().await;
        let mut state = self.state();
        for result in transcript::searches(&entries) {
            state.converter.pages.add_search(result);
        }
    }

    fn send_commands(&self) {
        let commands = self.state().commands.clone();
        self.conn.update(
            &self.id,
            json!({ "sessionUpdate": "available_commands_update", "availableCommands": commands }),
        );
    }

    /// The running Claude Code, started again (on the same conversation)
    /// after it exited.
    async fn ensure_running(self: &Arc<Self>) -> Result<Claude, RpcError> {
        if let Some(claude) = self.running() {
            return Ok(claude);
        }
        let started = match self.start(Start::Resume(self.id.clone())).await {
            // Nothing was said in it yet, so there is nothing to resume.
            Err(err) if err.code == RESOURCE_NOT_FOUND => {
                self.start(Start::New(self.id.clone())).await
            }
            other => other,
        };
        // Started again, it read its skills and commands again: skills
        // added meanwhile reach the client's `/` menu.
        if started.is_ok() {
            self.send_commands();
        }
        started
    }

    /// Relays Claude Code's messages until it exits.
    async fn pump(
        self: Arc<Self>,
        generation: u64,
        claude: Claude,
        mut events: mpsc::UnboundedReceiver<Event>,
    ) {
        while let Some(event) = events.recv().await {
            match event {
                Event::Message(message) => self.on_message(&message),
                Event::ControlRequest {
                    request_id,
                    request,
                } => self.on_control_request(&claude, request_id, request),
                Event::ControlCancel { request_id } => {
                    let asking = self.state().asking.remove(&request_id);
                    if let Some(task) = asking {
                        task.abort();
                        claude
                            .respond(&request_id, Err("Tool use aborted".into()))
                            .await;
                    }
                }
                Event::Exited { stderr } => {
                    let turn = {
                        let mut state = self.state();
                        if state.claude.as_ref().is_some_and(|(g, _)| *g == generation) {
                            state.claude = None;
                            state.turn.take()
                        } else {
                            None
                        }
                    };
                    if let Some(turn) = turn {
                        let answer = if turn.cancelled {
                            Ok(json!({ "stopReason": "cancelled" }))
                        } else if stderr.is_empty() {
                            Err(RpcError::internal("Claude Code exited during the turn"))
                        } else {
                            Err(RpcError::internal(format!(
                                "Claude Code exited during the turn: {stderr}"
                            )))
                        };
                        let _ = turn.done.send(answer);
                    }
                }
            }
        }
    }

    fn on_message(self: &Arc<Self>, message: &Value) {
        let kind = message["type"].as_str().unwrap_or("");
        let subtype = message["subtype"].as_str().unwrap_or("");
        let state_change = (kind == "system" && subtype == "session_state_changed")
            .then(|| message["state"].as_str().unwrap_or(""));
        if state_change == Some("idle") {
            self.refresh_title();
        }
        // Context usage to ask for once the result is out (and the usage it replaces).
        let mut probe_after_result = None;
        let mut compacted = None;
        let (updates, settle) = {
            let mut state = self.state();
            let mut updates = Vec::new();
            let mut settle = None;

            if kind == "system" {
                match subtype {
                    "task_started"
                    | "task_updated"
                    | "task_notification"
                    | "background_tasks_changed" => state.background.observe(message),
                    "status" => {
                        let status = if message["status"] == "compacting" && !state.compacting {
                            state.compacting = true;
                            Some(json!({ "status": "started" }))
                        } else if state.compacting && message["compact_result"] == "success" {
                            state.compacting = false;
                            Some(json!({ "status": "completed" }))
                        } else if state.compacting && message["compact_result"] == "failed" {
                            state.compacting = false;
                            Some(json!({ "status": "failed", "error": {
                                "message": message["compact_error"].as_str().unwrap_or("") } }))
                        } else {
                            None
                        };
                        if let Some(status) = status {
                            // Shown instead of reply text: it counts as delivered.
                            state.converter.delivered_text = true;
                            updates.push(compaction_update(status));
                        }
                    }
                    "compact_boundary" => {
                        compacted = Some(message["compact_metadata"].clone());
                    }
                    _ => {}
                }
            }
            if let Some(new_state) = state_change {
                let entered_running =
                    new_state == "running" && state.claude_state.as_deref() != Some("running");
                state.claude_state = Some(new_state.to_string());
                if let Some(turn) = state.turn.as_mut()
                    && turn.echoed
                {
                    if entered_running {
                        turn.running = true;
                    } else if new_state == "idle" && turn.running {
                        // Claude Code went idle with this prompt taken and no result.
                        let turn = state.turn.take().expect("turn");
                        let answer = if turn.cancelled {
                            Ok(json!({ "stopReason": "cancelled" }))
                        } else {
                            Err(RpcError::internal(TURN_NO_RESULT))
                        };
                        settle = Some((turn.done, answer));
                    }
                }
            }
            if kind == "user"
                && message["isReplay"] == true
                && let (Some(turn), Some(uuid)) = (state.turn.as_mut(), message["uuid"].as_str())
                && turn.uuid == uuid
            {
                turn.echoed = true;
            }
            // Fast mode as Claude Code reports it.
            if (kind == "result" || subtype == "init")
                && let Some(fast) = message["fast_mode_state"].as_str()
                && let Some(settings) = state.settings.as_mut()
            {
                let was_on = settings.fast;
                if settings.note_fast_state(fast, message["fast_mode_disabled_reason"].as_str()) {
                    if was_on
                        && !settings.fast
                        && let Some(why) = settings
                            .fast_reason
                            .as_deref()
                            .and_then(fast_off_explanation)
                    {
                        updates.push(text_chunk(
                            "agent_message_chunk",
                            &format!("**Fast mode turned off:** {why}."),
                        ));
                    }
                    updates.push(json!({ "sessionUpdate": "config_option_update", "configOptions": settings.config_options() }));
                }
            }

            updates.extend(state.converter.on_message(message));
            for (command, text) in std::mem::take(&mut state.converter.launches) {
                state.background.note_launch(command.as_deref(), &text);
            }
            if std::mem::take(&mut state.converter.entered_plan_mode)
                && let Some(settings) = state.settings.as_mut()
                && settings.mode != "plan"
                && settings.set_mode("plan").is_ok()
            {
                updates.push(
                    json!({ "sessionUpdate": "current_mode_update", "currentModeId": "plan" }),
                );
                updates.push(json!({ "sessionUpdate": "config_option_update", "configOptions": settings.config_options() }));
            }
            if kind == "result"
                && let Some(turn) = state.turn.as_ref()
            {
                let named: Vec<&str> = match &message["user_message_uuids"] {
                    Value::Array(ids) => ids.iter().filter_map(Value::as_str).collect(),
                    _ => message["user_message_uuid"].as_str().into_iter().collect(),
                };
                let names_turn = named.contains(&turn.uuid.as_str());
                let autonomous = message["origin"]["kind"]
                    .as_str()
                    .is_some_and(|k| AUTONOMOUS_ORIGINS.contains(&k));
                // A cycle Claude Code ran on its own, or another prompt's
                // result, does not end this turn.
                let answers = names_turn || (!autonomous && named.is_empty());
                if answers {
                    let cancelled = turn.cancelled;
                    let delivered = state.converter.delivered_text;
                    let (answer, extra) = turn_outcome(message, cancelled, delivered);
                    updates.extend(extra);
                    settle = state.turn.take().map(|t| (t.done, answer));
                    if !cancelled {
                        probe_after_result = Some(state.converter.last_usage());
                    }
                }
            }
            (updates, settle)
        };
        for update in updates {
            self.conn.update(&self.id, update);
        }
        if let Some((done, answer)) = settle {
            let _ = done.send(answer);
        }
        // Claude Code's own estimate of the context in use, after the turn
        // ended (it can take a moment on a long conversation).
        if let Some(seen) = probe_after_result
            && let Some(claude) = self.running()
        {
            let me = self.clone();
            tokio::spawn(async move {
                let asked = claude.request(json!({ "subtype": "get_context_usage" }));
                if let Ok(Ok(usage)) = tokio::time::timeout(Duration::from_secs(10), asked).await
                    && let Some(used) = usage["totalTokens"].as_u64()
                {
                    let size = usage["rawMaxTokens"].as_u64().unwrap_or(0);
                    let update = me.state().converter.set_context_usage(used, size, seen);
                    if let Some(update) = update {
                        me.conn.update(&me.id, update);
                    }
                }
            });
        }
        // After compaction: what it freed, then how full the context is now.
        if let Some(metadata) = compacted {
            let me = self.clone();
            let claude = self.running();
            tokio::spawn(async move {
                let mut used = None;
                if let Some(claude) = claude {
                    let asked = claude.request(json!({ "subtype": "get_context_usage" }));
                    if let Ok(Ok(usage)) =
                        tokio::time::timeout(Duration::from_secs(10), asked).await
                    {
                        used = usage["totalTokens"].as_u64().filter(|u| *u > 0);
                    }
                }
                let (pre, post) = (
                    metadata["pre_tokens"].as_u64(),
                    metadata["post_tokens"].as_u64(),
                );
                let figures = match (used, pre, post) {
                    (Some(after), Some(pre), Some(post)) if pre > post => Some(
                        json!({ "status": "completed", "tokensAfter": after, "tokensBefore": after + pre - post }),
                    ),
                    (Some(after), _, _) => {
                        Some(json!({ "status": "completed", "tokensAfter": after }))
                    }
                    (None, Some(pre), Some(post)) => Some(
                        json!({ "status": "completed", "tokensBefore": pre, "tokensAfter": post }),
                    ),
                    _ => None,
                };
                if let Some(figures) = figures {
                    me.conn.update(&me.id, compaction_update(figures));
                }
                let update = me.state().converter.compacted(used);
                me.conn.update(&me.id, update);
            });
        }
    }

    fn on_control_request(self: &Arc<Self>, claude: &Claude, request_id: String, request: Value) {
        let claude = claude.clone();
        if request["subtype"] == "hook_callback" && request["callback_id"] == READ_HOOK {
            let input = &request["input"];
            let tool = input["tool_name"].as_str().unwrap_or("");
            let answer = if self.read_outside(tool, &input["tool_input"]) {
                json!({ "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": READ_REFUSED,
                } })
            } else {
                json!({})
            };
            tokio::spawn(async move { claude.respond(&request_id, Ok(answer)).await });
            return;
        }
        if request["subtype"] == "hook_callback" && request["callback_id"] == PLUGIN_HOOK {
            // Asked for whatever the user's own rules and permission mode say:
            // those were made for coding.
            let tool = request["input"]["tool_name"].as_str().unwrap_or("");
            let answer = if self.is_plugin_tool(tool) {
                let reads = self.allowed_tools.iter().any(|t| t == tool);
                json!({ "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": if reads { "allow" } else { "ask" },
                } })
            } else {
                json!({})
            };
            tokio::spawn(async move { claude.respond(&request_id, Ok(answer)).await });
            return;
        }
        if request["subtype"] == "hook_callback" && request["callback_id"] == WEB_HOOK {
            let input = &request["input"];
            let answer = if self.guards_page(input["tool_name"].as_str().unwrap_or("")) {
                let known = self.knows_page(&input["tool_input"]);
                json!({ "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": if known { "allow" } else { "ask" },
                } })
            } else {
                json!({})
            };
            tokio::spawn(async move { claude.respond(&request_id, Ok(answer)).await });
            return;
        }
        if request["subtype"] == "hook_callback" && request["callback_id"] == FILE_HOOK {
            let input = &request["input"];
            let tool = input["tool_name"].as_str().unwrap_or("");
            let mut answer = json!({ "hookEventName": "PreToolUse" });
            // Allowed here, so no permission mode of the user's asks or refuses.
            if self.in_bot_folder(tool, &input["tool_input"]) {
                answer["permissionDecision"] = json!("allow");
            } else {
                answer["permissionDecision"] = json!("deny");
                answer["permissionDecisionReason"] = json!(FILE_REFUSED);
            }
            let answer = json!({ "hookSpecificOutput": answer });
            tokio::spawn(async move { claude.respond(&request_id, Ok(answer)).await });
            return;
        }
        if request["subtype"] == "hook_callback" && request["callback_id"] == PROMPT_HOOK {
            let context = self
                .state()
                .turn
                .as_mut()
                .and_then(|turn| turn.context.take());
            let answer = match context {
                Some(context) => json!({ "hookSpecificOutput": {
                    "hookEventName": "UserPromptSubmit",
                    "additionalContext": context,
                } }),
                None => json!({}),
            };
            tokio::spawn(async move { claude.respond(&request_id, Ok(answer)).await });
            return;
        }
        if request["subtype"] != "can_use_tool" {
            tokio::spawn(async move {
                let subtype = request["subtype"].as_str().unwrap_or("?").to_string();
                claude
                    .respond(
                        &request_id,
                        Err(format!("Unsupported control request: {subtype}")),
                    )
                    .await;
            });
            return;
        }
        let me = self.clone();
        let id = request_id.clone();
        let task = tokio::spawn(async move {
            let outcome = me.ask_permission(&request).await;
            me.state().asking.remove(&id);
            claude.respond(&id, outcome).await;
        });
        self.state().asking.insert(request_id, task.abort_handle());
    }

    /// Asks the client whether a tool may run; Claude Code's answer.
    async fn ask_permission(&self, request: &Value) -> Result<Value, String> {
        let name = request["tool_name"].as_str().unwrap_or("");
        let input = request["input"].clone();
        let tool_use_id = request["tool_use_id"].as_str().unwrap_or("").to_string();
        // Refused by the hook already; here too, so the user is never asked.
        if self.read_outside(name, &input) {
            return Ok(json!({
                "behavior": "deny",
                "message": READ_REFUSED,
                "toolUseID": tool_use_id,
            }));
        }
        // What a bot may do is settled up front, but for what its plugins do:
        // anything else that asks (a rule of the user's own, say) is refused.
        if self.is_plugin_tool(name) && !self.allowed_tools.iter().any(|t| t == name) {
            return self.ask_for_bot(name, name, input, &tool_use_id).await;
        }
        if self.guards_page(name) {
            if self.knows_page(&input) {
                return Ok(
                    json!({ "behavior": "allow", "updatedInput": input, "toolUseID": tool_use_id }),
                );
            }
            if let Some(site) = web::tool(input["url"].as_str().unwrap_or("")) {
                return self.ask_for_bot(name, &site, input, &tool_use_id).await;
            }
        }
        if self.profile.is_bot() && !self.is_plugin_tool(name) && !self.in_bot_folder(name, &input)
        {
            let message = if fence::is_file_tool(name) {
                FILE_REFUSED
            } else {
                BOT_REFUSED
            };
            return Ok(json!({ "behavior": "deny", "message": message, "toolUseID": tool_use_id }));
        }
        if self.profile.is_bot() {
            return Ok(
                json!({ "behavior": "allow", "updatedInput": input, "toolUseID": tool_use_id }),
            );
        }
        let (announce, tool_call) =
            self.state()
                .converter
                .permission_tool_call(&tool_use_id, name, &input);
        if let Some(announce) = announce {
            self.conn.update(&self.id, announce);
        }
        let suggestions = match &request["permission_suggestions"] {
            Value::Array(s) if !s.is_empty() => Some(Value::Array(s.clone())),
            _ => None,
        };
        if name == "ExitPlanMode" {
            return self
                .ask_exit_plan(tool_call, input, &tool_use_id, suggestions)
                .await;
        }
        // Asked in every mode, bypass too: only the user can answer.
        if name == "AskUserQuestion" {
            return self.ask_question(tool_call, input, &tool_use_id).await;
        }
        let mode = self.state().settings.as_ref().map(|s| s.mode.clone());
        if mode.as_deref() == Some("bypassPermissions") && request["matched_ask_rule"].is_null() {
            return Ok(json!({
                "behavior": "allow", "updatedInput": input, "toolUseID": tool_use_id,
                "updatedPermissions": suggestions.unwrap_or_else(|| json!([{
                    "type": "addRules", "rules": [{ "toolName": name }],
                    "behavior": "allow", "destination": "session",
                }])),
            }));
        }
        let answer = self
            .conn
            .request(
                "session/request_permission",
                json!({
                    "sessionId": self.id,
                    "toolCall": tool_call,
                    "options": [
                        { "kind": "reject_once", "name": "Deny", "optionId": "reject" },
                        { "kind": "allow_once", "name": "Allow Once", "optionId": "allow" },
                        { "kind": "allow_always", "name": "Always Allow", "optionId": "allow_always" },
                    ],
                }),
            )
            .await;
        let outcome = match answer {
            Ok(answer) => answer["outcome"].clone(),
            Err(err) => return Err(format!("Tool use aborted: {}", err.message)),
        };
        if outcome["outcome"] != "selected" {
            return Err("Tool use aborted".into());
        }
        let mut result = match outcome["optionId"].as_str() {
            Some("allow") => json!({ "behavior": "allow", "updatedInput": input }),
            Some("allow_always") => {
                let rules = match suggestions {
                    Some(s) => s,
                    None => json!([{
                        "type": "addRules", "rules": [{ "toolName": name }],
                        "behavior": "allow", "destination": "session",
                    }]),
                };
                json!({ "behavior": "allow", "updatedInput": input, "updatedPermissions": rules })
            }
            _ => json!({ "behavior": "deny", "message": "User refused permission to run tool" }),
        };
        result["toolUseID"] = json!(tool_use_id);
        Ok(result)
    }

    /// A bot's plugin tool or web page. The client is told which it is
    /// (`_meta.orc.tool`: the tool, or the site), and remembers what is always
    /// allowed: here every yes is for this once.
    async fn ask_for_bot(
        &self,
        name: &str,
        asked: &str,
        input: Value,
        tool_use_id: &str,
    ) -> Result<Value, String> {
        let (announce, tool_call) =
            self.state()
                .converter
                .permission_tool_call(tool_use_id, name, &input);
        if let Some(announce) = announce {
            self.conn.update(&self.id, announce);
        }
        let answer = self
            .conn
            .request(
                "session/request_permission",
                json!({
                    "sessionId": self.id,
                    "toolCall": tool_call,
                    "options": [
                        { "kind": "allow_once", "name": "Allow", "optionId": "allow" },
                        { "kind": "allow_always", "name": "Always allow", "optionId": "allow_always" },
                        { "kind": "reject_once", "name": "Deny", "optionId": "reject" },
                    ],
                    "_meta": { "orc": { "tool": asked } },
                }),
            )
            .await
            .map_err(|e| format!("Tool use aborted: {}", e.message))?;
        let outcome = &answer["outcome"];
        if outcome["outcome"] != "selected" {
            return Err("Tool use aborted".into());
        }
        Ok(match outcome["optionId"].as_str() {
            Some("allow" | "allow_always") => {
                json!({ "behavior": "allow", "updatedInput": input, "toolUseID": tool_use_id })
            }
            _ => json!({ "behavior": "deny", "message": PLUGIN_DENIED, "toolUseID": tool_use_id }),
        })
    }

    /// `AskUserQuestion`: the questions go to the client in the permission
    /// request's `_meta.orc.questions`; the user's choices come back in the
    /// outcome's `_meta.orc.answers` (question text → label, an array of
    /// labels for a multi-select, or their own words) and reach Claude Code
    /// as the tool's `updatedInput.answers`, beside the questions it asked.
    async fn ask_question(
        &self,
        tool_call: Value,
        input: Value,
        tool_use_id: &str,
    ) -> Result<Value, String> {
        let questions = match &input["questions"] {
            Value::Array(q) if !q.is_empty() => Value::Array(q.clone()),
            _ => return Err("AskUserQuestion needs at least one question".into()),
        };
        let answer = self
            .conn
            .request(
                "session/request_permission",
                json!({
                    "sessionId": self.id,
                    "toolCall": tool_call,
                    "options": [
                        { "kind": "allow_once", "name": "Submit answers", "optionId": QUESTION_ANSWER },
                        { "kind": "reject_once", "name": "Skip", "optionId": QUESTION_SKIP },
                    ],
                    "_meta": { "orc": { "questions": questions } },
                }),
            )
            .await
            .map_err(|e| format!("Tool use aborted: {}", e.message))?;
        let outcome = &answer["outcome"];
        if outcome["outcome"] != "selected" {
            return Err("Tool use aborted".into());
        }
        let answers = &outcome["_meta"]["orc"]["answers"];
        if outcome["optionId"] == QUESTION_ANSWER && answers.is_object() {
            let mut updated = input;
            updated["answers"] = answers.clone();
            return Ok(
                json!({ "behavior": "allow", "updatedInput": updated, "toolUseID": tool_use_id }),
            );
        }
        Ok(json!({
            "behavior": "deny",
            "message": "The user skipped these questions. Continue with your best judgement, or ask in plain text.",
            "toolUseID": tool_use_id,
        }))
    }

    /// Leaving plan mode: the client picks the mode to continue in, or to
    /// keep planning.
    async fn ask_exit_plan(
        &self,
        tool_call: Value,
        input: Value,
        tool_use_id: &str,
        suggestions: Option<Value>,
    ) -> Result<Value, String> {
        let offered: Vec<Value> = {
            let state = self.state();
            let offers = |mode: &str| state.settings.as_ref().is_some_and(|s| s.offers_mode(mode));
            [
                (
                    "allow_always",
                    "Yes, and bypass permissions",
                    "bypassPermissions",
                ),
                ("allow_always", "Yes, and use \"auto\" mode", "auto"),
                ("allow_always", "Yes, and auto-accept edits", "acceptEdits"),
                ("allow_once", "Yes, and manually approve edits", "default"),
                ("reject_once", "No, keep planning", "plan"),
            ]
            .into_iter()
            .filter(|(_, _, mode)| offers(mode))
            .map(|(kind, name, mode)| json!({ "kind": kind, "name": name, "optionId": mode }))
            .collect()
        };
        let answer = self
            .conn
            .request(
                "session/request_permission",
                json!({ "sessionId": self.id, "toolCall": tool_call, "options": offered }),
            )
            .await
            .map_err(|e| format!("Tool use aborted: {}", e.message))?;
        let outcome = &answer["outcome"];
        if outcome["outcome"] != "selected" {
            return Err("Tool use aborted".into());
        }
        let chosen = outcome["optionId"].as_str().unwrap_or("");
        let was_offered = offered.iter().any(|o| o["optionId"] == chosen);
        if was_offered && chosen != "plan" {
            let set = self
                .state()
                .settings
                .as_mut()
                .is_some_and(|s| s.set_mode(chosen).is_ok());
            if set {
                self.announce_mode(chosen);
            }
            return Ok(json!({
                "behavior": "allow", "updatedInput": input, "toolUseID": tool_use_id,
                "updatedPermissions": suggestions.unwrap_or_else(|| json!([
                    { "type": "setMode", "mode": chosen, "destination": "session" },
                ])),
            }));
        }
        Ok(json!({
            "behavior": "deny", "message": "User rejected request to exit plan mode.",
            "toolUseID": tool_use_id,
        }))
    }

    async fn prompt(self: &Arc<Self>, content: Vec<Value>, context: Option<String>) -> Answer {
        let _one_at_a_time = self.prompting.lock().await;
        let claude = self.ensure_running().await?;
        let seq = self.turns.fetch_add(1, Ordering::Relaxed) + 1;
        let uuid = uuid::Uuid::new_v4().to_string();
        let (done, answer) = oneshot::channel();
        {
            let mut state = self.state();
            state.converter.begin_turn();
            // Only the user's own messages to a bot come with a note. A task's
            // result does not, and what a task is told the bot wrote.
            if self.profile == cli::Profile::Bot && context.is_some() {
                for block in content.iter().filter(|b| b["type"] == "text") {
                    let text = block["text"].as_str().unwrap_or("");
                    state.converter.pages.add_text(text);
                }
            }
            state.turn = Some(Turn {
                seq,
                uuid: uuid.clone(),
                done,
                context,
                cancelled: false,
                echoed: false,
                running: false,
            });
        }
        if let Err(err) = claude.send_prompt(content, &uuid).await {
            let mut state = self.state();
            if state.turn.as_ref().is_some_and(|t| t.seq == seq) {
                state.turn = None;
            }
            return Err(RpcError::internal(err));
        }
        answer
            .await
            .unwrap_or_else(|_| Err(RpcError::internal("the turn was dropped")))
    }

    fn cancel(self: &Arc<Self>) {
        let seq = {
            let mut state = self.state();
            match state.turn.as_mut() {
                Some(turn) => {
                    turn.cancelled = true;
                    turn.seq
                }
                None => return,
            }
        };
        if let Some(claude) = self.running() {
            tokio::spawn(async move {
                if let Err(err) = claude.request(json!({ "subtype": "interrupt" })).await {
                    tracing::debug!(error = %err, "Claude Code did not take the interrupt");
                }
            });
        }
        // Claude Code normally ends the turn at once; never wait forever.
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(FORCE_CANCEL_GRACE).await;
            let turn = {
                let mut state = me.state();
                match &state.turn {
                    Some(t) if t.seq == seq => state.turn.take(),
                    _ => None,
                }
            };
            if let Some(turn) = turn {
                let _ = turn.done.send(Ok(json!({ "stopReason": "cancelled" })));
            }
        });
    }

    /// Stops a running background task (Claude Code's `stop_task`).
    async fn stop_background_task(&self, task_id: &str) -> Answer {
        let not_running = || RpcError::new(INVALID_PARAMS, "Background task is not running.");
        if !self.state().background.is_live(task_id) {
            return Err(not_running());
        }
        let claude = self
            .running()
            .ok_or_else(|| RpcError::new(INVALID_PARAMS, "Live Claude session unavailable."))?;
        if claude
            .request(json!({ "subtype": "stop_task", "task_id": task_id }))
            .await
            .is_ok()
        {
            return Ok(json!({}));
        }
        // A refusal can come just before the task ends on its own.
        let until = tokio::time::Instant::now() + Duration::from_secs(1);
        while tokio::time::Instant::now() < until {
            if !self.state().background.is_live(task_id) {
                return Err(not_running());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Err(RpcError::internal("Stop not acknowledged; try again."))
    }

    async fn close(&self) {
        let claude = self.state().claude.take();
        if let Some((_, claude)) = claude {
            claude.kill().await;
        }
    }
}

/// A compaction step, as `session_info_update` metadata (`orc/compaction`).
fn compaction_update(status: Value) -> Value {
    json!({ "sessionUpdate": "session_info_update", "_meta": { "orc/compaction": status } })
}

/// How a turn ends, given its `result` message: the `session/prompt`
/// answer, and any text to show first.
fn turn_outcome(result: &Value, cancelled: bool, delivered_text: bool) -> (Answer, Vec<Value>) {
    if cancelled {
        return (Ok(json!({ "stopReason": "cancelled" })), vec![]);
    }
    let stop = |reason: &str| Ok(json!({ "stopReason": reason }));
    let is_error = result["is_error"].as_bool().unwrap_or(false);
    let text = result["result"].as_str().unwrap_or("");
    let errors = || {
        let joined = result["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if joined.is_empty() {
            result["subtype"].as_str().unwrap_or("error").to_string()
        } else {
            joined
        }
    };
    let max_tokens = result["stop_reason"] == "max_tokens";
    match result["subtype"].as_str() {
        Some("success") => {
            if text.contains("Please run /login") {
                return (
                    Err(RpcError::new(
                        AUTH_REQUIRED,
                        format!("Authentication required: {text}"),
                    )),
                    vec![],
                );
            }
            if max_tokens {
                return (stop("max_tokens"), vec![]);
            }
            if is_error {
                let message = if text.is_empty() {
                    "Claude Code failed"
                } else {
                    text
                };
                return (Err(RpcError::internal(message)), vec![]);
            }
            // A turn that streamed nothing (a local command such as /cost, or a
            // cached reply) still shows its answer.
            let output_tokens = result["usage"]["output_tokens"].as_u64().unwrap_or(0);
            let extra = if !delivered_text && output_tokens == 0 && !text.is_empty() {
                vec![text_chunk("agent_message_chunk", text)]
            } else {
                vec![]
            };
            (stop("end_turn"), extra)
        }
        Some("error_during_execution") => {
            if max_tokens {
                (stop("max_tokens"), vec![])
            } else if is_error {
                (Err(RpcError::internal(errors())), vec![])
            } else {
                (stop("end_turn"), vec![])
            }
        }
        Some(
            "error_max_turns" | "error_max_budget_usd" | "error_max_structured_output_retries",
        ) => {
            if is_error {
                (Err(RpcError::internal(errors())), vec![])
            } else {
                (stop("max_turn_requests"), vec![])
            }
        }
        _ => (stop("end_turn"), vec![]),
    }
}

/// Commands Claude Code lists in `initialize` that make no sense here.
const UNSUPPORTED_COMMANDS: &[&str] = &[
    "clear",
    "cost",
    "keybindings-help",
    "login",
    "logout",
    "output-style:new",
    "release-notes",
    "todos",
];

/// Claude Code's slash commands as ACP `availableCommands`.
fn available_commands(commands: &Value) -> Value {
    commands
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let name = c["name"].as_str()?;
            let name = match name.strip_suffix(" (MCP)") {
                Some(mcp) => format!("mcp:{mcp}"),
                None => name.to_string(),
            };
            if UNSUPPORTED_COMMANDS.contains(&name.as_str()) {
                return None;
            }
            let hint = match &c["argumentHint"] {
                Value::String(h) if !h.is_empty() => Some(h.clone()),
                Value::Array(parts) => Some(
                    parts
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                _ => None,
            };
            Some(json!({
                "name": name,
                "description": c["description"].as_str().unwrap_or(""),
                "input": hint.map(|hint| json!({ "hint": hint })),
            }))
        })
        .collect()
}

/// The text of a prompt's content blocks (text, and links to resources).
fn prompt_text(blocks: &Value) -> String {
    blocks
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| match b["type"].as_str() {
            Some("text") => b["text"].as_str().map(str::to_string),
            Some("resource_link") => b["uri"].as_str().map(|u| format!("[@{u}]")),
            Some("resource") => b["resource"]["text"].as_str().map(str::to_string),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A prompt as Claude Code's user message content: its images (ACP `image`
/// blocks with inline data), then its text as one block, when it has any.
fn prompt_content(blocks: &Value) -> Vec<Value> {
    let mut content: Vec<Value> = blocks
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "image")
        .filter_map(|b| {
            let data = b["data"].as_str().filter(|d| !d.is_empty())?;
            let media_type = b["mimeType"].as_str().unwrap_or("image/png");
            Some(json!({
                "type": "image",
                "source": { "type": "base64", "media_type": media_type, "data": data },
            }))
        })
        .collect();
    let text = prompt_text(blocks);
    if !text.is_empty() || content.is_empty() {
        content.push(json!({ "type": "text", "text": text }));
    }
    content
}

/// Our id for the hook that sees a plain chat's Reads.
const READ_HOOK: &str = "orc-read";
/// ... and for the one that adds a prompt's note.
const PROMPT_HOOK: &str = "orc-prompt";
/// The hook that judges a bot's file tools.
const FILE_HOOK: &str = "orc-file";
/// ... and the one that has its plugins' tools ask.
const PLUGIN_HOOK: &str = "orc-plugin";
/// The PreToolUse hook callback for a bot's web pages.
const WEB_HOOK: &str = "orc-web";
const PLUGIN_DENIED: &str = "The user said no to this. Don't try it again in another way; go on without it, and say it was not done.";
const FILE_REFUSED: &str = "Files can only be used in this bot's own folder (the working directory); files the user attached can be read too.";
const BOT_REFUSED: &str = "Bots are not allowed to use this.";
const READ_REFUSED: &str = "Only files the user attached to this chat can be read.";

/// Whether `path` is a file in `dir`, also once links are followed. The names
/// are compared first, so a path elsewhere (a network share, say) is not even
/// looked up.
fn is_inside(path: &Path, dir: &Path) -> bool {
    path.starts_with(dir)
        && !path.components().any(|c| c == Component::ParentDir)
        && match (path.canonicalize(), dir.canonicalize()) {
            (Ok(path), Ok(dir)) => path.starts_with(dir),
            _ => false,
        }
}

// ── The agent ───────────────────────────────────────────────────────────────

struct Agent {
    conn: Arc<Conn>,
    config: Config,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
}

impl Agent {
    fn session(&self, params: &Value) -> Result<Arc<Session>, RpcError> {
        let id = params["sessionId"].as_str().unwrap_or("");
        self.sessions
            .lock()
            .expect("sessions lock")
            .get(id)
            .cloned()
            .ok_or_else(|| RpcError::new(RESOURCE_NOT_FOUND, format!("Session not found: {id}")))
    }

    /// A session whose Claude Code is running.
    fn live_session(&self, params: &Value) -> Result<Arc<Session>, RpcError> {
        self.session(params)
            .ok()
            .filter(|s| s.running().is_some())
            .ok_or_else(|| RpcError::new(INVALID_PARAMS, "Live Claude session unavailable."))
    }

    fn cwd(params: &Value) -> Result<PathBuf, RpcError> {
        let cwd = params["cwd"].as_str().unwrap_or("");
        if cwd.is_empty() || !Path::new(cwd).is_absolute() {
            return Err(RpcError::new(
                INVALID_PARAMS,
                "cwd must be an absolute path",
            ));
        }
        if !Path::new(cwd).is_dir() {
            return Err(RpcError::new(
                INVALID_PARAMS,
                format!("{cwd} is not a folder"),
            ));
        }
        Ok(PathBuf::from(cwd))
    }

    async fn open(&self, params: &Value, start: Start) -> Result<Arc<Session>, RpcError> {
        let cwd = Self::cwd(params)?;
        let id = start.session_id().to_string();
        let session = Session::new(
            id.clone(),
            cwd,
            self.config.executable()?,
            &params["_meta"],
            cli::McpServer::from_params(params),
            self.conn.clone(),
        );
        if session.guard_pages && matches!(start, Start::Resume(_)) {
            session.recall_searches().await;
        }
        session.start(start).await?;
        let earlier = self
            .sessions
            .lock()
            .expect("sessions lock")
            .insert(id, session.clone());
        if let Some(earlier) = earlier {
            earlier.close().await;
        }
        Ok(session)
    }

    async fn handle(&self, method: &str, params: Value) -> Answer {
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "agentCapabilities": {
                    "loadSession": true,
                    "promptCapabilities": { "image": true, "embeddedContext": true },
                    "mcpCapabilities": { "http": false, "sse": false },
                    "sessionCapabilities": { "resume": {} },
                },
                "agentInfo": {
                    "name": "orcd-claude",
                    "title": "Claude Code",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "authMethods": [],
            })),
            "session/new" => {
                let id = uuid::Uuid::new_v4().to_string();
                let session = self.open(&params, Start::New(id.clone())).await?;
                Ok(json!({ "sessionId": id, "configOptions": session.config_options() }))
            }
            "session/resume" => {
                let id = params["sessionId"].as_str().unwrap_or("").to_string();
                if id.is_empty() {
                    return Err(RpcError::new(INVALID_PARAMS, "sessionId is required"));
                }
                let session = match self.session(&params) {
                    Ok(session) => session,
                    Err(_) => self.open(&params, Start::Resume(id)).await?,
                };
                Ok(json!({ "configOptions": session.config_options() }))
            }
            "session/load" => {
                let id = params["sessionId"].as_str().unwrap_or("").to_string();
                if id.is_empty() {
                    return Err(RpcError::new(INVALID_PARAMS, "sessionId is required"));
                }
                let session = match self.session(&params) {
                    Ok(session) => session,
                    Err(_) => self.open(&params, Start::Resume(id)).await?,
                };
                // The history comes before the answer.
                session.replay().await;
                Ok(json!({ "configOptions": session.config_options() }))
            }
            "session/set_config_option" => {
                let session = self.session(&params)?;
                let id = params["configId"].as_str().unwrap_or("");
                session.set_option(id, &params["value"]).await
            }
            "session/prompt" => {
                let session = self.session(&params)?;
                let context = params["_meta"]["orc"]["context"]
                    .as_str()
                    .map(str::to_string);
                session
                    .prompt(prompt_content(&params["prompt"]), context)
                    .await
            }
            "_ao/session/background_tasks" => {
                let session = self.live_session(&params)?;
                let snapshot = session.state().background.snapshot();
                // Until the first snapshot, no events does not prove there are none.
                snapshot.ok_or_else(|| {
                    RpcError::new(METHOD_NOT_FOUND, "Background task snapshot unavailable.")
                })
            }
            "_ao/session/background_task_output" => {
                let session = self.live_session(&params)?;
                let task = params["taskId"].as_str().unwrap_or("");
                // Only a file Claude Code named for this session's tasks.
                let path = session
                    .state()
                    .background
                    .output_file(task)
                    .ok_or_else(|| {
                        RpcError::new(INVALID_PARAMS, "This background task has no output file.")
                    })?;
                let max = params["maxBytes"]
                    .as_u64()
                    .unwrap_or(65_536)
                    .clamp(1_024, 1_048_576);
                tokio::task::spawn_blocking(move || background::read_output(&path, max))
                    .await
                    .ok()
                    .flatten()
                    .ok_or_else(|| {
                        RpcError::new(
                            INVALID_PARAMS,
                            "This background task's output file is gone.",
                        )
                    })
            }
            "_ao/session/stop_background_task" => {
                let session = self.live_session(&params)?;
                session
                    .stop_background_task(params["taskId"].as_str().unwrap_or(""))
                    .await
            }
            "_ao/session/can_hibernate" => {
                let session = self.live_session(&params)?;
                let state = session.state();
                let idle = state.turn.is_none()
                    && state.claude_state.as_deref().is_none_or(|s| s == "idle");
                Ok(json!({ "canHibernate": state.background.can_hibernate(idle) }))
            }
            other => Err(RpcError::new(
                METHOD_NOT_FOUND,
                format!("Method not found: {other}"),
            )),
        }
    }

    fn notification(&self, method: &str, params: &Value) {
        if method == "session/cancel"
            && let Ok(session) = self.session(params)
        {
            session.cancel();
        }
    }

    async fn close_all(&self) {
        let sessions: Vec<_> = self
            .sessions
            .lock()
            .expect("sessions lock")
            .drain()
            .map(|(_, s)| s)
            .collect();
        for session in sessions {
            session.close().await;
        }
    }
}

/// Serves ACP over `reader` (the client's requests) and `writer` until the
/// client closes its end; then ends every Claude Code it started.
pub async fn run<R, W>(reader: R, writer: W, config: Config) -> std::io::Result<()>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let (out, mut outgoing) = mpsc::unbounded_channel::<Value>();
    let written = tokio::spawn(async move {
        let mut writer = writer;
        while let Some(message) = outgoing.recv().await {
            let mut line = serde_json::to_vec(&message).expect("json");
            line.push(b'\n');
            if writer.write_all(&line).await.is_err() || writer.flush().await.is_err() {
                break;
            }
        }
    });
    let agent = Arc::new(Agent {
        conn: Arc::new(Conn {
            out,
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(0),
        }),
        config,
        sessions: Mutex::new(HashMap::new()),
    });

    let mut lines = BufReader::new(reader).lines();
    while let Some(line) = lines.next_line().await? {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            tracing::debug!(line, "ignoring a line that is not JSON");
            continue;
        };
        let method = message["method"].as_str().map(str::to_string);
        let id = message.get("id").cloned().filter(|id| !id.is_null());
        match (method, id) {
            (Some(method), Some(id)) => {
                let agent = agent.clone();
                tokio::spawn(async move {
                    let params = message["params"].clone();
                    let answer = agent.handle(&method, params.clone()).await;
                    // A session's commands follow the answer that opened it.
                    let opened = match (&answer, method.as_str()) {
                        (Ok(result), "session/new") => {
                            result["sessionId"].as_str().map(str::to_string)
                        }
                        (Ok(_), "session/resume" | "session/load") => {
                            params["sessionId"].as_str().map(str::to_string)
                        }
                        _ => None,
                    };
                    agent.conn.reply(id, answer);
                    if let Some(opened) = opened
                        && let Ok(session) = agent.session(&json!({ "sessionId": opened }))
                    {
                        session.send_commands();
                    }
                });
            }
            (Some(method), None) => agent.notification(&method, &message["params"]),
            (None, Some(id)) => {
                let answer = match message.get("error") {
                    Some(e) => Err(RpcError::new(
                        e["code"].as_i64().unwrap_or(0),
                        e["message"].as_str().unwrap_or("error"),
                    )),
                    None => Ok(message["result"].clone()),
                };
                if let Some(id) = id.as_i64() {
                    agent.conn.resolve(id, answer);
                }
            }
            (None, None) => {}
        }
    }
    agent.close_all().await;
    drop(agent);
    let _ = tokio::time::timeout(Duration::from_secs(1), written).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_end_turns_like_the_adapter() {
        let ok = json!({ "subtype": "success", "is_error": false, "result": "hi", "usage": { "output_tokens": 3 } });
        let (answer, extra) = turn_outcome(&ok, false, true);
        assert_eq!(answer.unwrap()["stopReason"], "end_turn");
        assert!(extra.is_empty());

        let (answer, _) = turn_outcome(&ok, true, true);
        assert_eq!(answer.unwrap()["stopReason"], "cancelled");

        let silent = json!({ "subtype": "success", "is_error": false, "result": "Total cost: $0", "usage": { "output_tokens": 0 } });
        let (_, extra) = turn_outcome(&silent, false, false);
        assert_eq!(
            extra,
            vec![text_chunk("agent_message_chunk", "Total cost: $0")]
        );

        let login = json!({ "subtype": "success", "is_error": true, "result": "Not logged in · Please run /login" });
        assert_eq!(
            turn_outcome(&login, false, false).0.unwrap_err().code,
            AUTH_REQUIRED
        );

        let failed =
            json!({ "subtype": "error_during_execution", "is_error": true, "errors": ["boom"] });
        assert_eq!(
            turn_outcome(&failed, false, false).0.unwrap_err().message,
            "boom"
        );

        let long = json!({ "subtype": "success", "is_error": false, "stop_reason": "max_tokens", "result": "" });
        assert_eq!(
            turn_outcome(&long, false, true).0.unwrap()["stopReason"],
            "max_tokens"
        );

        let turns = json!({ "subtype": "error_max_turns", "is_error": false });
        assert_eq!(
            turn_outcome(&turns, false, true).0.unwrap()["stopReason"],
            "max_turn_requests"
        );
    }

    #[test]
    fn commands_follow_the_adapter() {
        let commands = available_commands(&json!([
            { "name": "compact", "description": "Compact", "argumentHint": "<instructions>" },
            { "name": "cost", "description": "Cost" },
            { "name": "fetch (MCP)", "description": "", "argumentHint": ["url", "depth"] },
        ]));
        assert_eq!(
            commands,
            json!([
                { "name": "compact", "description": "Compact", "input": { "hint": "<instructions>" } },
                { "name": "mcp:fetch", "description": "", "input": { "hint": "url depth" } },
            ])
        );
    }

    #[test]
    fn prompts_keep_their_text() {
        let blocks = json!([
            { "type": "text", "text": "Look at" },
            { "type": "resource_link", "uri": "file:///a.rs", "name": "a.rs" },
            { "type": "image", "data": "..." },
        ]);
        assert_eq!(prompt_text(&blocks), "Look at\n[@file:///a.rs]");
    }

    #[test]
    fn prompts_carry_their_images_first() {
        let blocks = json!([
            { "type": "text", "text": "What is this?" },
            { "type": "image", "mimeType": "image/jpeg", "data": "/9j/" },
            { "type": "image", "uri": "file:///no-data.png" },
        ]);
        assert_eq!(
            prompt_content(&blocks),
            vec![
                json!({ "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": "/9j/" } }),
                json!({ "type": "text", "text": "What is this?" }),
            ]
        );
        let alone = json!([{ "type": "image", "mimeType": "image/png", "data": "iVBORw0=" }]);
        assert_eq!(
            prompt_content(&alone).len(),
            1,
            "no empty text beside an image"
        );
        assert_eq!(
            prompt_content(&json!([])),
            vec![json!({ "type": "text", "text": "" })]
        );
    }
}
