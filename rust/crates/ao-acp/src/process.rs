//! Starting an agent process and connecting to it.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

use crate::{Client, Incoming};

/// Lines of the agent's stderr kept for error messages.
const STDERR_TAIL: usize = 30;

/// How to start an agent.
#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Added to (and overriding) the daemon's own environment.
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
}

/// A running agent: its client, its messages, and the process.
pub struct AgentProcess {
    pub client: Client,
    pub events: mpsc::UnboundedReceiver<Incoming>,
    child: Child,
    stderr: Arc<Mutex<VecDeque<String>>>,
}

impl AgentProcess {
    /// The last lines the agent wrote to stderr.
    pub fn stderr_tail(&self) -> String {
        let lines = self.stderr.lock().expect("stderr lock");
        lines.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    /// A handle to the stderr tail that outlives `self`.
    pub fn stderr_handle(&self) -> impl Fn() -> String + Send + Sync + 'static {
        let stderr = self.stderr.clone();
        move || {
            let lines = stderr.lock().expect("stderr lock");
            lines.iter().cloned().collect::<Vec<_>>().join("\n")
        }
    }

    /// The process id, while it runs.
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// Ends the process (the agent gets no chance to clean up).
    pub async fn kill(&mut self) {
        let _ = self.child.kill().await;
    }
}

/// Starts `spec` with piped stdio and connects a [`Client`] to it.
pub fn spawn(spec: &LaunchSpec) -> std::io::Result<AgentProcess> {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .current_dir(&spec.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // The agent must not outlive whoever holds it.
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // The daemon has no console; without this the agent would open one.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn()?;

    let stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr_pipe = child.stderr.take().expect("piped stderr");

    let stderr = Arc::new(Mutex::new(VecDeque::new()));
    let tail = stderr.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr_pipe).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            tracing::debug!(target: "ao_acp::agent", "{line}");
            let mut tail = tail.lock().expect("stderr lock");
            tail.push_back(line);
            if tail.len() > STDERR_TAIL {
                tail.pop_front();
            }
        }
    });

    let (client, events) = Client::connect(stdout, stdin);
    Ok(AgentProcess {
        client,
        events,
        child,
        stderr,
    })
}
