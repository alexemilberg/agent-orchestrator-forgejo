//! How to start Claude Code over ACP.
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

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ao_acp::LaunchSpec;

/// The one harness this phase supports.
pub const HARNESS_CLAUDE_CODE: &str = "claude-code";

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
    /// More environment for the agent (tests give it its own `CLAUDE_CONFIG_DIR`).
    pub env: Vec<(String, String)>,
}

impl AgentSettings {
    /// Reads `AORS_CLAUDE_ACP_COMMAND` and `AORS_CLAUDE_EXECUTABLE`.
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
            env: Vec::new(),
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
}
