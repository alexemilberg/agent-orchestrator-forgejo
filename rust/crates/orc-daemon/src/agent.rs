//! Which agents chats can run, and how to start each over ACP.
//!
//! Claude Code ([`Harness::ClaudeCode`]):
//!
//! 1. `acp_command` (env `ORC_CLAUDE_ACP_COMMAND`): run this program as the
//!    ACP agent, as is. Tests and demos point it at `fake-acp-agent`.
//! 2. Otherwise our own driver, `orcd claude-acp` (the `orc-claude` crate):
//!    the running `orcd` (or `orcd_executable`) speaks ACP to the daemon and
//!    drives Claude Code's headless protocol.
//!
//! The driver drives the user's own Claude Code (`CLAUDE_CODE_EXECUTABLE`):
//! `claude_executable` (env `ORC_CLAUDE_EXECUTABLE`), else `claude` on
//! `PATH`, else `~/.local/bin/claude`. Its login is the user's; the daemon
//! stores none.
//!
//! The others speak ACP themselves; the daemon runs the user's own binary
//! (its `ORC_*_EXECUTABLE`, else on `PATH`, else where its installer puts
//! it) and never downloads or substitutes one:
//!
//! - OpenCode ([`Harness::OpenCode`]): `opencode acp`. Its session modes are
//!   its agents, so the launch adds one agent per approval mode to
//!   `OPENCODE_CONFIG_CONTENT` (merged over the user's own value), as the Go
//!   driver did: choosing a mode is then an ordinary `set_config_option`.
//!   Only `orc-bypass` carries a permission rule; accept-edits and auto are the
//!   daemon answering requests (see `chat`), so the user's denies still hold.
//! - Cursor ([`Harness::Cursor`]): `cursor-agent [--auto-review|--force] acp`.
//! - Grok ([`Harness::Grok`]): `grok agent [--always-approve] stdio`, with
//!   `_meta.autoMode` on the session in auto mode ([`session_meta`]).
//!
//! The flags follow the chat's permission mode ([`settings::launch`]), so a
//! change between those modes restarts the agent.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use orc_acp::LaunchSpec;
use serde_json::{Map, Value, json};

use crate::settings::{self, Launch};

/// Claude Code's harness id.
pub const HARNESS_CLAUDE_CODE: &str = "claude-code";
/// OpenCode's harness id.
pub const HARNESS_OPENCODE: &str = "opencode";
/// Cursor's harness id.
pub const HARNESS_CURSOR: &str = "cursor";
/// Grok Build's harness id.
pub const HARNESS_GROK: &str = "grok";

/// An agent a chat can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Harness {
    ClaudeCode,
    OpenCode,
    Cursor,
    Grok,
}

impl Harness {
    /// Every supported harness, in the order pickers list them.
    pub const ALL: [Harness; 4] = [
        Harness::ClaudeCode,
        Harness::OpenCode,
        Harness::Cursor,
        Harness::Grok,
    ];

    /// The harness id the API and the store use.
    pub fn id(self) -> &'static str {
        match self {
            Harness::ClaudeCode => HARNESS_CLAUDE_CODE,
            Harness::OpenCode => HARNESS_OPENCODE,
            Harness::Cursor => HARNESS_CURSOR,
            Harness::Grok => HARNESS_GROK,
        }
    }

    /// The harness for an API id (`None`: not supported).
    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|h| h.id() == id)
    }

    /// A stored chat's harness. Rows from before harnesses were recorded
    /// say `claude-code` or nothing.
    pub fn of_record(id: &str) -> Self {
        Self::parse(id).unwrap_or(Harness::ClaudeCode)
    }

    /// Lists the supported ids for an error message.
    pub fn supported() -> String {
        Self::ALL.map(Harness::id).join(", ")
    }
}

/// OpenCode agents injected per approval mode: (agent, description, bypass).
pub const OPENCODE_MODE_AGENTS: &[(&str, &str, bool)] = &[
    ("orc-default", "Asks before edits and commands", false),
    ("orc-accept-edits", "File edits apply without asking", false),
    ("orc-auto", "Approves whatever is not denied", false),
    ("orc-bypass", "Never asks before acting", true),
];

#[derive(Debug, Clone, Default)]
pub struct AgentSettings {
    pub acp_command: Option<PathBuf>,
    pub claude_executable: Option<PathBuf>,
    /// The Claude Code config folder usage limits are read from (as
    /// `CLAUDE_CONFIG_DIR`). `None`: Claude Code's own choice, `~/.claude`
    /// unless `CLAUDE_CONFIG_DIR` is set. Chats do not use it.
    pub claude_config_dir: Option<PathBuf>,
    /// The `orcd` binary that serves `claude-acp` (the running one when unset).
    pub orcd_executable: Option<PathBuf>,
    /// The user's OpenCode (env `ORC_OPENCODE_EXECUTABLE`).
    pub opencode_executable: Option<PathBuf>,
    /// The user's Cursor Agent (env `ORC_CURSOR_EXECUTABLE`).
    pub cursor_executable: Option<PathBuf>,
    /// The user's Grok Build (env `ORC_GROK_EXECUTABLE`).
    pub grok_executable: Option<PathBuf>,
    /// More environment for the agent (tests give it its own `CLAUDE_CONFIG_DIR`).
    pub env: Vec<(String, String)>,
}

impl AgentSettings {
    /// Reads `ORC_CLAUDE_ACP_COMMAND`, `ORC_CLAUDE_EXECUTABLE`,
    /// `ORC_OPENCODE_EXECUTABLE`, `ORC_CURSOR_EXECUTABLE` and
    /// `ORC_GROK_EXECUTABLE`.
    pub fn from_env() -> Self {
        let path = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Self {
            acp_command: path("ORC_CLAUDE_ACP_COMMAND"),
            claude_executable: path("ORC_CLAUDE_EXECUTABLE"),
            claude_config_dir: None,
            orcd_executable: None,
            opencode_executable: path("ORC_OPENCODE_EXECUTABLE"),
            cursor_executable: path("ORC_CURSOR_EXECUTABLE"),
            grok_executable: path("ORC_GROK_EXECUTABLE"),
            env: Vec::new(),
        }
    }

    /// The launch for a `harness` chat in `cwd` with the chat's permission
    /// `mode`, or why there is none.
    pub fn launch(&self, harness: Harness, cwd: &Path, mode: &str) -> Result<LaunchSpec, String> {
        let launch = settings::launch(harness, mode);
        match harness {
            Harness::ClaudeCode => self.claude_launch(cwd),
            Harness::OpenCode => self.opencode_launch(cwd),
            Harness::Cursor => {
                let mut args = match launch {
                    Launch::Plain => vec![],
                    Launch::Auto => vec!["--auto-review"],
                    Launch::Bypass => vec!["--force"],
                };
                args.push("acp");
                self.native_launch(self.cursor_executable()?, &args, cwd)
            }
            Harness::Grok => {
                let mut args = vec!["agent"];
                if launch == Launch::Bypass {
                    args.push("--always-approve");
                }
                args.push("stdio");
                self.native_launch(self.grok_executable()?, &args, cwd)
            }
        }
    }

    /// `program args` in `cwd` with the agent's extra environment.
    fn native_launch(
        &self,
        program: PathBuf,
        args: &[&str],
        cwd: &Path,
    ) -> Result<LaunchSpec, String> {
        Ok(LaunchSpec {
            program,
            args: args.iter().map(OsString::from).collect(),
            env: self.env.clone(),
            cwd: cwd.to_path_buf(),
        })
    }

    /// The user's own Cursor Agent: `cursor_executable`, else `cursor-agent`
    /// on `PATH`, else where its installer puts it.
    pub fn cursor_executable(&self) -> Result<PathBuf, String> {
        let installed = std::env::home_dir().map(|home| {
            if cfg!(windows) {
                home.join("AppData")
                    .join("Local")
                    .join("cursor-agent")
                    .join("cursor-agent.cmd")
            } else {
                home.join(".local").join("bin").join("cursor-agent")
            }
        });
        user_binary(
            self.cursor_executable.as_ref(),
            "cursor-agent",
            installed,
            "Cursor Agent is not installed. Install it and run `cursor-agent login`, or set ORC_CURSOR_EXECUTABLE.",
        )
    }

    /// The user's own Grok Build: `grok_executable`, else `grok` on `PATH`,
    /// else `~/.grok/bin/grok`.
    pub fn grok_executable(&self) -> Result<PathBuf, String> {
        let name = if cfg!(windows) { "grok.exe" } else { "grok" };
        user_binary(
            self.grok_executable.as_ref(),
            "grok",
            std::env::home_dir().map(|home| home.join(".grok").join("bin").join(name)),
            "Grok Build is not installed. Install it and sign in, or set ORC_GROK_EXECUTABLE.",
        )
    }
}

/// Extensions a `harness` agent reads on `session/new`, `session/load` and
/// `session/resume` in the chat's `mode`: Grok's auto mode (its own command
/// review) is `_meta.autoMode`. Our Claude Code driver lets the agent into
/// `files`, the folder of the chat's attached files, without asking.
pub fn session_meta(harness: Harness, mode: &str, files: &Path) -> Option<Value> {
    if harness == Harness::ClaudeCode {
        return Some(json!({ "orc": { "filesDir": files } }));
    }
    (harness == Harness::Grok && settings::launch(harness, mode) == Launch::Auto)
        .then(|| json!({ "autoMode": true }))
}

/// Whether plain chats (no project, no coding tools) can run on `harness`.
/// Only our own Claude Code driver can take its coding tools away; the others
/// would still edit files and run commands.
pub fn supports_chat(harness: Harness) -> bool {
    harness == Harness::ClaudeCode
}

/// What a plain chat's agent is told on `session/new`, `session/load` and
/// `session/resume`: `_meta.orc.profile = "chat"` makes our Claude Code
/// driver start Claude Code with web search, web fetch and reading attached
/// files (`files`) as its only tools and a chat system prompt (see
/// `orc_claude::cli::Profile`).
pub fn chat_session_meta(harness: Harness, files: &Path) -> Option<Value> {
    supports_chat(harness).then(|| json!({ "orc": { "profile": "chat", "filesDir": files } }))
}

/// The same for a bot (`profile` is `bot`) or its background task
/// (`botTask`): the web, and files in its own folder. `instructions` say who
/// it is and how it should work; `reading` are the plugins' tools it may use
/// without asking the user. With `guard_pages` it asks about web pages: it has
/// or had plugins, and what it read through them could be in an address.
pub fn bot_session_meta(
    harness: Harness,
    profile: &str,
    files: &Path,
    instructions: &str,
    reading: &[String],
    guard_pages: bool,
) -> Option<Value> {
    supports_chat(harness).then(|| {
        json!({ "orc": {
            "profile": profile,
            "filesDir": files,
            "instructions": instructions,
            "allowedTools": reading,
            "guardPages": guard_pages,
        } })
    })
}

/// `explicit`, else `name` on `PATH`, else `installed` if it exists.
fn user_binary(
    explicit: Option<&PathBuf>,
    name: &str,
    installed: Option<PathBuf>,
    missing: &str,
) -> Result<PathBuf, String> {
    explicit
        .cloned()
        .or_else(|| find_on_path(name))
        .or_else(|| installed.filter(|p| p.is_file()))
        .ok_or_else(|| missing.to_string())
}

impl AgentSettings {
    /// The launch for a Claude Code session in `cwd`, or why there is none.
    pub fn claude_launch(&self, cwd: &Path) -> Result<LaunchSpec, String> {
        if let Some(command) = &self.acp_command {
            return Ok(LaunchSpec {
                program: command.clone(),
                args: Vec::new(),
                env: self.env.clone(),
                cwd: cwd.to_path_buf(),
            });
        }
        Ok(LaunchSpec {
            program: self.orcd()?,
            args: vec![OsString::from("claude-acp")],
            env: [self.claude_env()?, self.env.clone()].concat(),
            cwd: cwd.to_path_buf(),
        })
    }
}

impl AgentSettings {
    /// The `orcd` binary: `orcd_executable`, else the running one.
    pub fn orcd(&self) -> Result<PathBuf, String> {
        match &self.orcd_executable {
            Some(path) => Ok(path.clone()),
            None => {
                std::env::current_exe().map_err(|e| format!("Could not find the orcd binary: {e}"))
            }
        }
    }

    /// The environment the driver needs: the user's Claude Code
    /// (`CLAUDE_CODE_EXECUTABLE`) and the Go driver's defaults.
    fn claude_env(&self) -> Result<Vec<(String, String)>, String> {
        let claude = self.claude_executable()?;

        let mut env = vec![(
            "CLAUDE_CODE_EXECUTABLE".to_string(),
            claude.to_string_lossy().into_owned(),
        )];
        // Same defaults as the Go driver; a value the user set wins.
        for (key, value) in [
            // Claude Code hides its to-do tools from SDK sessions unless asked.
            ("CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"),
            ("CLAUDE_CODE_ENTRYPOINT", "orc"),
            ("CLAUDE_CODE_ARTIFACT", "0"),
        ] {
            if std::env::var_os(key).is_none() {
                env.push((key.to_string(), value.to_string()));
            }
        }
        Ok(env)
    }

    /// The user's own Claude Code: `claude_executable`, else `claude` on
    /// `PATH`, else `~/.local/bin/claude`.
    pub fn claude_executable(&self) -> Result<PathBuf, String> {
        self.claude_executable
            .clone()
            .or_else(|| find_on_path("claude"))
            .or_else(|| {
                let home = std::env::home_dir()?;
                let name = if cfg!(windows) { "claude.exe" } else { "claude" };
                Some(home.join(".local").join("bin").join(name)).filter(|p| p.is_file())
            })
            .ok_or_else(|| {
                "Claude Code is not installed. Install it and sign in, or set ORC_CLAUDE_EXECUTABLE."
                    .to_string()
            })
    }

    /// `opencode acp` with the approval-mode agents in its inline config.
    fn opencode_launch(&self, cwd: &Path) -> Result<LaunchSpec, String> {
        const KEY: &str = "OPENCODE_CONFIG_CONTENT";
        let program = self.opencode_executable()?;
        // The user's own inline config (ours, else the daemon's environment) is kept.
        let existing = self
            .env
            .iter()
            .rev()
            .find(|(k, _)| k == KEY)
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var(KEY).ok());
        let content = opencode_config_content(existing.as_deref())?;
        let mut env: Vec<(String, String)> =
            self.env.iter().filter(|(k, _)| k != KEY).cloned().collect();
        env.push((KEY.to_string(), content));
        Ok(LaunchSpec {
            program,
            args: vec![OsString::from("acp")],
            env,
            cwd: cwd.to_path_buf(),
        })
    }

    /// The user's own OpenCode: `opencode_executable`, else `opencode` on
    /// `PATH`, else the install script's `~/.opencode/bin/opencode`.
    pub fn opencode_executable(&self) -> Result<PathBuf, String> {
        self.opencode_executable
            .clone()
            .or_else(|| find_on_path("opencode"))
            .or_else(|| {
                let home = std::env::home_dir()?;
                let name = if cfg!(windows) {
                    "opencode.exe"
                } else {
                    "opencode"
                };
                Some(home.join(".opencode").join("bin").join(name)).filter(|p| p.is_file())
            })
            .ok_or_else(|| {
                "OpenCode is not installed. Install it and sign in, or set ORC_OPENCODE_EXECUTABLE."
                    .to_string()
            })
    }
}

/// OpenCode's inline config with one primary agent per approval mode added
/// to `existing` (the user's `OPENCODE_CONFIG_CONTENT`), starting on
/// `orc-default`. The chat's own mode is applied once the session is open.
pub fn opencode_config_content(existing: Option<&str>) -> Result<String, String> {
    let mut config = match existing.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(map)) => map,
            _ => return Err("OPENCODE_CONFIG_CONTENT is not a JSON object.".to_string()),
        },
        None => Map::new(),
    };
    config
        .entry("$schema")
        .or_insert_with(|| json!("https://opencode.ai/config.json"));
    let agents = config
        .entry("agent")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "OPENCODE_CONFIG_CONTENT's agent must be an object.".to_string())?;
    for (name, description, bypass) in OPENCODE_MODE_AGENTS {
        let mut agent = json!({ "mode": "primary", "description": description });
        if *bypass {
            // Agent rules outrank every config layer: a true bypass.
            agent["permission"] = json!("allow");
        }
        agents.insert(name.to_string(), agent);
    }
    config.insert("default_agent".into(), json!(OPENCODE_MODE_AGENTS[0].0));
    Ok(Value::Object(config).to_string())
}

/// The first `name` on `PATH` (with `PATHEXT` extensions on Windows).
pub(crate) fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let extensions: Vec<String> = if cfg!(windows) {
        vec![".exe".into(), ".cmd".into(), ".bat".into()]
    } else {
        vec![String::new()]
    };
    std::env::split_paths(&path).find_map(|dir| {
        extensions
            .iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|candidate| candidate.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_command_is_used_as_is() {
        let settings = AgentSettings {
            acp_command: Some(PathBuf::from("/bin/fake")),
            ..Default::default()
        };
        let spec = settings.claude_launch(Path::new("/repo")).unwrap();
        assert_eq!(spec.program, PathBuf::from("/bin/fake"));
        assert!(spec.args.is_empty());
        assert_eq!(spec.cwd, PathBuf::from("/repo"));
    }

    #[test]
    fn chats_run_orcd_claude_acp() {
        let dir = tempfile::tempdir().unwrap();
        let claude = dir.path().join("claude");
        std::fs::write(&claude, "").unwrap();
        let settings = AgentSettings {
            orcd_executable: Some(PathBuf::from("/bin/orcd")),
            claude_executable: Some(claude.clone()),
            ..Default::default()
        };
        let spec = settings.claude_launch(Path::new("/repo")).unwrap();
        assert_eq!(spec.program, PathBuf::from("/bin/orcd"));
        assert_eq!(spec.args, vec![OsString::from("claude-acp")]);
        let env: std::collections::HashMap<_, _> = spec.env.into_iter().collect();
        assert_eq!(env["CLAUDE_CODE_EXECUTABLE"], claude.to_string_lossy());
    }

    #[test]
    fn harness_ids() {
        assert_eq!(Harness::parse("opencode"), Some(Harness::OpenCode));
        assert_eq!(Harness::parse("codex"), None);
        assert_eq!(Harness::of_record(""), Harness::ClaudeCode);
        assert_eq!(Harness::supported(), "claude-code, opencode, cursor, grok");
    }

    #[test]
    fn opencode_runs_its_own_acp_with_mode_agents() {
        let settings = AgentSettings {
            opencode_executable: Some(PathBuf::from("/bin/opencode")),
            env: vec![(
                "OPENCODE_CONFIG_CONTENT".into(),
                r#"{"model":"anthropic/claude-sonnet","agent":{"mine":{"mode":"subagent"}}}"#
                    .into(),
            )],
            ..Default::default()
        };
        let spec = settings
            .launch(Harness::OpenCode, Path::new("/repo"), "orc-default")
            .unwrap();
        assert_eq!(spec.program, PathBuf::from("/bin/opencode"));
        assert_eq!(spec.args, vec![OsString::from("acp")]);
        let content: Vec<_> = spec
            .env
            .iter()
            .filter(|(k, _)| k == "OPENCODE_CONFIG_CONTENT")
            .collect();
        assert_eq!(content.len(), 1, "one merged value");
        let config: Value = serde_json::from_str(&content[0].1).unwrap();
        assert_eq!(config["model"], "anthropic/claude-sonnet");
        assert_eq!(config["agent"]["mine"]["mode"], "subagent");
        assert_eq!(config["agent"]["orc-accept-edits"]["mode"], "primary");
        assert_eq!(config["agent"]["orc-bypass"]["permission"], "allow");
        assert!(config["agent"]["orc-auto"].get("permission").is_none());
        assert_eq!(config["default_agent"], "orc-default");
    }

    #[test]
    fn bad_opencode_config_is_reported() {
        assert!(opencode_config_content(Some("[1]")).is_err());
        assert!(opencode_config_content(Some(r#"{"agent":3}"#)).is_err());
        assert!(opencode_config_content(Some("  ")).is_ok());
    }

    #[test]
    fn cursor_and_grok_flags_follow_the_mode() {
        let settings = AgentSettings {
            cursor_executable: Some(PathBuf::from("/bin/cursor-agent")),
            grok_executable: Some(PathBuf::from("/bin/grok")),
            ..Default::default()
        };
        let args = |harness, mode| -> Vec<String> {
            settings
                .launch(harness, Path::new("/repo"), mode)
                .unwrap()
                .args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let cursor = Harness::Cursor;
        assert_eq!(args(cursor, "default"), ["acp"]);
        assert_eq!(args(cursor, "accept-edits"), ["acp"]);
        assert_eq!(args(cursor, "plan"), ["acp"]);
        assert_eq!(args(cursor, "auto"), ["--auto-review", "acp"]);
        assert_eq!(args(cursor, "bypass-permissions"), ["--force", "acp"]);
        let grok = Harness::Grok;
        assert_eq!(args(grok, "default"), ["agent", "stdio"]);
        assert_eq!(args(grok, "auto"), ["agent", "stdio"]);
        assert_eq!(
            args(grok, "bypass-permissions"),
            ["agent", "--always-approve", "stdio"]
        );
        assert_eq!(
            session_meta(grok, "auto", Path::new("f")),
            Some(json!({ "autoMode": true }))
        );
        assert_eq!(session_meta(grok, "default", Path::new("f")), None);
        assert_eq!(session_meta(cursor, "auto", Path::new("f")), None);
    }
}
