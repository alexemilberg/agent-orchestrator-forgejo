//! How to start Claude Code over ACP.
//!
//! Resolved like the Go daemon's `claudeacp` driver:
//!
//! 1. `acp_command` (env `AORS_CLAUDE_ACP_COMMAND`): run this program as the
//!    ACP agent, as is. Tests and demos point it at `fake-acp-agent`.
//! 2. Otherwise the ACP runtime folder (env `AORS_ACP_RUNTIME_DIR`, else the
//!    one inside an installed Orchestrator app): its bundled Node runs
//!    `node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js`.
//!    The Node is `node` (env `AORS_ACP_NODE`) if set, else the runtime's
//!    bundled one, else `node` on `PATH`. An `AORS_ACP_NODE` may be an
//!    Electron binary: the packaged desktop app points it at itself, so it
//!    ships no second Node (see [`node_bootstrap_args`]).
//! 3. The adapter drives the user's own Claude Code
//!    (`CLAUDE_CODE_EXECUTABLE`): `claude_executable` (env
//!    `AORS_CLAUDE_EXECUTABLE`), else `claude` on `PATH`, else
//!    `~/.local/bin/claude`. Its login is the user's; the daemon stores none.
//!
//! With `driver` [`ClaudeDriver::Native`] (env `AORS_CLAUDE_DRIVER=native`)
//! step 2 is replaced by our own driver, `aors claude-acp` (the `ao-claude`
//! crate): no Node, no adapter. The Node adapter stays the default until the
//! native driver reaches parity.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ao_acp::LaunchSpec;

/// The one harness this phase supports.
pub const HARNESS_CLAUDE_CODE: &str = "claude-code";

/// Which ACP agent drives Claude Code.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ClaudeDriver {
    /// The Node `claude-agent-acp` adapter from the ACP runtime.
    #[default]
    Node,
    /// Our own driver: `aors claude-acp`.
    Native,
}

#[derive(Debug, Clone, Default)]
pub struct AgentSettings {
    pub acp_command: Option<PathBuf>,
    pub runtime_dir: Option<PathBuf>,
    pub node: Option<PathBuf>,
    pub claude_executable: Option<PathBuf>,
    /// The Claude Code config folder usage limits are read from (as
    /// `CLAUDE_CONFIG_DIR`). `None`: Claude Code's own choice, `~/.claude`
    /// unless `CLAUDE_CONFIG_DIR` is set. Chats do not use it.
    pub claude_config_dir: Option<PathBuf>,
    pub driver: ClaudeDriver,
    /// The `aors` binary that serves `claude-acp` (the running one when unset).
    pub aors_executable: Option<PathBuf>,
    /// More environment for the agent (tests give it its own `CLAUDE_CONFIG_DIR`).
    pub env: Vec<(String, String)>,
}

/// Runs the adapter under an `AORS_ACP_NODE`, which may be Node or an
/// Electron binary told to act as Node by `ELECTRON_RUN_AS_NODE=1`. The
/// adapter's children (Claude Code and every command its tools run) must not
/// inherit that variable, or an Electron app started from a chat would come
/// up as plain Node; so a one-line script drops it, then imports the adapter
/// (`process.argv[1]`). Plain Node ignores the variable.
fn node_bootstrap_args(entry: &Path) -> Vec<OsString> {
    const BOOTSTRAP: &str = "delete process.env.ELECTRON_RUN_AS_NODE; \
        import(require('node:url').pathToFileURL(process.argv[1]).href)";
    vec!["-e".into(), BOOTSTRAP.into(), entry.into()]
}

impl AgentSettings {
    /// Reads `AORS_CLAUDE_ACP_COMMAND`, `AORS_ACP_RUNTIME_DIR`, `AORS_ACP_NODE`,
    /// `AORS_CLAUDE_EXECUTABLE` and `AORS_CLAUDE_DRIVER` (`native` or `node`).
    pub fn from_env() -> Self {
        let path = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Self {
            acp_command: path("AORS_CLAUDE_ACP_COMMAND"),
            runtime_dir: path("AORS_ACP_RUNTIME_DIR"),
            node: path("AORS_ACP_NODE"),
            claude_executable: path("AORS_CLAUDE_EXECUTABLE"),
            claude_config_dir: None,
            driver: match std::env::var("AORS_CLAUDE_DRIVER").as_deref() {
                Ok("native") => ClaudeDriver::Native,
                _ => ClaudeDriver::Node,
            },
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
        if self.driver == ClaudeDriver::Native {
            let aors = match &self.aors_executable {
                Some(path) => path.clone(),
                None => std::env::current_exe()
                    .map_err(|e| format!("Could not find the aors binary: {e}"))?,
            };
            return Ok(LaunchSpec {
                program: aors,
                args: vec![OsString::from("claude-acp")],
                env: [self.claude_env()?, self.env.clone()].concat(),
                cwd: cwd.to_path_buf(),
            });
        }

        let runtime = match &self.runtime_dir {
            Some(dir) => dir.clone(),
            None => installed_runtime_dirs()
                .into_iter()
                .find(|d| d.is_dir())
                .ok_or_else(|| {
                    "The Claude Code ACP runtime was not found. Install the Orchestrator app, \
                     or set AORS_ACP_RUNTIME_DIR (or AORS_CLAUDE_ACP_COMMAND)."
                        .to_string()
                })?,
        };
        let entry = runtime
            .join("node_modules")
            .join("@agentclientprotocol")
            .join("claude-agent-acp")
            .join("dist")
            .join("index.js");
        if !entry.is_file() {
            return Err(format!(
                "claude-agent-acp is missing from {}",
                runtime.display()
            ));
        }
        let bundled_node = if cfg!(windows) {
            runtime.join("node").join("node.exe")
        } else {
            runtime.join("node").join("bin").join("node")
        };
        let node = if let Some(node) = &self.node {
            if !node.is_file() {
                return Err(format!(
                    "AORS_ACP_NODE points at {}, which does not exist",
                    node.display()
                ));
            }
            node.clone()
        } else if bundled_node.is_file() {
            bundled_node
        } else {
            find_on_path("node").ok_or_else(|| {
                format!(
                    "{} has no bundled Node and `node` is not on PATH",
                    runtime.display()
                )
            })?
        };

        let mut env = [self.claude_env()?, self.env.clone()].concat();
        let args = if self.node.is_some() {
            env.push(("ELECTRON_RUN_AS_NODE".to_string(), "1".to_string()));
            node_bootstrap_args(&entry)
        } else {
            vec![OsString::from(entry)]
        };

        Ok(LaunchSpec {
            program: node,
            args,
            env,
            cwd: cwd.to_path_buf(),
        })
    }
}

impl AgentSettings {
    /// The environment either driver needs: the user's Claude Code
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

/// Where an installed Orchestrator app keeps its ACP runtime.
fn installed_runtime_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(windows) {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(
                PathBuf::from(local)
                    .join("Programs")
                    .join("agent-orchestrator")
                    .join("resources")
                    .join("acp-runtime"),
            );
        }
    } else if cfg!(target_os = "macos") {
        for app in [
            "/Applications/Orchestrator.app",
            "/Applications/Agent Orchestrator.app",
        ] {
            dirs.push(
                Path::new(app)
                    .join("Contents")
                    .join("Resources")
                    .join("acp-runtime"),
            );
        }
    } else {
        for root in [
            "/opt/Orchestrator",
            "/opt/agent-orchestrator",
            "/usr/lib/agent-orchestrator",
        ] {
            dirs.push(Path::new(root).join("resources").join("acp-runtime"));
        }
    }
    dirs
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
    fn the_native_driver_runs_aors_claude_acp() {
        let dir = tempfile::tempdir().unwrap();
        let claude = dir.path().join("claude");
        std::fs::write(&claude, "").unwrap();
        let settings = AgentSettings {
            driver: ClaudeDriver::Native,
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
    fn a_runtime_dir_without_the_adapter_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let settings = AgentSettings {
            runtime_dir: Some(dir.path().to_path_buf()),
            ..Default::default()
        };
        let err = settings.claude_launch(Path::new("/repo")).unwrap_err();
        assert!(err.contains("claude-agent-acp is missing"), "{err}");
    }

    #[test]
    fn a_complete_runtime_launches_node_with_the_adapter() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir
            .path()
            .join("node_modules")
            .join("@agentclientprotocol")
            .join("claude-agent-acp")
            .join("dist")
            .join("index.js");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, "").unwrap();
        let node = if cfg!(windows) {
            dir.path().join("node").join("node.exe")
        } else {
            dir.path().join("node").join("bin").join("node")
        };
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        std::fs::write(&node, "").unwrap();
        let claude = dir.path().join("claude");
        std::fs::write(&claude, "").unwrap();

        let settings = AgentSettings {
            runtime_dir: Some(dir.path().to_path_buf()),
            claude_executable: Some(claude.clone()),
            ..Default::default()
        };
        let spec = settings.claude_launch(Path::new("/repo")).unwrap();
        assert_eq!(spec.program, node);
        assert_eq!(spec.args, vec![OsString::from(&entry)]);
        let env: std::collections::HashMap<_, _> = spec.env.into_iter().collect();
        assert_eq!(env["CLAUDE_CODE_EXECUTABLE"], claude.to_string_lossy());
        assert!(!env.contains_key("ELECTRON_RUN_AS_NODE"));
    }

    #[test]
    fn an_explicit_node_runs_the_adapter_through_the_bootstrap() {
        // A runtime with only the adapter, as the packaged desktop app ships it.
        let dir = tempfile::tempdir().unwrap();
        let entry = dir
            .path()
            .join("node_modules")
            .join("@agentclientprotocol")
            .join("claude-agent-acp")
            .join("dist")
            .join("index.js");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, "").unwrap();
        let electron = dir.path().join("orc.exe");
        std::fs::write(&electron, "").unwrap();
        let claude = dir.path().join("claude");
        std::fs::write(&claude, "").unwrap();

        let settings = AgentSettings {
            runtime_dir: Some(dir.path().to_path_buf()),
            node: Some(electron.clone()),
            claude_executable: Some(claude),
            ..Default::default()
        };
        let spec = settings.claude_launch(Path::new("/repo")).unwrap();
        assert_eq!(spec.program, electron);
        assert_eq!(spec.args, node_bootstrap_args(&entry));
        assert_eq!(spec.args.last(), Some(&OsString::from(&entry)));
        let env: std::collections::HashMap<_, _> = spec.env.into_iter().collect();
        assert_eq!(env["ELECTRON_RUN_AS_NODE"], "1");

        let missing = AgentSettings {
            node: Some(dir.path().join("gone.exe")),
            ..settings
        };
        let err = missing.claude_launch(Path::new("/repo")).unwrap_err();
        assert!(err.contains("AORS_ACP_NODE"), "{err}");
    }
}
