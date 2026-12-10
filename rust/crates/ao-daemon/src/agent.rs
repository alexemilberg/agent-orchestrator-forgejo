//! Which agents chats can run, and how to start each over ACP.
//!
//! Claude Code ([`Harness::ClaudeCode`]):
//!
//! 1. `acp_command` (env `AORS_CLAUDE_ACP_COMMAND`): run this program as the
//!    ACP agent, as is. Tests and demos point it at `fake-acp-agent`.
//! 2. Otherwise our own driver, `aors claude-acp` (the `ao-claude` crate):
//!    the running `aors` (or `aors_executable`) speaks ACP to the daemon and
//!    drives Claude Code's headless protocol.
//!
//! The driver drives the user's own Claude Code (`CLAUDE_CODE_EXECUTABLE`):
//! `claude_executable` (env `AORS_CLAUDE_EXECUTABLE`), else `claude` on
//! `PATH`, else `~/.local/bin/claude`. Its login is the user's; the daemon
//! stores none.
//!
//! OpenCode ([`Harness::OpenCode`]) speaks ACP itself: `opencode acp`, the
//! user's own binary (`opencode_executable`, env `AORS_OPENCODE_EXECUTABLE`,
//! else `opencode` on `PATH`, else `~/.opencode/bin/opencode`). Its session
//! modes are its agents, so the launch adds one agent per approval mode to
//! `OPENCODE_CONFIG_CONTENT` (merged over the user's own value), as the Go
//! driver did: choosing a mode is then an ordinary `set_config_option`.
//! Only `ao-bypass` carries a permission rule; accept-edits and auto are the
//! daemon answering requests (see `chat`), so the user's denies still hold.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ao_acp::LaunchSpec;
use serde_json::{Map, Value, json};

/// Claude Code's harness id.
pub const HARNESS_CLAUDE_CODE: &str = "claude-code";
/// OpenCode's harness id.
pub const HARNESS_OPENCODE: &str = "opencode";

/// An agent a chat can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Harness {
    ClaudeCode,
    OpenCode,
}

impl Harness {
    /// Every supported harness, in the order pickers list them.
    pub const ALL: [Harness; 2] = [Harness::ClaudeCode, Harness::OpenCode];

    /// The harness id the API and the store use.
    pub fn id(self) -> &'static str {
        match self {
            Harness::ClaudeCode => HARNESS_CLAUDE_CODE,
            Harness::OpenCode => HARNESS_OPENCODE,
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
    ("ao-default", "Asks before edits and commands", false),
    ("ao-accept-edits", "File edits apply without asking", false),
    ("ao-auto", "Approves whatever is not denied", false),
    ("ao-bypass", "Never asks before acting", true),
];

#[derive(Debug, Clone, Default)]
pub struct AgentSettings {
    pub acp_command: Option<PathBuf>,
    pub claude_executable: Option<PathBuf>,
    /// The Claude Code config folder usage limits are read from (as
    /// `CLAUDE_CONFIG_DIR`). `None`: Claude Code's own choice, `~/.claude`
    /// unless `CLAUDE_CONFIG_DIR` is set. Chats do not use it.
    pub claude_config_dir: Option<PathBuf>,
    /// The `aors` binary that serves `claude-acp` (the running one when unset).
    pub aors_executable: Option<PathBuf>,
    /// The user's OpenCode (env `AORS_OPENCODE_EXECUTABLE`).
    pub opencode_executable: Option<PathBuf>,
    /// More environment for the agent (tests give it its own `CLAUDE_CONFIG_DIR`).
    pub env: Vec<(String, String)>,
}

impl AgentSettings {
    /// Reads `AORS_CLAUDE_ACP_COMMAND`, `AORS_CLAUDE_EXECUTABLE` and
    /// `AORS_OPENCODE_EXECUTABLE`.
    pub fn from_env() -> Self {
        let path = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Self {
            acp_command: path("AORS_CLAUDE_ACP_COMMAND"),
            claude_executable: path("AORS_CLAUDE_EXECUTABLE"),
            claude_config_dir: None,
            aors_executable: None,
            opencode_executable: path("AORS_OPENCODE_EXECUTABLE"),
            env: Vec::new(),
        }
    }

    /// The launch for a `harness` chat in `cwd`, or why there is none.
    pub fn launch(&self, harness: Harness, cwd: &Path) -> Result<LaunchSpec, String> {
        match harness {
            Harness::ClaudeCode => self.claude_launch(cwd),
            Harness::OpenCode => self.opencode_launch(cwd),
        }
    }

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
        let aors = match &self.aors_executable {
            Some(path) => path.clone(),
            None => std::env::current_exe()
                .map_err(|e| format!("Could not find the aors binary: {e}"))?,
        };
        Ok(LaunchSpec {
            program: aors,
            args: vec![OsString::from("claude-acp")],
            env: [self.claude_env()?, self.env.clone()].concat(),
            cwd: cwd.to_path_buf(),
        })
    }
}

impl AgentSettings {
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
            ("CLAUDE_CODE_ENTRYPOINT", "agent-orchestrator"),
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
                "Claude Code is not installed. Install it and sign in, or set AORS_CLAUDE_EXECUTABLE."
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
                "OpenCode is not installed. Install it and sign in, or set AORS_OPENCODE_EXECUTABLE."
                    .to_string()
            })
    }
}

/// OpenCode's inline config with one primary agent per approval mode added
/// to `existing` (the user's `OPENCODE_CONFIG_CONTENT`), starting on
/// `ao-default`. The chat's own mode is applied once the session is open.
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
fn find_on_path(name: &str) -> Option<PathBuf> {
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
    fn chats_run_aors_claude_acp() {
        let dir = tempfile::tempdir().unwrap();
        let claude = dir.path().join("claude");
        std::fs::write(&claude, "").unwrap();
        let settings = AgentSettings {
            aors_executable: Some(PathBuf::from("/bin/aors")),
            claude_executable: Some(claude.clone()),
            ..Default::default()
        };
        let spec = settings.claude_launch(Path::new("/repo")).unwrap();
        assert_eq!(spec.program, PathBuf::from("/bin/aors"));
        assert_eq!(spec.args, vec![OsString::from("claude-acp")]);
        let env: std::collections::HashMap<_, _> = spec.env.into_iter().collect();
        assert_eq!(env["CLAUDE_CODE_EXECUTABLE"], claude.to_string_lossy());
    }

    #[test]
    fn harness_ids() {
        assert_eq!(Harness::parse("opencode"), Some(Harness::OpenCode));
        assert_eq!(Harness::parse("codex"), None);
        assert_eq!(Harness::of_record(""), Harness::ClaudeCode);
        assert_eq!(Harness::supported(), "claude-code, opencode");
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
            .launch(Harness::OpenCode, Path::new("/repo"))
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
        assert_eq!(config["agent"]["ao-accept-edits"]["mode"], "primary");
        assert_eq!(config["agent"]["ao-bypass"]["permission"], "allow");
        assert!(config["agent"]["ao-auto"].get("permission").is_none());
        assert_eq!(config["default_agent"], "ao-default");
    }

    #[test]
    fn bad_opencode_config_is_reported() {
        assert!(opencode_config_content(Some("[1]")).is_err());
        assert!(opencode_config_content(Some(r#"{"agent":3}"#)).is_err());
        assert!(opencode_config_content(Some("  ")).is_ok());
    }
}
