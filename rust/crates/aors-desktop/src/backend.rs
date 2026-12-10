//! Everything that waits: the daemon process, HTTP calls, the change stream,
//! the folder picker. It runs on its own tokio runtime thread; the UI sends
//! [`Cmd`]s and drains [`Msg`]s once per frame, and every message wakes the
//! UI for a repaint.
//!
//! The daemon is supervised as the Electron app did:
//!
//! - The app mints the token and hands it over in `AORS_TOKEN`, so it never
//!   reads the run file and the token never appears on a command line.
//! - `--port 0` lets the daemon pick a free port; it reports the real one on
//!   stdout in a single JSON "ready" line.
//! - `--exit-on-stdin-close`: the daemon watches the stdin pipe this process
//!   holds open. If the app dies for any reason the pipe closes and the
//!   daemon stops, so it never outlives the app.

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::api::{ApiError, ApiResult, ChangeEvent};
use crate::protocol::{LineTail, SseParser, parse_ready_line, reconnect_delay};

const READY_TIMEOUT: Duration = Duration::from_secs(15);
const STOP_GRACE: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub enum DaemonState {
    Starting,
    Ready {
        /// Bumped on every daemon start; answers from an older daemon carry an older epoch.
        epoch: u64,
        pid: u32,
        port: u16,
        version: String,
    },
    Failed {
        message: String,
        detail: Option<String>,
    },
}

impl DaemonState {
    pub fn epoch(&self) -> Option<u64> {
        match self {
            DaemonState::Ready { epoch, .. } => Some(*epoch),
            _ => None,
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, DaemonState::Ready { .. })
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

pub enum Cmd<T> {
    Request {
        tag: T,
        method: Method,
        path: String,
        body: Option<Value>,
    },
    Restart,
    PickFolder,
    OpenPath(String),
}

pub enum Msg<T> {
    Daemon(DaemonState),
    Event(ChangeEvent),
    Response {
        tag: T,
        /// The daemon epoch the request was sent to (0 when none was ready).
        epoch: u64,
        result: ApiResult,
    },
    FolderPicked(Option<String>),
    OpenFailed(String),
}

pub struct Config {
    /// The `aors` binary, or why there is none.
    pub binary: Result<PathBuf, String>,
    /// `AORS_HOME` for the daemon.
    pub home: PathBuf,
}

/// The UI's handle on the backend thread.
pub struct Backend<T> {
    cmds: mpsc::UnboundedSender<Cmd<T>>,
    msgs: std::sync::mpsc::Receiver<Msg<T>>,
    shutdown: Option<(oneshot::Sender<()>, std::thread::JoinHandle<()>)>,
}

impl<T: Send + 'static> Backend<T> {
    pub fn start(ctx: eframe::egui::Context, config: Config) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (msg_tx, msg_rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = oneshot::channel();
        let thread = std::thread::Builder::new()
            .name("aors-backend".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("tokio runtime");
                runtime.block_on(run(ctx, config, cmd_rx, msg_tx, stop_rx));
                // Do not wait for request tasks still in flight.
                runtime.shutdown_timeout(Duration::from_millis(100));
            })
            .expect("backend thread");
        Self {
            cmds: cmd_tx,
            msgs: msg_rx,
            shutdown: Some((stop_tx, thread)),
        }
    }

    pub fn send(&self, cmd: Cmd<T>) {
        let _ = self.cmds.send(cmd);
    }

    pub fn try_recv(&self) -> Option<Msg<T>> {
        self.msgs.try_recv().ok()
    }

    /// Stops the daemon (closing its stdin, killing it after a grace period)
    /// and waits for the backend thread.
    pub fn shutdown(&mut self) {
        if let Some((stop, thread)) = self.shutdown.take() {
            let _ = stop.send(());
            let _ = thread.join();
        }
    }
}

impl<T> Drop for Backend<T> {
    fn drop(&mut self) {
        if let Some((stop, thread)) = self.shutdown.take() {
            let _ = stop.send(());
            let _ = thread.join();
        }
    }
}

/// What the process watchers report to the supervisor loop.
enum SupEvent {
    Ready {
        generation: u64,
        pid: u32,
        port: u16,
        version: String,
    },
    Timeout {
        generation: u64,
    },
    Exited {
        generation: u64,
        how: String,
    },
}

struct Running {
    stdin: Option<ChildStdin>,
    kill: Option<oneshot::Sender<()>>,
    exited: watch::Receiver<bool>,
}

struct Core<T> {
    ctx: eframe::egui::Context,
    out: std::sync::mpsc::Sender<Msg<T>>,
    config: Config,
    http: reqwest::Client,
    stream_http: reqwest::Client,
    sup: mpsc::UnboundedSender<SupEvent>,
    state: DaemonState,
    token: Arc<str>,
    /// Bumped on every start and stop, so callbacks from an old child are ignored.
    generation: u64,
    running: Option<Running>,
    tail: Arc<Mutex<LineTail>>,
    events: Option<JoinHandle<()>>,
    /// The last change seen, so a reconnect (even to a restarted daemon) replays what was missed.
    last_seq: Arc<Mutex<Option<u64>>>,
}

async fn run<T: Send + 'static>(
    ctx: eframe::egui::Context,
    config: Config,
    mut cmds: mpsc::UnboundedReceiver<Cmd<T>>,
    out: std::sync::mpsc::Sender<Msg<T>>,
    mut stop: oneshot::Receiver<()>,
) {
    let (sup_tx, mut sup_rx) = mpsc::unbounded_channel();
    let mut core = Core {
        ctx,
        out,
        config,
        http: reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .expect("http client"),
        stream_http: reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .expect("http client"),
        sup: sup_tx,
        state: DaemonState::Starting,
        token: Arc::from(""),
        generation: 0,
        running: None,
        tail: Arc::new(Mutex::new(LineTail::new(20))),
        events: None,
        last_seq: Arc::new(Mutex::new(None)),
    };
    core.start();
    loop {
        tokio::select! {
            cmd = cmds.recv() => match cmd {
                Some(cmd) => core.handle(cmd).await,
                None => break,
            },
            Some(event) = sup_rx.recv() => core.on_sup(event),
            _ = &mut stop => break,
        }
    }
    core.stop().await;
}

impl<T: Send + 'static> Core<T> {
    fn emit(&self, msg: Msg<T>) {
        let _ = self.out.send(msg);
        self.ctx.request_repaint();
    }

    fn set_state(&mut self, state: DaemonState) {
        self.state = state.clone();
        self.emit(Msg::Daemon(state));
    }

    fn start(&mut self) {
        if self.running.is_some() {
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        self.set_state(DaemonState::Starting);

        let binary = match &self.config.binary {
            Ok(path) => path.clone(),
            Err(reason) => {
                let detail = Some(reason.clone());
                self.set_state(DaemonState::Failed {
                    message: "The daemon could not be found.".into(),
                    detail,
                });
                return;
            }
        };

        let mut bytes = [0u8; 32];
        if getrandom::fill(&mut bytes).is_err() {
            self.set_state(DaemonState::Failed {
                message: "The daemon could not be started.".into(),
                detail: Some("No randomness for the token.".into()),
            });
            return;
        }
        self.token = Arc::from(bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
        let log = Arc::new(Mutex::new(open_log(&self.config.home)));
        if let Some(file) = log.lock().unwrap().as_mut() {
            let _ = writeln!(
                file,
                "\n--- {} starting {}",
                chrono::Utc::now().to_rfc3339(),
                binary.display()
            );
        }

        let mut command = Command::new(&binary);
        command
            .args(["serve", "--port", "0", "--exit-on-stdin-close"])
            .env("AORS_HOME", &self.config.home)
            .env("AORS_TOKEN", &*self.token)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child: Child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                self.set_state(DaemonState::Failed {
                    message: "The daemon could not be started.".into(),
                    detail: Some(err.to_string()),
                });
                return;
            }
        };

        self.tail = Arc::new(Mutex::new(LineTail::new(20)));
        let stdin = child.stdin.take();
        if let Some(stdout) = child.stdout.take() {
            let sup = self.sup.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                let mut ready = false;
                while let Ok(Some(line)) = lines.next_line().await {
                    if ready {
                        continue;
                    }
                    if let Some(info) = parse_ready_line(&line) {
                        ready = true;
                        let _ = sup.send(SupEvent::Ready {
                            generation,
                            pid: info.pid,
                            port: info.port,
                            version: info.version,
                        });
                    }
                }
            });
        }
        if let Some(mut stderr) = child.stderr.take() {
            let tail = self.tail.clone();
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                while let Ok(n) = stderr.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    tail.lock()
                        .unwrap()
                        .push(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(file) = log.lock().unwrap().as_mut() {
                        let _ = file.write_all(&buf[..n]);
                    }
                }
            });
        }

        let (kill_tx, kill_rx) = oneshot::channel::<()>();
        let (exited_tx, exited_rx) = watch::channel(false);
        let sup = self.sup.clone();
        tokio::spawn(async move {
            let status = tokio::select! {
                status = child.wait() => status,
                _ = kill_rx => {
                    let _ = child.kill().await;
                    child.wait().await
                }
            };
            let how = match status {
                Ok(status) => describe_exit(status),
                Err(err) => err.to_string(),
            };
            if let Some(file) = log.lock().unwrap().as_mut() {
                let _ = writeln!(file, "--- exited {how}");
            }
            let _ = exited_tx.send(true);
            let _ = sup.send(SupEvent::Exited { generation, how });
        });

        let sup = self.sup.clone();
        tokio::spawn(async move {
            tokio::time::sleep(READY_TIMEOUT).await;
            let _ = sup.send(SupEvent::Timeout { generation });
        });

        self.running = Some(Running {
            stdin,
            kill: Some(kill_tx),
            exited: exited_rx,
        });
    }

    fn on_sup(&mut self, event: SupEvent) {
        match event {
            SupEvent::Ready {
                generation,
                pid,
                port,
                version,
            } => {
                if generation != self.generation || self.state != DaemonState::Starting {
                    return;
                }
                self.set_state(DaemonState::Ready {
                    epoch: generation,
                    pid,
                    port,
                    version,
                });
                self.start_events(port);
            }
            SupEvent::Timeout { generation } => {
                if generation != self.generation || self.state != DaemonState::Starting {
                    return;
                }
                // Retire this child first so its exit does not replace the message.
                self.generation += 1;
                if let Some(mut running) = self.running.take()
                    && let Some(kill) = running.kill.take()
                {
                    let _ = kill.send(());
                }
                let detail = self.tail_text();
                self.set_state(DaemonState::Failed {
                    message: format!(
                        "The daemon did not report ready within {} seconds.",
                        READY_TIMEOUT.as_secs()
                    ),
                    detail,
                });
            }
            SupEvent::Exited { generation, how } => {
                if generation != self.generation {
                    return;
                }
                let was_ready = self.state.is_ready();
                self.running = None;
                self.stop_events();
                let detail = self.tail_text();
                self.set_state(DaemonState::Failed {
                    message: if was_ready {
                        format!("The daemon stopped unexpectedly ({how}).")
                    } else {
                        format!("The daemon exited before it was ready ({how}).")
                    },
                    detail,
                });
            }
        }
    }

    fn tail_text(&self) -> Option<String> {
        let text = self.tail.lock().unwrap().text();
        (!text.is_empty()).then_some(text)
    }

    /// Asks the daemon to stop by closing its stdin; kills it after a grace period.
    async fn stop(&mut self) {
        // Invalidate the current generation: its exit is expected, not a failure.
        self.generation += 1;
        self.stop_events();
        let Some(mut running) = self.running.take() else {
            return;
        };
        drop(running.stdin.take());
        let mut exited = running.exited.clone();
        let graceful = tokio::time::timeout(STOP_GRACE, exited.wait_for(|done| *done))
            .await
            .is_ok();
        if !graceful {
            if let Some(kill) = running.kill.take() {
                let _ = kill.send(());
            }
            let _ = tokio::time::timeout(STOP_GRACE, exited.wait_for(|done| *done)).await;
        }
    }

    async fn handle(&mut self, cmd: Cmd<T>) {
        match cmd {
            Cmd::Request {
                tag,
                method,
                path,
                body,
            } => {
                let (epoch, port) = match &self.state {
                    DaemonState::Ready { epoch, port, .. } => (*epoch, Some(*port)),
                    _ => (0, None),
                };
                let http = self.http.clone();
                let token = self.token.clone();
                let out = self.out.clone();
                let ctx = self.ctx.clone();
                tokio::spawn(async move {
                    let result = match port {
                        Some(port) => request(&http, port, &token, method, &path, body).await,
                        None => Err((
                            503,
                            ApiError::new(
                                "unavailable",
                                "DAEMON_NOT_READY",
                                "The daemon is not running.",
                            ),
                        )),
                    };
                    let _ = out.send(Msg::Response { tag, epoch, result });
                    ctx.request_repaint();
                });
            }
            Cmd::Restart => {
                self.stop().await;
                self.start();
            }
            Cmd::PickFolder => {
                let out = self.out.clone();
                let ctx = self.ctx.clone();
                tokio::spawn(async move {
                    let picked = rfd::AsyncFileDialog::new()
                        .set_title("Add project")
                        .pick_folder()
                        .await
                        .map(|handle| handle.path().to_string_lossy().into_owned());
                    let _ = out.send(Msg::FolderPicked(picked));
                    ctx.request_repaint();
                });
            }
            Cmd::OpenPath(folder) => {
                let out = self.out.clone();
                let ctx = self.ctx.clone();
                tokio::task::spawn_blocking(move || {
                    let path = PathBuf::from(&folder);
                    let result = if !path.is_absolute() {
                        Err("The folder path is not absolute.".to_owned())
                    } else {
                        opener::open(&path).map_err(|err| err.to_string())
                    };
                    if let Err(message) = result {
                        let _ = out.send(Msg::OpenFailed(message));
                        ctx.request_repaint();
                    }
                });
            }
        }
    }

    fn start_events(&mut self, port: u16) {
        self.stop_events();
        let http = self.stream_http.clone();
        let token = self.token.clone();
        let out = self.out.clone();
        let ctx = self.ctx.clone();
        let last_seq = self.last_seq.clone();
        self.events = Some(tokio::spawn(async move {
            follow_events(http, port, token, last_seq, out, ctx).await;
        }));
    }

    fn stop_events(&mut self) {
        if let Some(task) = self.events.take() {
            task.abort();
        }
    }
}

fn open_log(home: &std::path::Path) -> Option<std::fs::File> {
    let dir = home.join("logs");
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("daemon.log"))
        .ok()
}

fn describe_exit(status: std::process::ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("code {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return format!("signal {signal}");
        }
    }
    "no exit code".into()
}

async fn request(
    http: &reqwest::Client,
    port: u16,
    token: &str,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> ApiResult {
    let url = format!("http://127.0.0.1:{port}{path}");
    let builder = match method {
        Method::Get => http.get(&url),
        Method::Post => http.post(&url),
        Method::Patch => http.patch(&url),
        Method::Delete => http.delete(&url),
    };
    let mut builder = builder
        .bearer_auth(token)
        .header(reqwest::header::ACCEPT, "application/json");
    if let Some(body) = body {
        builder = builder.json(&body);
    }
    let res = builder.send().await.map_err(|err| {
        (
            502,
            ApiError::new("unavailable", "DAEMON_UNREACHABLE", err.to_string()),
        )
    })?;
    let status = res.status();
    let text = res.text().await.map_err(|err| {
        (
            502,
            ApiError::new("unavailable", "DAEMON_UNREACHABLE", err.to_string()),
        )
    })?;
    let parsed: Option<Value> = if text.is_empty() {
        None
    } else {
        match serde_json::from_str(&text) {
            Ok(value) => Some(value),
            Err(_) => {
                return Err((
                    status.as_u16(),
                    ApiError::new(
                        "bad_response",
                        "INVALID_JSON",
                        "The daemon sent a response that is not JSON.",
                    ),
                ));
            }
        }
    };
    if status.is_success() {
        return Ok(parsed.unwrap_or_else(|| Value::Object(Default::default())));
    }
    let error = parsed
        .and_then(|v| serde_json::from_value::<ApiError>(v).ok())
        .filter(|e| !e.message.is_empty() || !e.code.is_empty())
        .unwrap_or_else(|| {
            ApiError::new(
                "unknown",
                "EMPTY_RESPONSE",
                format!("The daemon answered {} without a body.", status.as_u16()),
            )
        });
    Err((status.as_u16(), error))
}

/// Follows `GET /api/v1/events`. The first connection starts at the head
/// (`after=latest`): the UI loads current state itself when the daemon
/// becomes ready. Every frame's id is remembered, so a reconnect replays
/// exactly what was missed. A dropped stream reconnects with backoff until
/// the task is aborted.
async fn follow_events<T>(
    http: reqwest::Client,
    port: u16,
    token: Arc<str>,
    last_seq: Arc<Mutex<Option<u64>>>,
    out: std::sync::mpsc::Sender<Msg<T>>,
    ctx: eframe::egui::Context,
) {
    let mut attempt = 0;
    loop {
        let after = last_seq
            .lock()
            .unwrap()
            .map_or_else(|| "latest".to_owned(), |seq| seq.to_string());
        let res = http
            .get(format!(
                "http://127.0.0.1:{port}/api/v1/events?after={after}"
            ))
            .bearer_auth(&*token)
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .send()
            .await;
        if let Ok(mut res) = res
            && res.status().is_success()
        {
            attempt = 0;
            let mut parser = SseParser::default();
            while let Ok(Some(chunk)) = res.chunk().await {
                for frame in parser.push(&chunk) {
                    if let Some(seq) = frame.id.as_deref().and_then(|id| id.parse::<u64>().ok()) {
                        *last_seq.lock().unwrap() = Some(seq);
                    }
                    let skip = matches!(frame.event.as_deref(), Some("cursor" | "heartbeat"));
                    if skip || frame.data.is_empty() {
                        continue;
                    }
                    // A malformed frame is skipped; its id still moved the cursor.
                    if let Ok(event) = serde_json::from_str::<ChangeEvent>(&frame.data) {
                        let _ = out.send(Msg::Event(event));
                        ctx.request_repaint();
                    }
                }
            }
        }
        tokio::time::sleep(reconnect_delay(attempt)).await;
        attempt = attempt.saturating_add(1);
    }
}
