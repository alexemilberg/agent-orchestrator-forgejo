//! Starting an agent process and connecting to it.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;

use crate::{Client, Incoming};

/// Lines of the agent's stderr kept for error messages.
const STDERR_TAIL: usize = 30;

/// The daemon's bearer token, handed to `orcd serve` in its environment. It
/// is removed from every process the daemon starts: an agent (or a command it
/// runs, or a repository's git hook) holding it could call the daemon's API,
/// answer its own permission prompts or switch a chat to bypass permissions.
pub const TOKEN_ENV: &str = "ORC_TOKEN";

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
    /// The agent and everything it starts: a kill-on-close job object on
    /// Windows, a process group on Unix.
    child: Box<dyn ChildWrapper>,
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

    /// Ends the agent and every process it started (they get no chance to
    /// clean up).
    pub async fn kill(&mut self) {
        let _ = Box::into_pin(self.child.kill()).await;
    }
}

/// Starts `spec` with piped stdio and connects a [`Client`] to it.
///
/// The agent never outlives its owner, and neither do its children (Claude
/// Code, the tools it runs):
///
/// - Windows: the agent starts suspended inside a job object with
///   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, then resumes, so everything it
///   spawns is in the job too. Killing, dropping, or the daemon dying for any
///   reason (the OS closes its handle) ends the whole tree.
/// - Unix: the agent leads a new process group; killing or dropping signals
///   the group. If the daemon itself is killed, the agent sees its stdin close
///   and exits.
pub fn spawn(spec: &LaunchSpec) -> std::io::Result<AgentProcess> {
    let mut cmd = CommandWrap::with_new(&spec.program, |cmd| {
        cmd.args(&spec.args)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .env_remove(TOKEN_ENV)
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    });
    #[cfg(windows)]
    {
        use process_wrap::tokio::{CreationFlags, JobObject};
        // The daemon has no console; without this the agent would open one.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.wrap(CreationFlags(CREATE_NO_WINDOW)).wrap(JobObject);
    }
    #[cfg(unix)]
    cmd.wrap(process_wrap::tokio::ProcessGroup::leader());
    cmd.wrap(KillOnDrop);
    let mut child = cmd.spawn()?;

    let stdin = child.stdin().take().expect("piped stdin");
    let stdout = child.stdout().take().expect("piped stdout");
    let stderr_pipe = child.stderr().take().expect("piped stderr");

    let stderr = Arc::new(Mutex::new(VecDeque::new()));
    let tail = stderr.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr_pipe).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            tracing::debug!(target: "orc_acp::agent", "{line}");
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
