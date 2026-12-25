//! Daemon start-up and shutdown.
//!
//! Start-up order: create the state directories, take the single-instance
//! lock, bind (loopback unless told otherwise), write the run file, report
//! ready, serve. Shutdown drains in-flight requests and removes the run file
//! if it is still ours.

use std::fs::{File, TryLockError};
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use chrono::Utc;

use crate::auth::{self, MIN_TOKEN_LEN};
use crate::paths::Paths;
use crate::router::{self, DaemonInfo, SERVICE_NAME};
use crate::runfile::{self, RunInfo};

/// Default port: away from the Go daemon's 3001 so both can run side by side.
pub const DEFAULT_PORT: u16 = 3301;

/// How long a stopping daemon waits for its chats' agents to stop and its
/// worktree work to finish before aborting it.
const STOP_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Clone, Default)]
pub struct ServeOptions {
    /// Port to bind. `0` picks a free port; the run file and the ready
    /// callback report the real one.
    pub port: u16,
    /// Address to bind. `None` is 127.0.0.1. An address other computers can
    /// reach needs `allow_insecure_http`.
    pub host: Option<IpAddr>,
    /// Allow a non-loopback `host`. The daemon speaks plain HTTP, so tokens
    /// and chats cross the network unencrypted unless something in front of
    /// it (a VPN, a TLS reverse proxy) encrypts them; the operator says so.
    pub allow_insecure_http: bool,
    /// Bearer token to require. `None` generates one. A desktop app that
    /// spawns the daemon passes its own so it knows the token without reading
    /// the run file.
    pub token: Option<String>,
    /// How chat sessions start their agent.
    pub agents: crate::agent::AgentSettings,
}

/// Runs the daemon until `shutdown` resolves. `on_ready` is called once the
/// socket is bound and the run file written, before the first request.
pub async fn serve(
    paths: &Paths,
    opts: ServeOptions,
    on_ready: impl FnOnce(&RunInfo),
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let host = opts.host.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    if !host.is_loopback() && !opts.allow_insecure_http {
        bail!(
            "refusing to listen on {host}: other computers could reach the daemon, and it \
             speaks plain HTTP. Set ORC_ALLOW_INSECURE_HTTP=1 (or pass --allow-insecure-http) \
             if the network is trusted or a VPN or TLS reverse proxy encrypts the traffic"
        );
    }

    paths.create_dirs()?;
    let _lock = acquire_instance_lock(paths)?;
    // Opened only once the lock is held: one daemon per database.
    let store = open_store(paths)?;
    let sessions = crate::sessions::Sessions::new(
        store.clone(),
        opts.agents.clone(),
        paths.data_dir.join("worktrees"),
    );
    sessions.recover().await?;
    // Chats marked done end once their time comes, also those due while the daemon was down.
    sessions.spawn_end_sweeper();
    let bots = crate::bots::Bots::new(store.clone(), sessions.clone());
    bots.load_plugins().await?;
    let schedules = crate::schedules::Schedules::new(store.clone(), sessions.clone(), bots.clone());

    let token = match opts.token {
        Some(t) if t.len() >= MIN_TOKEN_LEN => t,
        Some(_) => bail!("the token must be at least {MIN_TOKEN_LEN} characters"),
        None => auth::generate_token()?,
    };

    let addr = SocketAddr::from((host, opts.port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("bind {addr}"))?;
    let port = listener.local_addr().context("read bound address")?.port();
    if !host.is_loopback() {
        tracing::warn!(%host, port, "listening beyond this computer, over plain HTTP");
        if !crate::device_tokens::any(&store).await? {
            tracing::warn!(
                "no device tokens yet: make one per computer with `orcd token create <name>`"
            );
        }
    }

    let pid = std::process::id();
    let started_at = Utc::now();
    let info = RunInfo {
        pid,
        port,
        host: Some(host),
        started_at,
        version: crate::VERSION.to_string(),
        token: token.clone(),
    };
    runfile::write(&paths.run_file, &info)?;
    let _run_file = RunFileGuard { paths, pid };
    sessions.set_agent_tools(crate::agent_tools::AgentTools::new(info.local_addr())?);
    // Scheduled prompts fire from here on, also runs that came due while the
    // daemon was down. After the tools are set, so their chats have them.
    schedules.spawn_runner();
    bots.spawn_watcher();

    // Raised when shutdown begins, so long-lived streams end and the graceful
    // shutdown is not held open by them.
    let (stopping_tx, stopping_rx) = tokio::sync::watch::channel(false);
    let app = router::build(
        DaemonInfo {
            service: SERVICE_NAME,
            version: crate::VERSION,
            pid,
            started_at,
            home: paths.home.clone(),
            data_dir: paths.data_dir.clone(),
            features: crate::router::FEATURES,
        },
        Arc::from(token),
        store,
        router::Services {
            sessions: sessions.clone(),
            schedules,
            bots,
            accounts: crate::accounts::Accounts::new(opts.agents.clone()),
        },
        router::Stopping(stopping_rx),
    );

    tracing::info!(%host, port, pid, home = %paths.home.display(), "orcd listening");
    on_ready(&info);

    let served = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown.await;
            let _ = stopping_tx.send(true);
        })
        .await;
    // Before the instance lock is released (on return): nothing may write to
    // the database once another daemon can open it.
    sessions.shutdown(STOP_GRACE).await;
    served.context("serve HTTP")?;
    tracing::info!("orcd stopped");
    Ok(())
}

/// Holds an exclusive OS lock on `<home>/orc.lock` for the daemon's
/// lifetime, so two daemons never share one home (and, from Phase 1, one
/// database). The OS drops the lock when the process exits, even on a crash,
/// so a stale lock file never blocks a restart.
///
/// The lock is released explicitly when the daemon stops, not left to the
/// file's close. On Unix it belongs to the open file description, and a child
/// another thread is forking holds a copy of every descriptor until it execs;
/// closing ours would then leave the lock held a moment longer, and a daemon
/// started right after on the same home would be refused. Unlocking releases
/// it whatever copies exist.
struct InstanceLock(File);

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn acquire_instance_lock(paths: &Paths) -> Result<InstanceLock> {
    let path = paths.home.join("orc.lock");
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("open {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(InstanceLock(file)),
        Err(TryLockError::WouldBlock) => {
            let detail = match runfile::read(&paths.run_file) {
                Ok(Some(info)) => format!(" (pid {}, port {})", info.pid, info.port),
                _ => String::new(),
            };
            bail!(
                "orcd is already running for {}{detail}",
                paths.home.display()
            )
        }
        Err(TryLockError::Error(err)) => {
            Err(err).with_context(|| format!("lock {}", path.display()))
        }
    }
}

/// Opens (creating and migrating if needed) the home's database, adopting
/// one an earlier build left. The daemon calls it under its instance lock;
/// `orcd token` calls it whether a daemon runs or not (SQLite's own locking
/// keeps the two consistent).
pub fn open_store(paths: &Paths) -> Result<orc_store::Store> {
    paths.create_dirs()?;
    let db = paths.data_dir.join("orc.db");
    adopt_earlier_database(paths, &db)?;
    orc_store::Store::open(&db)
}

/// Earlier builds kept the database in `aors.db`, locked by `aors.lock`.
/// Renames it (with its WAL and shared-memory files, so a database that was
/// not checkpointed keeps its last writes) to `orc.db`, once, when `orc.db`
/// does not exist yet. Refuses while an earlier daemon still holds its lock:
/// it would go on writing to the renamed file beside this one.
fn adopt_earlier_database(paths: &Paths, db: &std::path::Path) -> Result<()> {
    let old = paths.data_dir.join("aors.db");
    if db.exists() || !old.exists() {
        return Ok(());
    }
    let old_lock = paths.home.join("aors.lock");
    let held = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&old_lock)
        .with_context(|| format!("open {}", old_lock.display()))?;
    match held.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => bail!(
            "an earlier daemon is still running for {}; stop it before starting this one",
            paths.home.display()
        ),
        Err(TryLockError::Error(err)) => {
            return Err(err).with_context(|| format!("lock {}", old_lock.display()));
        }
    }
    for suffix in ["-wal", "-shm"] {
        let from = paths.data_dir.join(format!("aors.db{suffix}"));
        if from.exists() {
            let to = paths.data_dir.join(format!("orc.db{suffix}"));
            std::fs::rename(&from, &to)
                .with_context(|| format!("rename {} to {}", from.display(), to.display()))?;
        }
    }
    std::fs::rename(&old, db)
        .with_context(|| format!("rename {} to {}", old.display(), db.display()))?;
    let _ = held.unlock();
    drop(held);
    let _ = std::fs::remove_file(&old_lock);
    tracing::info!(db = %db.display(), "adopted the earlier database");
    Ok(())
}

/// Removes the run file when serving ends, however it ends.
struct RunFileGuard<'a> {
    paths: &'a Paths,
    pid: u32,
}

impl Drop for RunFileGuard<'_> {
    fn drop(&mut self) {
        if let Err(err) = runfile::remove_if_owned(&self.paths.run_file, self.pid) {
            tracing::warn!(error = %err, "could not remove the run file");
        }
    }
}

/// Resolves on Ctrl+C, on SIGTERM (Unix), or, with `watch_stdin`, when stdin
/// reaches end-of-file. The desktop app spawns the daemon with a stdin pipe
/// and never writes to it, so if the app dies for any reason the pipe closes
/// and the daemon stops instead of outliving it.
pub async fn shutdown_signal(watch_stdin: bool) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    let stdin_closed = async {
        if !watch_stdin {
            return std::future::pending::<()>().await;
        }
        use tokio::io::AsyncReadExt;
        let mut stdin = tokio::io::stdin();
        let mut buf = [0u8; 256];
        loop {
            match stdin.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(_) => continue,
            }
        }
    };

    tokio::select! {
        () = ctrl_c => tracing::info!("interrupted"),
        () = terminate => tracing::info!("terminated"),
        () = stdin_closed => tracing::info!("stdin closed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    struct Running {
        info: RunInfo,
        stop: oneshot::Sender<()>,
        task: tokio::task::JoinHandle<Result<()>>,
    }

    async fn start(paths: Paths) -> Running {
        try_start(paths)
            .await
            .unwrap_or_else(|reason| panic!("daemon did not become ready: {reason}"))
    }

    /// Starts a daemon in this process, or says why it never became ready.
    async fn try_start(paths: Paths) -> std::result::Result<Running, String> {
        let (ready_tx, ready_rx) = oneshot::channel();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let mut task = tokio::spawn(async move {
            serve(
                &paths,
                ServeOptions::default(),
                move |info| {
                    let _ = ready_tx.send(info.clone());
                },
                async move {
                    let _ = stop_rx.await;
                },
            )
            .await
        });
        // Prefer the ready signal. If the task ends first, its error is the
        // reason the daemon never became ready (a dropped ready channel says
        // only that the sender went away).
        let info = tokio::select! {
            biased;
            info = ready_rx => match info {
                Ok(info) => info,
                Err(_) => return Err(task_failure(task.await)),
            },
            result = &mut task => return Err(task_failure(result)),
        };
        Ok(Running {
            info,
            stop: stop_tx,
            task,
        })
    }

    fn task_failure(result: Result<Result<()>, tokio::task::JoinError>) -> String {
        match result {
            Ok(Ok(())) => "daemon exited before it was ready".to_string(),
            Ok(Err(err)) => format!("{err:#}"),
            Err(err) => format!("daemon task panicked: {err}"),
        }
    }

    #[tokio::test]
    async fn serves_writes_run_file_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path().join("home"));
        let running = start(paths.clone()).await;

        assert_ne!(running.info.port, 0);
        assert_eq!(
            runfile::read(&paths.run_file).unwrap(),
            Some(running.info.clone())
        );

        let base = format!("http://127.0.0.1:{}", running.info.port);
        let client = reqwest::Client::new();
        let health: serde_json::Value = client
            .get(format!("{base}/healthz"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["service"], SERVICE_NAME);

        let unauthorized = client
            .get(format!("{base}/api/v1/daemon"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauthorized.status(), reqwest::StatusCode::UNAUTHORIZED);

        let info: serde_json::Value = client
            .get(format!("{base}/api/v1/daemon"))
            .bearer_auth(&running.info.token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(info["pid"], running.info.pid);

        running.stop.send(()).unwrap();
        running.task.await.unwrap().unwrap();
        assert!(
            !paths.run_file.exists(),
            "run file should be removed on shutdown"
        );
    }

    #[tokio::test]
    async fn second_daemon_on_same_home_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path().join("home"));
        let first = start(paths.clone()).await;

        let err = serve(&paths, ServeOptions::default(), |_| {}, async {})
            .await
            .unwrap_err();
        assert!(err.to_string().contains("already running"), "{err:#}");
        assert!(
            err.to_string().contains(&first.info.port.to_string()),
            "{err:#}"
        );
        // The refused daemon must not have removed the first one's run file.
        assert!(paths.run_file.exists());

        first.stop.send(()).unwrap();
        first.task.await.unwrap().unwrap();

        // Once the first is gone the home is free again. On Unix the lock is
        // shared by every copy of its file descriptor, and other tests in this
        // process spawn `git`: a child forked in that moment keeps a copy until
        // it execs, so the lock can outlive the first daemon very briefly.
        // A real restart is a new process and never sees this.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        let again = loop {
            match try_start(paths.clone()).await {
                Ok(running) => break running,
                Err(reason)
                    if reason.contains("already running")
                        && tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                Err(reason) => panic!("daemon did not become ready: {reason}"),
            }
        };
        again.stop.send(()).unwrap();
        again.task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn short_token_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path().join("home"));
        let opts = ServeOptions {
            port: 0,
            token: Some("short".into()),
            ..Default::default()
        };
        let err = serve(&paths, opts, |_| {}, async {}).await.unwrap_err();
        assert!(err.to_string().contains("at least"), "{err:#}");
    }

    #[tokio::test]
    async fn provided_token_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path().join("home"));
        let token = "f".repeat(MIN_TOKEN_LEN);
        let (ready_tx, ready_rx) = oneshot::channel();
        let opts = ServeOptions {
            port: 0,
            token: Some(token.clone()),
            ..Default::default()
        };
        let paths2 = paths.clone();
        let task = tokio::spawn(async move {
            serve(
                &paths2,
                opts,
                move |info| {
                    let _ = ready_tx.send(info.clone());
                },
                async {},
            )
            .await
        });
        let info = ready_rx.await.unwrap();
        assert_eq!(info.token, token);
        task.await.unwrap().unwrap();
    }

    #[test]
    fn adopts_the_earlier_database_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path().join("home"));
        paths.create_dirs().unwrap();
        let db = paths.data_dir.join("orc.db");
        std::fs::write(paths.data_dir.join("aors.db"), "db").unwrap();
        std::fs::write(paths.data_dir.join("aors.db-wal"), "wal").unwrap();

        adopt_earlier_database(&paths, &db).unwrap();
        assert_eq!(std::fs::read_to_string(&db).unwrap(), "db");
        let wal = paths.data_dir.join("orc.db-wal");
        assert_eq!(std::fs::read_to_string(wal).unwrap(), "wal");
        assert!(!paths.data_dir.join("aors.db").exists());
        assert!(!paths.home.join("aors.lock").exists());

        // An existing orc.db always wins.
        std::fs::write(paths.data_dir.join("aors.db"), "other").unwrap();
        adopt_earlier_database(&paths, &db).unwrap();
        assert_eq!(std::fs::read_to_string(&db).unwrap(), "db");
    }

    #[test]
    fn leaves_the_earlier_database_while_its_daemon_runs() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path().join("home"));
        paths.create_dirs().unwrap();
        let db = paths.data_dir.join("orc.db");
        std::fs::write(paths.data_dir.join("aors.db"), "db").unwrap();
        let held = File::create(paths.home.join("aors.lock")).unwrap();
        held.try_lock().unwrap();

        let err = adopt_earlier_database(&paths, &db).unwrap_err();
        assert!(err.to_string().contains("earlier daemon"), "{err}");
        assert!(!db.exists());
        assert!(paths.data_dir.join("aors.db").exists());
    }
}
