//! End-to-end API tests: a real daemon on a free port, real git repositories.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use orc_daemon::agent::AgentSettings;
use orc_daemon::paths::Paths;
use orc_daemon::server::{self, ServeOptions};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::sync::oneshot;

const TOKEN: &str = "test-token-0123456789abcdef0123456789";

struct Daemon {
    base: String,
    client: reqwest::Client,
    stop: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<anyhow::Result<()>>>,
    _home: Option<tempfile::TempDir>,
}

/// Chats run the scripted agent: no tokens, no login.
fn fake_agent() -> AgentSettings {
    AgentSettings {
        // Cargo builds the package's binaries for its integration tests.
        acp_command: Some(env!("CARGO_BIN_EXE_fake-acp-agent").into()),
        ..Default::default()
    }
}

impl Daemon {
    async fn start() -> Self {
        let home = tempfile::tempdir().unwrap();
        let mut d = Self::start_in(home.path().join("orcd"), fake_agent()).await;
        d._home = Some(home);
        d
    }

    /// A daemon on an explicit home (kept by the caller) and agent settings.
    async fn start_in(home: PathBuf, agents: AgentSettings) -> Self {
        let paths = Paths::under(home);
        let (ready_tx, ready_rx) = oneshot::channel();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server::serve(
                &paths,
                ServeOptions {
                    port: 0,
                    token: Some(TOKEN.into()),
                    agents,
                    ..ServeOptions::default()
                },
                move |info| {
                    let _ = ready_tx.send(info.port);
                },
                async move {
                    let _ = stop_rx.await;
                },
            )
            .await
        });
        let port = match ready_rx.await {
            Ok(port) => port,
            // Say why: `serve` returned before it was ready.
            Err(_) => panic!("daemon did not start: {:?}", task.await),
        };
        Self {
            base: format!("http://127.0.0.1:{port}/api/v1"),
            client: reqwest::Client::new(),
            stop: Some(stop_tx),
            task: Some(task),
            _home: None,
        }
    }

    fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(TOKEN)
    }

    async fn json(
        &self,
        method: reqwest::Method,
        path: impl AsRef<str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = self.req(method, path.as_ref());
        if let Some(body) = body {
            req = req.json(&body);
        }
        let res = req.send().await.unwrap();
        let status = res.status();
        let text = res.text().await.unwrap();
        let value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap()
        };
        (status, value)
    }

    async fn add(&self, body: Value) -> (StatusCode, Value) {
        self.json(reqwest::Method::POST, "/projects", Some(body))
            .await
    }

    async fn stop(mut self) {
        self.stop.take().unwrap().send(()).unwrap();
        self.task.take().unwrap().await.unwrap().unwrap();
    }
}

fn git_cmd(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=orcd",
            "-c",
            "user.email=orcd@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .expect("git is installed")
}

fn git(dir: &Path, args: &[&str]) {
    let out = git_cmd(dir, args);
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let out = git_cmd(dir, args);
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn branch_exists(repo: &Path, branch: &str) -> bool {
    git_cmd(
        repo,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .status
    .success()
}

/// The fake agent's bookkeeping folder for a worktree. Must match
/// `bookkeeping_dir` in `fake-agent/main.rs`: the temp dir, keyed by FNV-1a of
/// the canonical path, so those files are not uncommitted work.
fn fake_bookkeeping(workspace: &Path) -> PathBuf {
    let abs = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let mut hash = 0xcbf29ce484222325u64;
    for byte in abs.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    std::env::temp_dir()
        .join("orcd-fake-acp")
        .join(format!("{hash:016x}"))
}

/// A repository at `parent/name`, with one commit unless `unborn`.
fn repo(parent: &Path, name: &str, unborn: bool) -> PathBuf {
    let dir = parent.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    if !unborn {
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
    }
    dir
}

fn p(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[tokio::test]
async fn add_list_get_remove() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let dir = repo(work.path(), "My Repo", false);
    git(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "https://example.invalid/me/my-repo.git",
        ],
    );

    let (status, body) = d.add(json!({ "path": p(&dir) })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let project = &body["project"];
    assert_eq!(project["id"], "my-repo");
    assert_eq!(project["name"], "my-repo");
    assert_eq!(project["kind"], "single_repo");
    assert_eq!(project["repo"], "https://example.invalid/me/my-repo.git");
    assert_eq!(project["defaultBranch"], "auto");
    assert_eq!(project["folderMissing"], false);
    assert_eq!(project["agent"], "claude-code");

    let (status, body) = d.json(reqwest::Method::GET, "/projects", None).await;
    assert_eq!(status, StatusCode::OK);
    let list = body["projects"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"], "my-repo");
    assert_eq!(list[0]["sessionPrefix"], "my-repo");
    assert_eq!(list[0]["folderMissing"], false);
    for key in [
        "id",
        "name",
        "path",
        "kind",
        "sessionPrefix",
        "folderMissing",
    ] {
        assert!(list[0].get(key).is_some(), "summary is missing {key}");
    }

    let (status, body) = d
        .json(reqwest::Method::GET, "/projects/my-repo", None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");
    assert_eq!(body["project"]["id"], "my-repo");

    let (status, body) = d
        .json(reqwest::Method::DELETE, "/projects/my-repo", None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "projectId": "my-repo", "removedStorageDir": false })
    );

    let (status, body) = d
        .json(reqwest::Method::GET, "/projects/my-repo", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "PROJECT_NOT_FOUND");
    let (status, _) = d
        .json(reqwest::Method::DELETE, "/projects/my-repo", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, body) = d.json(reqwest::Method::GET, "/projects", None).await;
    assert_eq!(body["projects"], json!([]));

    // Adding the same folder again re-registers the archived id.
    let (status, body) = d.add(json!({ "path": p(&dir), "name": "Mine" })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["project"]["id"], "my-repo");
    assert_eq!(body["project"]["name"], "Mine");

    d.stop().await;
}

#[tokio::test]
async fn add_errors_match_the_go_codes() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let dir = repo(work.path(), "app", false);
    let plain = work.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let unborn = repo(work.path(), "fresh", true);

    let expect =
        |body: &Value, status: StatusCode, want_status: StatusCode, kind: &str, code: &str| {
            assert_eq!(status, want_status, "{body}");
            assert_eq!(body["error"], kind, "{body}");
            assert_eq!(body["code"], code, "{body}");
            assert!(body["requestId"].is_string());
        };

    let res = d
        .req(reqwest::Method::POST, "/projects")
        .body("{not json")
        .send()
        .await
        .unwrap();
    let status = res.status();
    let body: Value = res.json().await.unwrap();
    expect(
        &body,
        status,
        StatusCode::BAD_REQUEST,
        "bad_request",
        "INVALID_JSON",
    );

    let (s, b) = d.add(json!({})).await;
    expect(
        &b,
        s,
        StatusCode::BAD_REQUEST,
        "bad_request",
        "PATH_REQUIRED",
    );
    let (s, b) = d.add(json!({ "path": p(&plain) })).await;
    expect(
        &b,
        s,
        StatusCode::BAD_REQUEST,
        "bad_request",
        "NOT_A_GIT_REPO",
    );
    let (s, b) = d.add(json!({ "path": p(&sub) })).await;
    expect(
        &b,
        s,
        StatusCode::BAD_REQUEST,
        "bad_request",
        "NOT_A_GIT_REPO",
    );
    let (s, b) = d
        .add(json!({ "path": p(&work.path().join("missing")) }))
        .await;
    expect(
        &b,
        s,
        StatusCode::BAD_REQUEST,
        "bad_request",
        "NOT_A_GIT_REPO",
    );
    let (s, b) = d.add(json!({ "path": p(&unborn) })).await;
    expect(
        &b,
        s,
        StatusCode::BAD_REQUEST,
        "bad_request",
        "PROJECT_UNBORN",
    );
    assert!(
        b["details"]["suggestedFix"]
            .as_str()
            .unwrap()
            .contains("git commit")
    );
    let (s, b) = d.add(json!({ "path": p(&dir), "projectId": "a/b" })).await;
    expect(
        &b,
        s,
        StatusCode::BAD_REQUEST,
        "bad_request",
        "INVALID_PROJECT_ID",
    );
    let (s, b) = d
        .add(json!({ "path": p(&dir), "name": "x".repeat(101) }))
        .await;
    expect(
        &b,
        s,
        StatusCode::BAD_REQUEST,
        "bad_request",
        "DISPLAY_NAME_TOO_LONG",
    );
    let (s, b) = d.add(json!({ "path": p(&dir), "asWorkspace": true })).await;
    expect(
        &b,
        s,
        StatusCode::BAD_REQUEST,
        "bad_request",
        "NOT_SUPPORTED",
    );
    let (s, b) = d
        .json(reqwest::Method::GET, "/projects/bad..id", None)
        .await;
    expect(
        &b,
        s,
        StatusCode::BAD_REQUEST,
        "bad_request",
        "INVALID_PROJECT_ID",
    );

    // Nothing above registered anything.
    let (_, body) = d.json(reqwest::Method::GET, "/projects", None).await;
    assert_eq!(body["projects"], json!([]));

    // Duplicates: the same folder, also spelled differently.
    let (s, _) = d.add(json!({ "path": p(&dir) })).await;
    assert_eq!(s, StatusCode::CREATED);
    for spelling in [
        p(&dir),
        format!("{}/sub/..", p(&dir)),
        format!("{}/.", p(&dir)),
    ] {
        let (s, b) = d.add(json!({ "path": spelling })).await;
        expect(
            &b,
            s,
            StatusCode::CONFLICT,
            "conflict",
            "PATH_ALREADY_REGISTERED",
        );
        assert_eq!(b["details"]["existingProjectId"], "app");
        assert_eq!(b["details"]["suggestedProjectId"], "app1");
    }

    // An explicit id already used for another folder is a conflict...
    let other_parent = work.path().join("elsewhere");
    let other = repo(&other_parent, "app", false);
    let (s, b) = d
        .add(json!({ "path": p(&other), "projectId": "app" }))
        .await;
    expect(
        &b,
        s,
        StatusCode::CONFLICT,
        "conflict",
        "ID_ALREADY_REGISTERED",
    );
    // ...but a derived one moves to the next free id.
    let (s, b) = d.add(json!({ "path": p(&other) })).await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    assert_eq!(b["project"]["id"], "app1");

    d.stop().await;
}

#[tokio::test]
async fn read_time_facts_and_session_prefixes() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();

    // Default branch from the cached remote HEAD only.
    let dir = repo(work.path(), "branchy", false);
    git(
        &dir,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/trunk",
        ],
    );
    let (_, body) = d.add(json!({ "path": p(&dir) })).await;
    assert_eq!(body["project"]["defaultBranch"], "trunk");

    // Two ids sharing their first 12 characters get distinct prefixes.
    let a = repo(work.path(), "orch-setup-test", false);
    let b = repo(work.path(), "orch-setup-test2", false);
    d.add(json!({ "path": p(&a) })).await;
    d.add(json!({ "path": p(&b) })).await;
    let (_, body) = d.json(reqwest::Method::GET, "/projects", None).await;
    let prefix = |id: &str| {
        body["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .unwrap()["sessionPrefix"]
            .clone()
    };
    assert_eq!(prefix("orch-setup-test"), "orch-setup-t");
    assert_eq!(prefix("orch-setup-test2"), "orch-setup-test2");

    // A deleted folder is reported, not dropped.
    std::fs::remove_dir_all(&a).unwrap();
    let (_, body) = d.json(reqwest::Method::GET, "/projects", None).await;
    let missing = body["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "orch-setup-test")
        .unwrap()["folderMissing"]
        .clone();
    assert_eq!(missing, true);
    let (_, body) = d
        .json(reqwest::Method::GET, "/projects/orch-setup-test", None)
        .await;
    assert_eq!(body["project"]["folderMissing"], true);
    assert_eq!(body["project"]["defaultBranch"], "auto");

    d.stop().await;
}

// ── Event stream ────────────────────────────────────────────────────────────

#[derive(Debug, Default)]
struct Frame {
    id: Option<String>,
    event: Option<String>,
    data: String,
}

struct Sse {
    res: reqwest::Response,
    buf: String,
}

impl Sse {
    async fn open(d: &Daemon, query: &str, last_event_id: Option<&str>) -> (Self, String) {
        let mut req = d.req(reqwest::Method::GET, &format!("/events{query}"));
        if let Some(id) = last_event_id {
            req = req.header("Last-Event-ID", id);
        }
        let res = req.send().await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(
            res.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/event-stream"),
            "content type"
        );
        let after = res.headers()["x-orc-event-after"]
            .to_str()
            .unwrap()
            .to_string();
        (
            Self {
                res,
                buf: String::new(),
            },
            after,
        )
    }

    /// The next frame that is not a heartbeat.
    async fn next(&mut self) -> Frame {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(end) = self.buf.find("\n\n") {
                    let raw: String = self.buf.drain(..end + 2).collect();
                    let mut frame = Frame::default();
                    for line in raw.lines() {
                        if let Some(v) = line
                            .strip_prefix("id: ")
                            .or_else(|| line.strip_prefix("id:"))
                        {
                            frame.id = Some(v.to_string());
                        } else if let Some(v) = line
                            .strip_prefix("event: ")
                            .or_else(|| line.strip_prefix("event:"))
                        {
                            frame.event = Some(v.to_string());
                        } else if let Some(v) = line
                            .strip_prefix("data: ")
                            .or_else(|| line.strip_prefix("data:"))
                        {
                            frame.data.push_str(v);
                        }
                    }
                    if frame.event.as_deref() == Some("heartbeat")
                        || (frame.event.is_none() && frame.data.is_empty())
                    {
                        continue;
                    }
                    return frame;
                }
                let chunk = self.res.chunk().await.unwrap().expect("stream ended");
                self.buf.push_str(&String::from_utf8_lossy(&chunk));
            }
        })
        .await
        .expect("no frame within 5 seconds")
    }
}

#[tokio::test]
async fn event_stream_cursor_live_and_replay() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let dir = repo(work.path(), "evented", false);

    // Starting at the head: a cursor frame first, then live changes.
    let (mut head, after) = Sse::open(&d, "?after=latest", None).await;
    assert_eq!(after, "0");
    let cursor = head.next().await;
    assert_eq!(cursor.event.as_deref(), Some("cursor"));
    assert_eq!(cursor.id.as_deref(), Some("0"));

    let (s, _) = d.add(json!({ "path": p(&dir) })).await;
    assert_eq!(s, StatusCode::CREATED);
    let created = head.next().await;
    assert_eq!(created.event.as_deref(), Some("project_created"));
    assert_eq!(created.id.as_deref(), Some("1"));
    let data: Value = serde_json::from_str(&created.data).unwrap();
    assert_eq!(data["seq"], 1);
    assert_eq!(data["type"], "project_created");
    assert_eq!(data["projectId"], "evented");
    assert_eq!(data["payload"]["projectId"], "evented");
    assert!(data["createdAt"].is_string());
    assert!(data.get("sessionId").is_none());

    d.json(reqwest::Method::DELETE, "/projects/evented", None)
        .await;
    let removed = head.next().await;
    assert_eq!(removed.event.as_deref(), Some("project_removed"));
    assert_eq!(removed.id.as_deref(), Some("2"));

    // From zero: the whole history, in order, no cursor frame.
    let (mut all, after) = Sse::open(&d, "?after=0", None).await;
    assert_eq!(after, "0");
    assert_eq!(all.next().await.id.as_deref(), Some("1"));
    assert_eq!(all.next().await.id.as_deref(), Some("2"));

    // A reconnect's Last-Event-ID resumes after it, even with ?after=latest.
    let (mut resumed, after) = Sse::open(&d, "?after=latest", Some("1")).await;
    assert_eq!(after, "1");
    let next = resumed.next().await;
    assert_eq!(next.event.as_deref(), Some("project_removed"));

    // A cursor past the head (a replaced database) starts at the head.
    let (_, after) = Sse::open(&d, "?after=999", None).await;
    assert_eq!(after, "2");

    let (status, body) = d.json(reqwest::Method::GET, "/events?after=-1", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "INVALID_AFTER");

    // The stream is behind the token like everything else.
    let res = d
        .client
        .get(format!("{}/events", d.base))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    drop((head, all, resumed));
    d.stop().await;
}

#[tokio::test]
async fn shutdown_ends_open_event_streams() {
    let d = Daemon::start().await;
    let (mut stream, _) = Sse::open(&d, "?after=latest", None).await;
    assert_eq!(stream.next().await.event.as_deref(), Some("cursor"));

    // The stream stays open; stopping must not wait on it.
    tokio::time::timeout(Duration::from_secs(5), d.stop())
        .await
        .expect("shutdown hung on an open event stream");

    // And the client sees its stream end.
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match stream.res.chunk().await {
                Ok(Some(_)) => continue,
                _ => return,
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "the stream did not end");
}

// ── Chat sessions (scripted ACP agent) ─────────────────────────────────────

/// A repository at `parent/name`, added as a project; returns its id.
async fn project(d: &Daemon, parent: &Path, name: &str) -> String {
    let dir = repo(parent, name, false);
    let (status, body) = d.add(json!({ "path": p(&dir) })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["project"]["id"].as_str().unwrap().to_string()
}

async fn spawn_chat(d: &Daemon, project: &str, prompt: &str) -> String {
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions",
            Some(json!({ "projectId": project, "prompt": prompt })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["session"]["id"].as_str().unwrap().to_string()
}

async fn conversation(d: &Daemon, sid: &str) -> Value {
    let (status, body) = d
        .json(
            reqwest::Method::GET,
            &format!("/sessions/{sid}/conversation"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn session(d: &Daemon, sid: &str) -> Value {
    let (status, body) = d
        .json(reqwest::Method::GET, &format!("/sessions/{sid}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["session"].clone()
}

/// An ended chat, once the daemon has dealt with its worktree, which it does
/// after answering (10 s at most).
async fn retired(d: &Daemon, sid: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let s = session(d, sid).await;
        if s["workspace"]["state"] != "ready" {
            return s;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for the worktree of {sid}: {s:#}"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

/// Polls the conversation until `done` holds (10 s at most).
async fn wait_for(d: &Daemon, sid: &str, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let conv = conversation(d, sid).await;
        if done(&conv) {
            return conv;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}: {conv:#}"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

fn turn_states(conv: &Value) -> Vec<String> {
    conv["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["state"].as_str().unwrap().to_string())
        .collect()
}

fn texts(conv: &Value, role: &str) -> Vec<String> {
    conv["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == role)
        .map(|m| m["text"].as_str().unwrap().to_string())
        .collect()
}

fn activities<'a>(conv: &'a Value, kind: &str) -> Vec<&'a Value> {
    conv["activities"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["activityKind"] == kind)
        .collect()
}

fn all_done(conv: &Value, n: usize) -> bool {
    let states = turn_states(conv);
    states.len() == n && states.iter().all(|s| s != "queued" && s != "running")
}

/// A new chat is answered before its worktree exists, showing its first
/// message; a worktree that cannot be made fails that message on the chat.
#[tokio::test]
async fn a_new_chat_answers_before_its_worktree_is_ready() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "gone").await;
    // No longer a repository: the worktree cannot be made.
    std::fs::remove_dir_all(work.path().join("gone").join(".git")).unwrap();

    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions",
            Some(json!({ "projectId": project_id, "prompt": "hello there" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["session"]["workspace"]["state"], "preparing");
    let sid = body["session"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        texts(&conversation(&d, &sid).await, "user"),
        ["hello there"]
    );

    let conv = wait_for(&d, &sid, "the failed first turn", |c| all_done(c, 1)).await;
    assert_eq!(turn_states(&conv), ["failed"]);
    let s = session(&d, &sid).await;
    assert_ne!(s["workspace"]["state"], "preparing", "{s:#}");
    assert_eq!(s["isTerminated"], false);

    // Ending it still works without an agent.
    let (status, body) = d
        .json(reqwest::Method::DELETE, &format!("/sessions/{sid}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(session(&d, &sid).await["isTerminated"], true);
    d.stop().await;
}

#[tokio::test]
async fn chat_round_trip() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "chatty").await;

    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions",
            Some(json!({ "projectId": project_id, "prompt": "hello there" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["promptBytes"], 11);
    assert_eq!(body["systemPromptBytes"], 0);
    let s = &body["session"];
    let sid = s["id"].as_str().unwrap().to_string();
    assert_eq!(sid, "chatty-1", "<session prefix>-<number>");
    assert_eq!(s["projectId"], project_id);
    assert_eq!(s["mode"], "chat");
    assert_eq!(s["kind"], "worker");
    assert_eq!(s["harness"], "claude-code");
    assert_eq!(s["isTerminated"], false);
    for key in [
        "needsResume",
        "autoReviewEnabled",
        "outputType",
        "createdAt",
        "updatedAt",
        "isPinned",
        "prs",
        "statusReadiness",
        "kanbanColumn",
        "displayStatus",
        "lastEventAt",
    ] {
        assert!(s.get(key).is_some(), "session view is missing {key}");
    }

    let conv = wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;
    assert_eq!(turn_states(&conv), ["completed"]);
    assert_eq!(texts(&conv, "user"), ["hello there"]);
    assert_eq!(texts(&conv, "assistant"), ["You said: hello there."]);
    assert!(
        conv["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["streaming"] == false && m["kind"] == "message")
    );
    let thinking = activities(&conv, "reasoning");
    assert_eq!(thinking.len(), 1);
    assert_eq!(thinking[0]["status"], "completed");
    assert_eq!(thinking[0]["detail"]["text"], "Thinking about it");
    let read = activities(&conv, "mcp_tool");
    assert_eq!(read.len(), 1, "a read tool is an mcp_tool, as in Go");
    assert_eq!(read[0]["summary"], "Read README.md");
    assert_eq!(read[0]["status"], "completed");
    assert!(read[0]["providerItemId"].is_string());
    assert_eq!(conv["controller"], "ready");
    assert_eq!(conv["conversationId"], sid);
    let max_seq = conv["messages"]
        .as_array()
        .unwrap()
        .iter()
        .chain(conv["activities"].as_array().unwrap())
        .chain(conv["turns"].as_array().unwrap())
        .map(|x| {
            x.get("sequence")
                .or(x.get("anchorSequence"))
                .unwrap()
                .as_i64()
                .unwrap()
        })
        .max()
        .unwrap();
    assert_eq!(conv["latestSequence"], max_seq);

    let s = session(&d, &sid).await;
    assert_eq!(
        s["displayName"], "Fake: hello there",
        "the agent's title names the chat"
    );
    assert_eq!(s["status"], "idle");
    assert_eq!(s["displayStatus"], "Idle");
    assert_eq!(s["activity"]["state"], "idle");
    assert_eq!(s["provisionState"], "ready");

    // Follow-ups queue in order; a repeated clientMessageId is not sent twice.
    let send = |text: &str, cid: &str| {
        d.json(
            reqwest::Method::POST,
            format!("/sessions/{sid}/conversation/messages"),
            Some(json!({ "text": text, "clientMessageId": cid })),
        )
    };
    let (status, first) = send("second", "c-1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{first}");
    assert_eq!(first["duplicate"], false);
    assert_eq!(first["state"], "queued");
    let (_, again) = send("second", "c-1").await;
    assert_eq!(again["duplicate"], true);
    assert_eq!(again["turnId"], first["turnId"]);
    let (status, _) = send("third", "c-2").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "three turns", |c| all_done(c, 3)).await;
    assert_eq!(turn_states(&conv), ["completed", "completed", "completed"]);
    assert_eq!(texts(&conv, "user"), ["hello there", "second", "third"]);
    assert_eq!(texts(&conv, "assistant")[2], "You said: third.");

    // A second chat in the project gets the next number; the list is newest first.
    let other = spawn_chat(&d, &project_id, "again").await;
    assert_eq!(other, "chatty-2");
    let (_, list) = d
        .json(
            reqwest::Method::GET,
            &format!("/sessions?project={project_id}"),
            None,
        )
        .await;
    let ids: Vec<_> = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["chatty-2", "chatty-1"]);

    // The change stream announces chats the Go way.
    let (mut stream, _) = Sse::open(&d, "?after=0", None).await;
    let mut seen = Vec::new();
    while seen.len() < 4 {
        let frame = stream.next().await;
        let data: Value = serde_json::from_str(&frame.data).unwrap();
        if data["sessionId"] == sid {
            seen.push(data);
        }
    }
    assert_eq!(seen[0]["type"], "session_created");
    assert_eq!(seen[0]["projectId"], project_id);
    let update = seen
        .iter()
        .find(|e| e["type"] == "session_updated")
        .unwrap();
    assert_eq!(update["payload"]["conversationId"], sid);
    assert!(update["payload"]["activity"].is_string());
    assert_eq!(update["payload"]["isTerminated"], false);
    drop(stream);
    d.stop().await;
}

#[tokio::test]
async fn a_message_carries_pasted_images() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "pics").await;
    let sid = spawn_chat(&d, &project_id, "hello").await;
    wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;

    let post = |body: Value| {
        d.json(
            reqwest::Method::POST,
            format!("/sessions/{sid}/conversation/messages"),
            Some(body),
        )
    };
    // A screenshot alone is a message; the agent gets it as an image block.
    let png = json!({ "mimeType": "image/png", "data": "iVBORw0KGgo=" });
    let (status, body) = post(json!({ "text": "", "attachments": [png] })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let (status, _) = post(json!({
        "text": "and these",
        "attachments": [{ "mimeType": "image/jpeg", "data": "/9j/" }, png],
    }))
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the image turns", |c| all_done(c, 3)).await;
    let replies = texts(&conv, "assistant");
    assert_eq!(replies[1], "You said:  [image/png].");
    assert_eq!(replies[2], "You said: and these [image/jpeg] [image/png].");

    // The conversation names each message's images; their data comes on its own.
    let users: Vec<&Value> = conv["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .collect();
    assert!(users[0].get("content").is_none(), "no images, no content");
    assert_eq!(
        users[2]["content"],
        json!([{ "type": "image", "mimeType": "image/jpeg" }, { "type": "image", "mimeType": "image/png" }])
    );
    let mid = users[2]["id"].as_str().unwrap();
    let image = |i: u32| {
        d.json(
            reqwest::Method::GET,
            format!("/sessions/{sid}/conversation/messages/{mid}/images/{i}"),
            None,
        )
    };
    let (status, body) = image(0).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "mimeType": "image/jpeg", "data": "/9j/" }));
    let (status, body) = image(2).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::NOT_FOUND, Some("ATTACHMENT_NOT_FOUND"))
    );

    // What an agent would not take is refused before a turn is queued.
    for (attachments, code) in [
        (
            json!([{ "mimeType": "image/tiff", "data": "AAAA" }]),
            "UNSUPPORTED_ATTACHMENT_TYPE",
        ),
        (
            json!([{ "mimeType": "image/png", "data": "" }]),
            "INVALID_ATTACHMENT_DATA",
        ),
        (
            json!([{ "mimeType": "image/png", "data": "not base64!" }]),
            "INVALID_ATTACHMENT_DATA",
        ),
        (json!(vec![png.clone(); 11]), "TOO_MANY_ATTACHMENTS"),
        (
            json!([{ "mimeType": "image/png", "data": "A".repeat(5 * 1024 * 1024 + 4) }]),
            "ATTACHMENT_TOO_LARGE",
        ),
    ] {
        let (status, body) = post(json!({ "text": "x", "attachments": attachments })).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::BAD_REQUEST, Some(code))
        );
    }
    assert_eq!(turn_states(&conversation(&d, &sid).await).len(), 3);
    d.stop().await;
}

#[tokio::test]
async fn a_turn_reports_the_files_its_edits_changed() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "editor").await;
    let sid = spawn_chat(&d, &project_id, "make 3 edits").await;

    let conv = wait_for(&d, &sid, "the editing turn", |c| all_done(c, 1)).await;
    assert_eq!(turn_states(&conv), ["completed"]);
    let files = conv["turns"][0]["diff"]["files"]
        .as_array()
        .expect("a turn diff")
        .clone();
    let summary: Vec<(String, &str, u64, u64)> = files
        .iter()
        .map(|f| {
            let path = f["path"].as_str().unwrap().replace('\\', "/");
            let name = path.rsplit('/').next().unwrap().to_string();
            (
                name,
                f["status"].as_str().unwrap(),
                f["additions"].as_u64().unwrap(),
                f["deletions"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("module_1.rs".to_string(), "added", 1, 0),
            ("module_2.rs".to_string(), "modified", 2, 1),
            ("module_3.rs".to_string(), "modified", 3, 1),
        ]
    );
    let edits = activities(&conv, "file_change");
    assert_eq!(edits.len(), 3);
    assert_eq!(
        edits[1]["detail"]["diff"][0]["additions"], 2,
        "each edit keeps its own counts"
    );
    assert!(
        edits[1]["detail"].get("edits").is_none(),
        "the snapshot leaves the edit text out"
    );

    // One file's edits, with their text, by its path relative to the worktree.
    let turn_id = conv["turns"][0]["id"].as_str().unwrap().to_string();
    let (status, diff) = d
        .json(
            reqwest::Method::GET,
            format!("/sessions/{sid}/conversation/file-diff?path=src/module_2.rs&turnId={turn_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{diff}");
    let file_edits = diff["edits"].as_array().expect("edits");
    assert_eq!(file_edits.len(), 1, "{diff}");
    assert_eq!(file_edits[0]["status"], "modified");
    assert_eq!(file_edits[0]["oldText"], "// old\nfn keep() {}\n");
    assert_eq!(
        file_edits[0]["newText"],
        "fn keep() {}\npub fn f0() {}\npub fn f1() {}\n"
    );
    assert_eq!(file_edits[0]["activityId"], edits[1]["id"]);
    let (status, body) = d
        .json(
            reqwest::Method::GET,
            format!("/sessions/{sid}/conversation/file-diff?path="),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _) = d
        .json(
            reqwest::Method::GET,
            "/sessions/nope/conversation/file-diff?path=a.rs",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A turn without an edit reports no diff.
    assert_eq!(send(&d, &sid, "hello").await, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the second turn", |c| all_done(c, 2)).await;
    assert!(
        conv["turns"][1].get("diff").is_none(),
        "{}",
        conv["turns"][1]
    );
    assert_eq!(
        conv["turns"][0]["diff"]["files"].as_array().map(Vec::len),
        Some(3)
    );
    d.stop().await;
}

#[tokio::test]
async fn approvals_interrupt_errors_and_ending_a_chat() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "careful").await;
    let sid = spawn_chat(&d, &project_id, "ask permission first").await;
    let path = |rest: &str| format!("/sessions/{sid}/conversation{rest}");

    let conv = wait_for(&d, &sid, "an approval", |c| {
        activities(c, "approval")
            .iter()
            .any(|a| a["status"] == "pending")
    })
    .await;
    let approval = activities(&conv, "approval")[0].clone();
    assert_eq!(approval["summary"], "Edit README.md");
    assert_eq!(
        approval["detail"]["options"][0],
        json!({ "id": "allow", "name": "Allow", "kind": "allow_once" })
    );
    let request_id = approval["requestId"].as_str().unwrap().to_string();
    let s = session(&d, &sid).await;
    assert_eq!(s["status"], "needs_input");
    assert_eq!(s["displayStatus"], "Needs input");
    assert_eq!(conv["controller"], "busy");

    let resolve = |rid: &str, body: Value| {
        d.json(
            reqwest::Method::POST,
            path(&format!("/approvals/{rid}/resolve")),
            Some(body),
        )
    };
    let (status, body) = resolve(&request_id, json!({})).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("CHAT_DECISION_REQUIRED"))
    );
    let (status, body) = resolve(&request_id, json!({ "decisionId": "nope" })).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("CHAT_DECISION_NOT_OFFERED"))
    );
    let (status, body) = resolve("req-unknown", json!({ "decisionId": "allow" })).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("CHAT_REQUEST_NOT_PENDING"))
    );
    let (status, _) = resolve(&request_id, json!({ "decisionId": "allow" })).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let conv = wait_for(&d, &sid, "the approved turn", |c| all_done(c, 1)).await;
    assert_eq!(turn_states(&conv), ["completed"]);
    let approval = activities(&conv, "approval")[0];
    assert_eq!(approval["status"], "resolved");
    assert_eq!(approval["detail"]["decision"], "allow");
    let edit = activities(&conv, "file_change");
    assert_eq!(edit.len(), 1, "an edit tool is a file_change");
    assert_eq!(edit[0]["status"], "completed");
    assert_eq!(texts(&conv, "assistant"), ["Edited README.md."]);

    // Interrupt a streaming turn.
    let send = |text: &str| {
        d.json(
            reqwest::Method::POST,
            path("/messages"),
            Some(json!({ "text": text })),
        )
    };
    send("go slow").await;
    wait_for(&d, &sid, "streaming", |c| {
        texts(c, "assistant").iter().any(|t| t.contains("tick"))
    })
    .await;
    let (status, body) = d
        .json(reqwest::Method::POST, &path("/interrupt"), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let conv = wait_for(&d, &sid, "the interrupted turn", |c| all_done(c, 2)).await;
    assert_eq!(turn_states(&conv)[1], "interrupted");
    assert!(
        conv["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["streaming"] == false)
    );
    let (status, body) = d
        .json(reqwest::Method::POST, &path("/interrupt"), None)
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("CHAT_NO_ACTIVE_TURN"))
    );

    // An agent error fails the turn and is reported on the session.
    send("please fail").await;
    let conv = wait_for(&d, &sid, "the failed turn", |c| all_done(c, 3)).await;
    let failed = &conv["turns"][2];
    assert_eq!(failed["state"], "failed");
    assert!(
        failed["errorMessage"]
            .as_str()
            .unwrap()
            .contains("failed on purpose"),
        "{failed}"
    );
    assert!(
        session(&d, &sid).await["lastTurnError"]
            .as_str()
            .unwrap()
            .contains("failed on purpose")
    );

    let (status, body) = send("   ").await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("CHAT_MESSAGE_EMPTY"))
    );

    // Ending the chat.
    let (status, body) = d
        .json(reqwest::Method::DELETE, &format!("/sessions/{sid}"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "ok": true, "sessionId": sid }));
    let s = session(&d, &sid).await;
    assert_eq!(s["isTerminated"], true);
    assert_eq!(s["status"], "terminated");
    assert_eq!(s["kanbanColumn"], "archive");
    let (status, body) = send("hello?").await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("SESSION_TERMINATED"))
    );
    assert_eq!(conversation(&d, &sid).await["controller"], "stopped");
    d.stop().await;
}

#[tokio::test]
async fn crashes_start_failures_and_bad_requests() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "fragile").await;

    // The agent dies mid-turn.
    let sid = spawn_chat(&d, &project_id, "now exit").await;
    let conv = wait_for(&d, &sid, "the crashed turn", |c| all_done(c, 1)).await;
    assert_eq!(conv["turns"][0]["state"], "failed");
    assert_eq!(conv["turns"][0]["failureCode"], "AGENT_EXITED");
    assert_eq!(session(&d, &sid).await["status"], "exited");
    assert_eq!(conversation(&d, &sid).await["controller"], "hibernated");
    // Interrupting or answering needs a running agent...
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            format!("/sessions/{sid}/conversation/interrupt"),
            None,
        )
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("CHAT_DRIVER_UNAVAILABLE"))
    );
    // ...but a message starts it again and resumes the conversation.
    let (status, _) = d
        .json(
            reqwest::Method::POST,
            format!("/sessions/{sid}/conversation/messages"),
            Some(json!({ "text": "still there?" })),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the resumed turn", |c| all_done(c, 2)).await;
    assert_eq!(turn_states(&conv), ["failed", "completed"]);
    assert_eq!(
        texts(&conv, "assistant").last().unwrap(),
        "(resumed) You said: still there?."
    );
    assert!(
        activities(&conv, "system").is_empty(),
        "resumed, not started over"
    );
    assert_eq!(session(&d, &sid).await["status"], "idle");

    // Spawn validation.
    let spawn = |body: Value| d.json(reqwest::Method::POST, "/sessions", Some(body));
    let (status, body) = spawn(json!({})).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("PROJECT_ID_REQUIRED"))
    );
    let (status, body) = spawn(json!({ "projectId": "nope" })).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::NOT_FOUND, Some("PROJECT_NOT_FOUND"))
    );
    let (status, body) = spawn(json!({ "projectId": project_id, "harness": "codex" })).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("UNKNOWN_HARNESS"))
    );
    let (status, body) = spawn(json!({ "projectId": project_id, "mode": "tui" })).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("MODE_NOT_SUPPORTED"))
    );
    let (status, body) = d.json(reqwest::Method::GET, "/sessions/nope", None).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::NOT_FOUND, Some("SESSION_NOT_FOUND"))
    );

    // A named chat keeps its name over the agent's suggestion.
    let (_, body) =
        spawn(json!({ "projectId": project_id, "prompt": "name me", "displayName": "My chat" }))
            .await;
    let named = body["session"]["id"].as_str().unwrap().to_string();
    wait_for(&d, &named, "the named chat", |c| all_done(c, 1)).await;
    assert_eq!(session(&d, &named).await["displayName"], "My chat");

    // Removing the project ends its chats.
    let idle = spawn_chat(&d, &project_id, "hi").await;
    wait_for(&d, &idle, "the idle chat", |c| all_done(c, 1)).await;
    let (status, _) = d
        .json(
            reqwest::Method::DELETE,
            &format!("/projects/{project_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(session(&d, &idle).await["isTerminated"], true);
    d.stop().await;

    // An agent that cannot start: the chat says why, and its first turn fails.
    let home = tempfile::tempdir().unwrap();
    let broken = AgentSettings {
        acp_command: Some(work.path().join("no-such-agent")),
        ..Default::default()
    };
    let d = Daemon::start_in(home.path().join("orcd"), broken).await;
    let project_id = project(&d, work.path(), "unlucky").await;
    let sid = spawn_chat(&d, &project_id, "hello").await;
    let conv = wait_for(&d, &sid, "the failed start", |c| all_done(c, 1)).await;
    assert_eq!(conv["turns"][0]["failureCode"], "AGENT_START_FAILED");
    let s = session(&d, &sid).await;
    assert_eq!(s["provisionState"], "failed");
    assert!(
        s["provisionError"]
            .as_str()
            .unwrap()
            .contains("Could not start"),
        "{s}"
    );
    d.stop().await;
}

/// A chat that was streaming when the daemon stopped, seen by a new daemon on
/// the same home. `prepare` runs between the two (to change what the fake
/// agent will find in the chat's worktree).
async fn restarted_chat(
    name: &str,
    prepare: impl FnOnce(&Path),
) -> (Daemon, String, String, tempfile::TempDir, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), fake_agent()).await;
    let project_id = project(&d, work.path(), name).await;
    let sid = spawn_chat(&d, &project_id, "stay slow").await;
    wait_for(&d, &sid, "streaming", |c| {
        texts(c, "assistant").iter().any(|t| t.contains("tick"))
    })
    .await;
    let workspace = session(&d, &sid).await["workspacePath"]
        .as_str()
        .expect("the chat's worktree")
        .to_string();
    d.stop().await;
    prepare(Path::new(&workspace));
    let d = Daemon::start_in(home.path().join("orcd"), fake_agent()).await;
    (d, project_id, sid, home, work)
}

async fn send(d: &Daemon, sid: &str, text: &str) -> StatusCode {
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            format!("/sessions/{sid}/conversation/messages"),
            Some(json!({ "text": text })),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    status
}

#[tokio::test]
async fn marking_a_chat_done_and_reopening_it() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "finishing").await;
    let sid = spawn_chat(&d, &project_id, "hello").await;
    wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;
    let done = format!("/sessions/{sid}/done");

    let (status, body) = d.json(reqwest::Method::POST, &done, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["session"]["status"], "done");
    assert_eq!(body["session"]["displayStatus"], "Archived");
    let at = body["session"]["doneAt"].clone();
    assert!(at.is_string(), "{body}");
    // Marking it again keeps the first mark.
    let (_, body) = d.json(reqwest::Method::POST, &done, None).await;
    assert_eq!(body["session"]["doneAt"], at);

    // Reopening by hand.
    let (status, body) = d.json(reqwest::Method::DELETE, &done, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["session"]["status"], "idle");
    assert!(body["session"].get("doneAt").is_none(), "{body}");

    // A message reopens it too.
    d.json(reqwest::Method::POST, &done, None).await;
    send(&d, &sid, "one more thing").await;
    assert!(session(&d, &sid).await.get("doneAt").is_none());
    wait_for(&d, &sid, "the second turn", |c| all_done(c, 2)).await;
    assert_eq!(session(&d, &sid).await["status"], "idle");

    // An ended chat cannot be marked done.
    d.json(reqwest::Method::DELETE, &format!("/sessions/{sid}"), None)
        .await;
    let (status, body) = d.json(reqwest::Method::POST, &done, None).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("SESSION_TERMINATED"))
    );
    let (status, body) = d
        .json(reqwest::Method::POST, "/sessions/nope-1/done", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    d.stop().await;
}

#[tokio::test]
async fn finishing_a_chat_schedules_its_end_and_can_be_taken_back() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "finishing-later").await;
    let sid = spawn_chat(&d, &project_id, "hello").await;
    wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;
    let finish = format!("/sessions/{sid}/finish");

    let before = chrono::Utc::now();
    let (status, body) = d.json(reqwest::Method::POST, &finish, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["session"]["status"], "done");
    assert_eq!(body["session"]["displayStatus"], "Done");
    assert_eq!(body["session"]["isTerminated"], false, "nothing ends yet");
    let at = body["session"]["endsAt"].clone();
    let ends: chrono::DateTime<chrono::Utc> = at.as_str().expect("endsAt").parse().unwrap();
    let delay = ends - before;
    assert!(
        delay > chrono::TimeDelta::hours(11)
            && delay <= chrono::TimeDelta::hours(12) + chrono::TimeDelta::minutes(1),
        "ends in about 12 hours: {body}"
    );
    // Finishing it again keeps the first time.
    let (_, body) = d.json(reqwest::Method::POST, &finish, None).await;
    assert_eq!(body["session"]["endsAt"], at);

    // Taking it back.
    let (status, body) = d.json(reqwest::Method::DELETE, &finish, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["session"]["status"], "idle");
    assert!(body["session"].get("endsAt").is_none(), "{body}");

    // Archived and done are exclusive: finishing an archived chat unarchives
    // it, so taking it back leaves it open; archiving calls off the end.
    let done = format!("/sessions/{sid}/done");
    d.json(reqwest::Method::POST, &done, None).await;
    let (_, body) = d.json(reqwest::Method::POST, &finish, None).await;
    assert!(body["session"].get("doneAt").is_none(), "{body}");
    assert!(body["session"]["endsAt"].is_string(), "{body}");
    let (_, body) = d.json(reqwest::Method::DELETE, &finish, None).await;
    assert_eq!(body["session"]["status"], "idle", "{body}");
    d.json(reqwest::Method::POST, &finish, None).await;
    let (_, body) = d.json(reqwest::Method::POST, &done, None).await;
    assert!(body["session"].get("endsAt").is_none(), "{body}");
    assert_eq!(body["session"]["displayStatus"], "Archived", "{body}");
    d.json(reqwest::Method::DELETE, &done, None).await;

    // A message takes it back too.
    d.json(reqwest::Method::POST, &finish, None).await;
    send(&d, &sid, "one more thing").await;
    assert!(session(&d, &sid).await.get("endsAt").is_none());
    wait_for(&d, &sid, "the second turn", |c| all_done(c, 2)).await;

    // An ended chat cannot be finished.
    d.json(reqwest::Method::DELETE, &format!("/sessions/{sid}"), None)
        .await;
    let (status, body) = d.json(reqwest::Method::POST, &finish, None).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("SESSION_TERMINATED"))
    );
    d.stop().await;
}

#[tokio::test]
async fn a_restart_hibernates_chats_and_a_message_resumes_them() {
    let (d, project_id, sid, _home, _work) = restarted_chat("restarty", |_| {}).await;

    let conv = conversation(&d, &sid).await;
    assert_eq!(turn_states(&conv), ["interrupted"]);
    assert_eq!(conv["turns"][0]["failureCode"], "DAEMON_RESTARTED");
    assert_eq!(conv["controller"], "hibernated");
    let s = session(&d, &sid).await;
    assert_eq!(s["status"], "idle");
    assert!(s["hibernatedAt"].is_string(), "{s}");

    // Two messages at once: one agent starts, resumes, and runs both in order.
    let (a, b) = tokio::join!(send(&d, &sid, "are you back?"), send(&d, &sid, "and again"));
    assert_eq!((a, b), (StatusCode::ACCEPTED, StatusCode::ACCEPTED));
    let conv = wait_for(&d, &sid, "both resumed turns", |c| all_done(c, 3)).await;
    assert_eq!(
        turn_states(&conv),
        ["interrupted", "completed", "completed"]
    );
    let replies = texts(&conv, "assistant");
    let mut resumed: Vec<&String> = replies
        .iter()
        .filter(|t| t.starts_with("(resumed)"))
        .collect();
    resumed.sort();
    assert_eq!(
        resumed,
        [
            "(resumed) You said: and again.",
            "(resumed) You said: are you back?."
        ]
    );
    assert!(
        activities(&conv, "system").is_empty(),
        "the agent had the conversation"
    );
    assert_eq!(conv["controller"], "ready");
    let s = session(&d, &sid).await;
    assert!(
        s.get("hibernatedAt").is_none(),
        "resuming clears the mark: {s}"
    );

    // A new chat works as usual.
    let fresh = spawn_chat(&d, &project_id, "hello").await;
    assert_eq!(fresh, "restarty-2");
    let conv = wait_for(&d, &fresh, "the new chat", |c| all_done(c, 1)).await;
    assert_eq!(texts(&conv, "assistant"), ["You said: hello."]);
    d.stop().await;
}

async fn spawn_plain_chat(d: &Daemon, body: Value) -> (StatusCode, Value) {
    let mut body = body;
    if body.get("kind").is_none() {
        body["kind"] = json!("chat");
    }
    d.json(reqwest::Method::POST, "/sessions", Some(body)).await
}

/// A plain chat needs no project: it runs in a folder of its own under the
/// daemon's home, its agent is told it is a chat, and it outlives a restart.
#[tokio::test]
async fn a_plain_chat_needs_no_project() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), fake_agent()).await;

    let (status, body) = spawn_plain_chat(&d, json!({ "prompt": "hello there" })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let s = &body["session"];
    let sid = s["id"].as_str().unwrap().to_string();
    assert_eq!(sid, "chat-1");
    assert_eq!(s["projectId"], "");
    assert_eq!(s["workspace"]["kind"], "chat");
    assert_eq!(s["workspace"]["state"], "ready");
    assert!(s.get("branch").is_none(), "{s}");
    let folder = PathBuf::from(s["workspacePath"].as_str().unwrap());
    assert!(
        folder.ends_with(Path::new("chats").join("chat-1")),
        "{folder:?}"
    );
    assert!(folder.starts_with(home.path()), "{folder:?}");

    let conv = wait_for(&d, &sid, "the first reply", |c| all_done(c, 1)).await;
    assert_eq!(texts(&conv, "assistant"), ["You said: hello there."]);
    assert!(folder.is_dir(), "the chat's folder is made");
    assert_eq!(send(&d, &sid, "profile").await, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the profile turn", |c| all_done(c, 2)).await;
    assert_eq!(texts(&conv, "assistant").last().unwrap(), "profile: chat");

    // Listed with every other chat; numbered on its own.
    let (_, list) = d.json(reqwest::Method::GET, "/sessions", None).await;
    assert!(
        list["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == sid.as_str()),
        "{list}"
    );
    let (status, body) = spawn_plain_chat(&d, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["session"]["id"], "chat-2");

    // Ending a plain chat removes its folder.
    let second = PathBuf::from(body["session"]["workspacePath"].as_str().unwrap());
    let (status, body) = d
        .json(reqwest::Method::DELETE, "/sessions/chat-2", None)
        .await;
    assert!(status.is_success(), "{status}: {body}");
    let s = retired(&d, "chat-2").await;
    assert_eq!(s["workspace"]["state"], "removed");
    assert!(!second.exists(), "the chat's folder is removed");

    // A coding chat is not told it is a chat.
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "coder").await;
    let coder = spawn_chat(&d, &project_id, "profile").await;
    let conv = wait_for(&d, &coder, "the coder's profile", |c| all_done(c, 1)).await;
    assert_eq!(texts(&conv, "assistant"), ["profile: "]);

    // Only Claude Code can run without its coding tools, so far.
    let (status, body) = spawn_plain_chat(&d, json!({ "harness": "cursor" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "HARNESS_NOT_SUPPORTED");
    let (status, body) = spawn_plain_chat(&d, json!({ "kind": "nope" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // After a restart the chat resumes, still as a chat.
    d.stop().await;
    let d = Daemon::start_in(home.path().join("orcd"), fake_agent()).await;
    assert_eq!(send(&d, &sid, "are you back?").await, StatusCode::ACCEPTED);
    assert_eq!(send(&d, &sid, "profile").await, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the resumed turns", |c| all_done(c, 4)).await;
    let replies = texts(&conv, "assistant");
    assert_eq!(
        replies[replies.len() - 2..],
        ["(resumed) You said: are you back?.", "profile: chat"]
    );

    // A project prefixed `chat` skips the ids plain chats already have.
    let chatty = project(&d, work.path(), "chat").await;
    let coder = spawn_chat(&d, &chatty, "hello").await;
    assert_eq!(coder, "chat-3");
    d.stop().await;
}

#[tokio::test]
async fn a_chat_works_on_its_own_branch() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let dir = repo(work.path(), "branched", false);
    let (status, body) = d.add(json!({ "path": p(&dir) })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let project_id = body["project"]["id"].as_str().unwrap().to_string();
    let project_branch = git_out(&dir, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let project_head = git_out(&dir, &["rev-parse", "HEAD"]);

    let sid = spawn_chat(&d, &project_id, "hello").await;
    wait_for(&d, &sid, "the first chat", |c| all_done(c, 1)).await;
    let s = session(&d, &sid).await;
    let branch = format!("orchestrator/{sid}");
    assert_eq!(s["branch"], branch);
    assert_eq!(s["diffBaseSha"], project_head);
    assert_eq!(s["diffBaseRef"], format!("refs/heads/{project_branch}"));
    assert_eq!(s["workspace"]["kind"], "worktree");
    assert_eq!(s["workspace"]["state"], "ready");
    assert_eq!(s["workspace"]["path"], s["workspacePath"]);
    assert_eq!(s["workspace"]["base"]["ref"], s["diffBaseRef"]);
    assert_eq!(s["workspace"]["base"]["sha"], project_head);
    assert!(s["workspace"].get("note").is_none(), "{s}");
    let wt = PathBuf::from(s["workspacePath"].as_str().unwrap());
    assert!(
        wt.ends_with(Path::new(&project_id).join(&sid)),
        "{}",
        wt.display()
    );
    assert_eq!(git_out(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]), branch);
    assert_eq!(
        git_out(&dir, &["rev-parse", "--abbrev-ref", "HEAD"]),
        project_branch,
        "the project folder stays on its own branch"
    );

    // Uncommitted work is kept: ending the chat does not delete the folder.
    std::fs::write(wt.join("draft.txt"), "unsaved").unwrap();
    let (status, _) = d
        .json(reqwest::Method::DELETE, format!("/sessions/{sid}"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let ended = retired(&d, &sid).await;
    assert!(wt.join("draft.txt").is_file(), "the draft survives");
    assert!(branch_exists(&dir, &branch));
    assert_eq!(ended["workspace"]["state"], "kept");
    assert_eq!(ended["workspace"]["note"], "uncommitted changes");

    // A commit belongs to the user: the folder goes, the branch stays.
    let committed = spawn_chat(&d, &project_id, "hello again").await;
    wait_for(&d, &committed, "the committing chat", |c| all_done(c, 1)).await;
    let committed_session = session(&d, &committed).await;
    let committed_branch = committed_session["branch"].as_str().unwrap().to_string();
    let committed_wt = PathBuf::from(committed_session["workspacePath"].as_str().unwrap());
    std::fs::write(committed_wt.join("work.txt"), "saved").unwrap();
    git(&committed_wt, &["add", "work.txt"]);
    git(&committed_wt, &["commit", "-q", "-m", "work"]);
    let (status, _) = d
        .json(
            reqwest::Method::DELETE,
            format!("/sessions/{committed}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    retired(&d, &committed).await;
    assert!(!committed_wt.exists(), "a clean worktree is removed");
    assert!(
        branch_exists(&dir, &committed_branch),
        "commits stay on {committed_branch}"
    );
    assert_eq!(
        session(&d, &committed).await["workspace"]["state"],
        "removed"
    );
    assert_eq!(
        session(&d, &committed).await["workspace"]["note"],
        "The branch was kept"
    );

    // Nothing of the user's is left: the folder and the unused branch go.
    let clean = spawn_chat(&d, &project_id, "and once more").await;
    wait_for(&d, &clean, "the clean chat", |c| all_done(c, 1)).await;
    let clean_session = session(&d, &clean).await;
    let clean_branch = clean_session["branch"].as_str().unwrap().to_string();
    let clean_wt = PathBuf::from(clean_session["workspacePath"].as_str().unwrap());
    assert!(
        !clean_wt.join(".fake-acp-sessions").exists(),
        "the fake agent's bookkeeping stays out of the worktree"
    );
    let (status, _) = d
        .json(reqwest::Method::DELETE, format!("/sessions/{clean}"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let ended = retired(&d, &clean).await;
    assert!(!clean_wt.exists());
    assert!(!branch_exists(&dir, &clean_branch));
    assert_eq!(ended["workspace"]["state"], "removed");
    assert!(ended["workspace"].get("note").is_none(), "{ended}");
    assert_eq!(
        git_out(&dir, &["rev-parse", "--abbrev-ref", "HEAD"]),
        project_branch
    );
    d.stop().await;
}

#[tokio::test]
async fn resuming_through_session_load_drops_the_replay() {
    // This agent advertises session/load but not session/resume.
    let (d, _project, sid, _home, _work) = restarted_chat("loady", |repo| {
        let dir = fake_bookkeeping(repo);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("no-resume"), "").unwrap();
    })
    .await;
    send(&d, &sid, "remember me?").await;
    let conv = wait_for(&d, &sid, "the loaded turn", |c| all_done(c, 2)).await;
    let replies = texts(&conv, "assistant");
    assert_eq!(replies.last().unwrap(), "(resumed) You said: remember me?.");
    assert!(
        !replies.iter().any(|t| t.contains("REPLAYED")),
        "replayed history must not be recorded again: {replies:?}"
    );
    d.stop().await;
}

#[tokio::test]
async fn a_forgotten_conversation_starts_over_and_says_so() {
    // The agent no longer knows the conversation (resume answers -32002).
    let (d, _project, sid, _home, _work) = restarted_chat("forgetful", |repo| {
        std::fs::remove_file(fake_bookkeeping(repo).join("sessions")).unwrap()
    })
    .await;
    send(&d, &sid, "who are you?").await;
    let conv = wait_for(&d, &sid, "the fresh turn", |c| all_done(c, 2)).await;
    let note = activities(&conv, "system");
    assert_eq!(note.len(), 1, "{conv:#}");
    assert!(
        note[0]["summary"]
            .as_str()
            .unwrap()
            .contains("no longer had this conversation")
    );
    assert_eq!(
        texts(&conv, "assistant").last().unwrap(),
        "You said: who are you?."
    );
    // The note sits before the new turn's reply.
    let reply = conv["messages"].as_array().unwrap().last().unwrap();
    assert!(note[0]["sequence"].as_i64() < reply["sequence"].as_i64());
    d.stop().await;
}

// ── Agent process trees ─────────────────────────────────────────────────────

/// Whether a process with this id exists.
fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .expect("tasklist runs");
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .any(|word| word == pid.to_string())
    } else {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

async fn wait_until_dead(pid: u32, within: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    !alive(pid)
}

/// The pid in the fake agent's "child <pid>" reply.
fn child_pid(conv: &Value) -> u32 {
    let reply = texts(conv, "assistant").pop().expect("a reply");
    reply
        .strip_prefix("child ")
        .and_then(|pid| pid.parse().ok())
        .unwrap_or_else(|| panic!("no child pid in {reply:?}"))
}

#[tokio::test]
async fn ending_a_chat_ends_everything_its_agent_started() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "parent").await;
    let sid = spawn_chat(&d, &project_id, "start a child").await;
    let conv = wait_for(&d, &sid, "the child", |c| all_done(c, 1)).await;
    let pid = child_pid(&conv);
    assert!(alive(pid), "the agent's child {pid} should be running");

    let (status, _) = d
        .json(reqwest::Method::DELETE, format!("/sessions/{sid}"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        wait_until_dead(pid, Duration::from_secs(10)).await,
        "the agent's child {pid} outlived the chat"
    );
    d.stop().await;
}

/// The real `orcd` binary, killed without a chance to clean up (as a crash
/// would): on Windows the agent's job object must take the whole tree down.
#[cfg(windows)]
#[tokio::test]
async fn a_killed_daemon_takes_its_agents_with_it() {
    use tokio::io::AsyncBufReadExt;

    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let mut daemon = tokio::process::Command::new(env!("CARGO_BIN_EXE_orcd"))
        .args(["serve", "--port", "0"])
        .env("ORC_HOME", home.path().join("orcd"))
        .env("ORC_TOKEN", TOKEN)
        .env(
            "ORC_CLAUDE_ACP_COMMAND",
            env!("CARGO_BIN_EXE_fake-acp-agent"),
        )
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("orcd starts");
    let mut stdout = tokio::io::BufReader::new(daemon.stdout.take().unwrap()).lines();
    let ready: Value =
        serde_json::from_str(&stdout.next_line().await.unwrap().expect("ready line")).unwrap();
    let base = format!("http://127.0.0.1:{}/api/v1", ready["port"]);
    let client = reqwest::Client::new();
    let post = |path: &str, body: Value| {
        client
            .post(format!("{base}{path}"))
            .bearer_auth(TOKEN)
            .json(&body)
            .send()
    };

    let dir = repo(work.path(), "crashy", false);
    let project: Value = post("/projects", json!({ "path": p(&dir) }))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let project_id = project["project"]["id"].as_str().unwrap().to_string();
    let session: Value = post(
        "/sessions",
        json!({ "projectId": project_id, "prompt": "start a child" }),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let sid = session["session"]["id"].as_str().unwrap().to_string();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let conv = loop {
        let conv: Value = client
            .get(format!("{base}/sessions/{sid}/conversation"))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if all_done(&conv, 1) {
            break conv;
        }
        assert!(tokio::time::Instant::now() < deadline, "no reply: {conv:#}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let pid = child_pid(&conv);
    assert!(alive(pid));

    daemon.kill().await.unwrap(); // TerminateProcess: no shutdown, no cleanup code
    assert!(
        wait_until_dead(pid, Duration::from_secs(10)).await,
        "the agent's child {pid} outlived a killed daemon"
    );
}

/// The real `orcd` binary, given its token in `ORC_TOKEN` as the desktop app
/// does: the agents it starts must not inherit it, or an agent could call the
/// API and approve its own permission prompts.
#[tokio::test]
async fn agents_do_not_inherit_the_daemon_token() {
    use tokio::io::AsyncBufReadExt;

    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let mut daemon = tokio::process::Command::new(env!("CARGO_BIN_EXE_orcd"))
        .args(["serve", "--port", "0", "--exit-on-stdin-close"])
        .env("ORC_HOME", home.path().join("orcd"))
        .env("ORC_TOKEN", TOKEN)
        .env(
            "ORC_CLAUDE_ACP_COMMAND",
            env!("CARGO_BIN_EXE_fake-acp-agent"),
        )
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("orcd starts");
    let mut stdout = tokio::io::BufReader::new(daemon.stdout.take().unwrap()).lines();
    let ready: Value =
        serde_json::from_str(&stdout.next_line().await.unwrap().expect("ready line")).unwrap();
    let base = format!("http://127.0.0.1:{}/api/v1", ready["port"]);
    let client = reqwest::Client::new();
    let post = |path: &str, body: Value| {
        client
            .post(format!("{base}{path}"))
            .bearer_auth(TOKEN)
            .json(&body)
            .send()
    };

    let dir = repo(work.path(), "envy", false);
    let project: Value = post("/projects", json!({ "path": p(&dir) }))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let project_id = project["project"]["id"].as_str().unwrap().to_string();
    let session: Value = post(
        "/sessions",
        json!({ "projectId": project_id, "prompt": "envcheck" }),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let sid = session["session"]["id"].as_str().unwrap().to_string();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let conv = loop {
        let conv: Value = client
            .get(format!("{base}/sessions/{sid}/conversation"))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if all_done(&conv, 1) {
            break conv;
        }
        assert!(tokio::time::Instant::now() < deadline, "no reply: {conv:#}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(
        texts(&conv, "assistant"),
        vec!["ORC_TOKEN set: false".to_string()],
        "the agent saw the daemon's token"
    );

    // The token still works: the daemon kept it, only its children lost it.
    let status = client
        .get(format!("{base}/daemon"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::OK);

    drop(daemon.stdin.take()); // --exit-on-stdin-close: a clean stop
    let _ = tokio::time::timeout(Duration::from_secs(10), daemon.wait()).await;
}

async fn patch_settings(d: &Daemon, sid: &str, body: Value) -> (StatusCode, Value) {
    d.json(
        reqwest::Method::PATCH,
        format!("/sessions/{sid}/conversation/settings"),
        Some(body),
    )
    .await
}

fn model_ids(models: &Value) -> Vec<String> {
    models["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn chat_offers_its_agents_slash_commands() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), fake_agent()).await;
    let project_id = project(&d, work.path(), "commands").await;
    let new_chat = format!("/agents/claude-code/skills?projectId={project_id}");

    // Before any chat has run: nothing known, still a list.
    let (status, skills) = d.json(reqwest::Method::GET, &new_chat, None).await;
    assert_eq!(status, StatusCode::OK, "{skills}");
    assert_eq!(skills, json!({ "fromOtherProject": false, "skills": [] }));
    let (status, _) = d
        .json(reqwest::Method::GET, "/agents/codex/skills", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions",
            Some(json!({ "projectId": project_id, "prompt": "hello" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["session"]["id"].as_str().unwrap().to_string();
    wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;

    let (status, skills) = d
        .json(
            reqwest::Method::GET,
            format!("/sessions/{sid}/conversation/skills"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{skills}");
    assert_eq!(
        skills,
        json!({ "fromOtherProject": false, "skills": [
            { "name": "compact", "displayName": "compact", "description": "Clear history but keep a summary",
              "source": "agent", "inputHint": "<instructions>" },
            { "name": "review", "displayName": "review", "description": "Review the branch",
              "source": "agent" },
        ] })
    );
    // A new chat is offered what that agent reported.
    let (_, offered) = d.json(reqwest::Method::GET, &new_chat, None).await;
    assert_eq!(offered, skills);
    // In another project too, marked as from elsewhere: its project skills
    // may not exist there.
    let (_, elsewhere) = d
        .json(
            reqwest::Method::GET,
            "/agents/claude-code/skills?projectId=other",
            None,
        )
        .await;
    assert_eq!(elsewhere["fromOtherProject"], true);
    assert_eq!(elsewhere["skills"], skills["skills"]);
    // No project asked about: nothing to be from another one than.
    let (_, any) = d
        .json(reqwest::Method::GET, "/agents/claude-code/skills", None)
        .await;
    assert_eq!(any["fromOtherProject"], false);
    assert_eq!(any["skills"], skills["skills"]);

    // A command typed in another case reaches the agent as it lists it;
    // anything else goes as typed.
    for text in ["/Review the tests", "/Unknown thing"] {
        let (status, body) = d
            .json(
                reqwest::Method::POST,
                format!("/sessions/{sid}/conversation/messages"),
                Some(json!({ "text": text })),
            )
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    }
    let conv = wait_for(&d, &sid, "the command turns", |c| all_done(c, 3)).await;
    assert_eq!(
        texts(&conv, "user"),
        ["hello", "/review the tests", "/Unknown thing"]
    );
    assert_eq!(texts(&conv, "assistant")[1], "You said: /review the tests.");

    let (status, body) = d
        .json(
            reqwest::Method::GET,
            "/sessions/nope/conversation/skills",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn chat_settings_and_context_usage() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), fake_agent()).await;
    let project_id = project(&d, work.path(), "settings").await;

    // Before any chat: no models known yet, Claude Code's usual permission modes.
    let (status, agent) = d
        .json(reqwest::Method::GET, "/agents/claude-code/models", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{agent}");
    assert_eq!(agent["agentId"], "claude-code");
    assert_eq!(agent["models"], json!([]));
    assert_eq!(agent["permissionModes"].as_array().unwrap().len(), 4);
    let (status, body) = d
        .json(reqwest::Method::GET, "/agents/codex/models", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "UNKNOWN_HARNESS");

    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions",
            Some(json!({ "projectId": project_id, "prompt": "hi", "permissionMode": "sometimes" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "INVALID_APPROVAL_MODE");

    // A chat that starts with a model and permission mode: the agent gets both.
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions",
            Some(json!({
                "projectId": project_id, "prompt": "hello",
                "model": "haiku", "permissionMode": "accept-edits"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["session"]["id"].as_str().unwrap().to_string();
    let conv = wait_for(&d, &sid, "the first turn", |c| {
        all_done(c, 1) && c["usage"].is_object()
    })
    .await;
    assert_eq!(
        conv["settings"],
        json!({ "model": "haiku", "approvalMode": "accept-edits" })
    );
    assert_eq!(conv["usage"]["contextUsed"], 12_000);
    assert_eq!(conv["usage"]["contextWindow"], 200_000);

    let (status, models) = d
        .json(
            reqwest::Method::GET,
            format!("/sessions/{sid}/conversation/models"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{models}");
    assert_eq!(model_ids(&models), ["default", "opus", "haiku"]);
    assert_eq!(models["models"][0]["default"], true);
    assert_eq!(models["selected"]["model"], "haiku");
    let names: Vec<&str> = models["permissionModes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["Manual", "Accept Edits", "Plan Mode", "Bypass Permissions"]
    );
    // A new chat now sees the models this agent offered.
    let (_, agent) = d
        .json(reqwest::Method::GET, "/agents/claude-code/models", None)
        .await;
    assert_eq!(model_ids(&agent), ["default", "opus", "haiku"]);

    // Changing settings on the running agent.
    let (status, selected) = patch_settings(&d, &sid, json!({ "planMode": true })).await;
    assert_eq!(status, StatusCode::OK, "{selected}");
    assert_eq!(
        selected,
        json!({ "model": "haiku", "approvalMode": "default", "planMode": true })
    );
    let (status, body) = patch_settings(&d, &sid, json!({ "model": "gpt" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "MODEL_NOT_OFFERED");
    let (status, body) = patch_settings(&d, &sid, json!({ "approvalMode": "auto" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "PERMISSION_MODE_NOT_OFFERED");

    // The agent leaving plan mode on its own is recorded.
    send(&d, &sid, "exitplan").await;
    let conv = wait_for(&d, &sid, "plan mode to end", |c| {
        all_done(c, 2) && c["settings"].get("planMode").is_none()
    })
    .await;
    assert_eq!(
        conv["settings"],
        json!({ "model": "haiku", "approvalMode": "default" })
    );
    send(&d, &sid, "hello again").await;
    let conv = wait_for(&d, &sid, "more usage", |c| {
        all_done(c, 3) && c["usage"]["contextUsed"] == 24_000
    })
    .await;
    assert_eq!(conv["usage"]["contextWindow"], 200_000);

    // After a restart the agent is stopped: a change is stored, and the
    // resumed agent (a new process, back at its defaults) gets the chat's
    // model and mode again.
    d.stop().await;
    let d = Daemon::start_in(home.path().join("orcd"), fake_agent()).await;
    let conv = conversation(&d, &sid).await;
    assert_eq!(conv["controller"], "hibernated");
    assert_eq!(
        conv["usage"]["contextUsed"], 24_000,
        "kept across the restart"
    );
    let (status, selected) =
        patch_settings(&d, &sid, json!({ "approvalMode": "bypass-permissions" })).await;
    assert_eq!(status, StatusCode::OK, "{selected}");
    assert_eq!(
        selected,
        json!({ "model": "haiku", "approvalMode": "bypass-permissions" })
    );
    send(&d, &sid, "are you back?").await;
    let conv = wait_for(&d, &sid, "the resumed turn", |c| {
        all_done(c, 4) && c["usage"]["contextUsed"] == 12_000
    })
    .await;
    assert_eq!(
        texts(&conv, "assistant").last().map(String::as_str),
        Some("(resumed) You said: are you back?.")
    );
    assert_eq!(
        conv["settings"],
        json!({ "model": "haiku", "approvalMode": "bypass-permissions" }),
        "re-applied to the new agent, not reset to its defaults"
    );

    let (status, _) = d
        .json(reqwest::Method::DELETE, format!("/sessions/{sid}"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = patch_settings(&d, &sid, json!({ "model": "opus" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "SESSION_TERMINATED");
    d.stop().await;
}

/// Claude Code chats on the scripted agent, and OpenCode chats on the same
/// binary playing `opencode acp`.
fn fake_agents() -> AgentSettings {
    let fake: PathBuf = env!("CARGO_BIN_EXE_fake-acp-agent").into();
    AgentSettings {
        opencode_executable: Some(fake.clone()),
        cursor_executable: Some(fake.clone()),
        grok_executable: Some(fake),
        ..fake_agent()
    }
}

/// Starts a `harness` chat with `extra` settings and waits for its first turn.
async fn spawn_harness_chat(d: &Daemon, project: &str, harness: &str, extra: Value) -> String {
    let mut body = json!({ "projectId": project, "prompt": "hello", "harness": harness });
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    let (status, body) = d.json(reqwest::Method::POST, "/sessions", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["session"]["id"].as_str().unwrap().to_string();
    wait_for(d, &sid, "the first turn", |c| all_done(c, 1)).await;
    sid
}

/// Asks the fake agent how it was launched; `n` is the turn count after.
async fn launched_with(d: &Daemon, sid: &str, n: usize) -> String {
    assert_eq!(send(d, sid, "flags").await, StatusCode::ACCEPTED);
    let conv = wait_for(d, sid, "the flags turn", |c| all_done(c, n)).await;
    texts(&conv, "assistant")
        .last()
        .cloned()
        .unwrap_or_default()
}

/// Cursor: our modes over its `agent`/`plan` modes. Accept-edits is the
/// daemon allowing edits; auto and bypass are launch flags, so changing to
/// or from them restarts the agent, which reloads the conversation. A
/// restart waits for the running turn.
#[tokio::test]
async fn cursor_chats_restart_for_launch_modes() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), fake_agents()).await;
    let project_id = project(&d, work.path(), "cursor").await;
    let sid = spawn_harness_chat(
        &d,
        &project_id,
        "cursor",
        json!({ "permissionMode": "accept-edits" }),
    )
    .await;
    let conv = conversation(&d, &sid).await;
    assert_eq!(conv["harness"], "cursor");
    assert_eq!(
        conv["settings"],
        json!({ "model": "default[]", "approvalMode": "accept-edits" })
    );
    let models = models_of(&d, &sid).await;
    assert_eq!(models["permissionModes"].as_array().unwrap().len(), 5);

    // Accept edits: the daemon allows the edit.
    send(&d, &sid, "permission").await;
    let conv = wait_for(&d, &sid, "the allowed edit", |c| all_done(c, 2)).await;
    assert!(activities(&conv, "approval").is_empty(), "{conv}");
    assert_eq!(launched_with(&d, &sid, 3).await, "flags: acp auto: false");

    // Bypass: restarted with --force, in the same conversation.
    let (status, selected) =
        patch_settings(&d, &sid, json!({ "approvalMode": "bypass-permissions" })).await;
    assert_eq!(status, StatusCode::OK, "{selected}");
    assert_eq!(selected["approvalMode"], "bypass-permissions");
    assert_eq!(
        launched_with(&d, &sid, 4).await,
        "flags: --force acp auto: false"
    );
    let conv = conversation(&d, &sid).await;
    assert!(
        activities(&conv, "system").is_empty(),
        "the conversation was reloaded, not lost: {conv}"
    );
    assert!(
        !texts(&conv, "assistant")
            .iter()
            .any(|t| t.contains("REPLAYED"))
    );

    // Plan mode is Cursor's plan, launched plainly again.
    let (_, selected) = patch_settings(&d, &sid, json!({ "planMode": true })).await;
    assert_eq!(
        selected,
        json!({ "model": "default[]", "approvalMode": "default", "planMode": true })
    );
    assert_eq!(launched_with(&d, &sid, 5).await, "flags: acp auto: false");
    let models = models_of(&d, &sid).await;
    assert_eq!(models["selected"]["planMode"], true);

    // No restart while a turn runs.
    send(&d, &sid, "slow").await;
    wait_for(&d, &sid, "the slow turn", |c| {
        texts(c, "assistant")
            .last()
            .is_some_and(|t| t.contains("tick"))
    })
    .await;
    let (status, body) = patch_settings(&d, &sid, json!({ "approvalMode": "auto" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "CHAT_BUSY");
    let (status, _) = d
        .json(
            reqwest::Method::POST,
            format!("/sessions/{sid}/conversation/interrupt"),
            None,
        )
        .await;
    assert!(status.is_success(), "{status}");
    wait_for(&d, &sid, "the interrupted turn", |c| all_done(c, 6)).await;
    let (status, _) = patch_settings(&d, &sid, json!({ "approvalMode": "auto" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        launched_with(&d, &sid, 7).await,
        "flags: --auto-review acp auto: false"
    );
    d.stop().await;
}

/// Cursor keeps no session before its first prompt, and says "invalid
/// params … not found" when asked for one. A chat restarted before its first
/// message starts over quietly: there was nothing to lose.
#[tokio::test]
async fn a_cursor_chat_without_messages_restarts_cleanly() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), fake_agents()).await;
    let project_id = project(&d, work.path(), "empty").await;
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions",
            Some(json!({ "projectId": project_id, "harness": "cursor" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["session"]["id"].as_str().unwrap().to_string();
    wait_for(&d, &sid, "the agent to start", |c| {
        c["settings"]["approvalMode"] == "default"
    })
    .await;

    let (status, body) =
        patch_settings(&d, &sid, json!({ "approvalMode": "bypass-permissions" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        launched_with(&d, &sid, 1).await,
        "flags: --force acp auto: false"
    );
    let conv = conversation(&d, &sid).await;
    assert!(activities(&conv, "system").is_empty(), "{conv}");
    d.stop().await;
}

/// Grok: no mode option, so every mode is the launch's: auto is
/// `_meta.autoMode`, bypass `--always-approve`. A stopped chat keeps its
/// mode and starts with it.
#[tokio::test]
async fn grok_chats_launch_by_mode() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), fake_agents()).await;
    let project_id = project(&d, work.path(), "grok").await;
    let sid =
        spawn_harness_chat(&d, &project_id, "grok", json!({ "permissionMode": "auto" })).await;
    assert_eq!(
        conversation(&d, &sid).await["settings"],
        json!({ "model": "grok-4.7", "approvalMode": "auto" })
    );
    assert_eq!(
        launched_with(&d, &sid, 2).await,
        "flags: agent stdio auto: true"
    );

    let models = models_of(&d, &sid).await;
    let modes: Vec<&str> = models["permissionModes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["approvalMode"].as_str().unwrap())
        .collect();
    assert_eq!(modes, ["default", "auto", "bypass-permissions"]);
    for change in [
        json!({ "planMode": true }),
        json!({ "approvalMode": "accept-edits" }),
    ] {
        let (status, body) = patch_settings(&d, &sid, change).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["code"], "PERMISSION_MODE_NOT_OFFERED");
    }

    let (status, _) =
        patch_settings(&d, &sid, json!({ "approvalMode": "bypass-permissions" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        launched_with(&d, &sid, 3).await,
        "flags: agent --always-approve stdio auto: false"
    );

    // After a daemon restart the chat starts again with its stored mode.
    d.stop().await;
    let d = Daemon::start_in(home.path().join("orcd"), fake_agents()).await;
    let (status, _) = patch_settings(&d, &sid, json!({ "approvalMode": "auto" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        launched_with(&d, &sid, 4).await,
        "flags: agent stdio auto: true"
    );
    d.stop().await;
}

/// An OpenCode chat runs `opencode acp`: the harness is recorded, its
/// approval modes are the agents the launch adds (shown under our names),
/// the daemon answers edits in accept-edits, and its catalog is its own.
#[tokio::test]
async fn opencode_chats_run_opencode_acp() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), fake_agents()).await;
    let project_id = project(&d, work.path(), "open").await;

    let (status, agent) = d
        .json(reqwest::Method::GET, "/agents/opencode/models", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{agent}");
    assert_eq!(agent["agentId"], "opencode");
    assert_eq!(agent["permissionModes"].as_array().unwrap().len(), 5);

    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions",
            Some(json!({
                "projectId": project_id, "prompt": "hello", "harness": "opencode",
                "permissionMode": "accept-edits"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["session"]["id"].as_str().unwrap().to_string();
    let conv = wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;
    assert_eq!(conv["harness"], "opencode");
    assert_eq!(
        conv["settings"],
        json!({ "model": "anthropic/claude-sonnet", "approvalMode": "accept-edits" }),
        "the chat's mode, not the agent's starting one"
    );

    let models = models_of(&d, &sid).await;
    assert_eq!(
        model_ids(&models),
        ["anthropic/claude-sonnet", "openai/gpt-5"]
    );
    let names: Vec<&str> = models["permissionModes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Manual",
            "Accept Edits",
            "Auto",
            "Plan Mode",
            "Bypass Permissions"
        ]
    );
    // Each agent keeps its own catalog.
    let (_, claude) = d
        .json(reqwest::Method::GET, "/agents/claude-code/models", None)
        .await;
    assert_eq!(claude["models"], json!([]));
    let (_, opencode) = d
        .json(reqwest::Method::GET, "/agents/opencode/models", None)
        .await;
    assert_eq!(
        model_ids(&opencode),
        ["anthropic/claude-sonnet", "openai/gpt-5"]
    );

    // Accept edits: the edit is allowed without asking.
    send(&d, &sid, "permission").await;
    let conv = wait_for(&d, &sid, "the allowed edit", |c| all_done(c, 2)).await;
    assert!(activities(&conv, "approval").is_empty(), "{conv}");
    assert_eq!(
        texts(&conv, "assistant").last().map(String::as_str),
        Some("Edited README.md.")
    );

    // Manual: the same edit waits for the user.
    let (status, selected) = patch_settings(&d, &sid, json!({ "approvalMode": "default" })).await;
    assert_eq!(status, StatusCode::OK, "{selected}");
    assert_eq!(selected["approvalMode"], "default");
    send(&d, &sid, "permission").await;
    let conv = wait_for(&d, &sid, "an approval", |c| {
        activities(c, "approval")
            .iter()
            .any(|a| a["status"] == "pending")
    })
    .await;
    let approval = activities(&conv, "approval")[0].clone();
    let request_id = approval["requestId"].as_str().unwrap();
    let (status, _) = d
        .json(
            reqwest::Method::POST,
            format!("/sessions/{sid}/conversation/approvals/{request_id}/resolve"),
            Some(json!({ "decisionId": "reject" })),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let conv = wait_for(&d, &sid, "the rejected edit", |c| all_done(c, 3)).await;
    assert_eq!(
        texts(&conv, "assistant").last().map(String::as_str),
        Some("Skipped the edit.")
    );

    // Plan mode is OpenCode's own plan agent; bypass is ours.
    let (_, selected) = patch_settings(&d, &sid, json!({ "planMode": true })).await;
    assert_eq!(
        selected,
        json!({ "model": "anthropic/claude-sonnet", "approvalMode": "default", "planMode": true })
    );
    let (_, selected) =
        patch_settings(&d, &sid, json!({ "approvalMode": "bypass-permissions" })).await;
    assert_eq!(selected["approvalMode"], "bypass-permissions");
    let (status, body) = patch_settings(&d, &sid, json!({ "model": "opus" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "MODEL_NOT_OFFERED");
    d.stop().await;
}

/// The sidebar's usage meters: Claude Code's own limits through its
/// stream-json `get_usage`, with the fake agent playing the CLI. Readings are
/// shared for a minute and `?refresh=true` still waits ten seconds.
#[tokio::test]
async fn the_device_account_reports_claude_codes_limits() {
    let home = tempfile::tempdir().unwrap();
    let claude_dir = tempfile::tempdir().unwrap();
    let probes = || {
        std::fs::read_to_string(claude_dir.path().join("probes"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let agents = AgentSettings {
        claude_executable: Some(env!("CARGO_BIN_EXE_fake-acp-agent").into()),
        claude_config_dir: Some(claude_dir.path().into()),
        ..fake_agent()
    };
    let d = Daemon::start_in(home.path().join("orcd"), agents).await;

    // Two callers at once share one probe.
    let (a, b) = tokio::join!(
        d.json(reqwest::Method::GET, "/agents/accounts", None),
        d.json(reqwest::Method::GET, "/agents/accounts", None),
    );
    assert_eq!(a, b);
    let (status, body) = a;
    assert_eq!(status, StatusCode::OK, "{body}");
    let account = &body["accounts"][0];
    assert_eq!(account["id"], "device-claude");
    assert_eq!(account["signedIn"], true);
    assert_eq!(account["plan"], "pro");
    let windows = account["limits"]["windows"].as_array().unwrap();
    let got: Vec<_> = windows
        .iter()
        .map(|w| {
            (
                w["id"].as_str().unwrap(),
                w["usedPercent"].as_f64().unwrap(),
            )
        })
        .collect();
    assert_eq!(got, [("five_hour", 17.0), ("seven_day", 62.0)]);
    assert!(windows[0]["resetsAt"].is_string());
    assert_eq!(probes(), 1);

    // Fresh: neither a plain read nor a refresh asks again yet.
    d.json(reqwest::Method::GET, "/agents/accounts?refresh=true", None)
        .await;
    assert_eq!(probes(), 1);

    // An expired login Claude Code will renew itself is left alone, and the
    // account keeps its last reading. A fresh daemon has none to keep.
    d.stop().await;
    let expired = chrono::Utc::now().timestamp_millis() - 60_000;
    std::fs::write(
        claude_dir.path().join(".credentials.json"),
        json!({ "claudeAiOauth": { "accessToken": "a", "refreshToken": "r", "expiresAt": expired } })
            .to_string(),
    )
    .unwrap();
    let agents = AgentSettings {
        claude_executable: Some(env!("CARGO_BIN_EXE_fake-acp-agent").into()),
        claude_config_dir: Some(claude_dir.path().into()),
        ..fake_agent()
    };
    let d = Daemon::start_in(home.path().join("orcd"), agents.clone()).await;
    let (_, body) = d.json(reqwest::Method::GET, "/agents/accounts", None).await;
    let account = &body["accounts"][0];
    assert_eq!(account["signedIn"], true);
    assert_eq!(account["problemKind"], "unavailable");
    assert!(account["limits"].is_null());
    assert_eq!(probes(), 1, "no probe while the login waits for renewal");
    d.stop().await;

    // Signed out: no plan, no limits.
    std::fs::remove_file(claude_dir.path().join(".credentials.json")).unwrap();
    std::fs::write(claude_dir.path().join("signed-out"), "").unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), agents).await;
    let (_, body) = d.json(reqwest::Method::GET, "/agents/accounts", None).await;
    let account = &body["accounts"][0];
    assert_eq!(account["signedIn"], false);
    assert!(account["limits"].is_null());
    assert_eq!(probes(), 2);
    d.stop().await;
}

// ── The native Claude Code driver (`orcd claude-acp`) ──────────────────────

/// Chats run our own driver (the default) over the scripted Claude Code: no
/// tokens, no login.
fn native_claude() -> AgentSettings {
    AgentSettings {
        orcd_executable: Some(env!("CARGO_BIN_EXE_orcd").into()),
        claude_executable: Some(env!("CARGO_BIN_EXE_fake-claude").into()),
        ..Default::default()
    }
}

async fn resolve_first_pending(d: &Daemon, sid: &str, decision: &str) -> Value {
    let conv = wait_for(d, sid, "an approval", |c| {
        activities(c, "approval")
            .iter()
            .any(|a| a["status"] == "pending")
    })
    .await;
    let approval = activities(&conv, "approval")
        .into_iter()
        .find(|a| a["status"] == "pending")
        .unwrap()
        .clone();
    let rid = approval["requestId"].as_str().unwrap();
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            format!("/sessions/{sid}/conversation/approvals/{rid}/resolve"),
            Some(json!({ "decisionId": decision })),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    approval
}

#[tokio::test]
async fn the_native_driver_asks_questions_and_returns_the_answers() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), native_claude()).await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "questions").await;
    let sid = spawn_chat(&d, &project_id, "ask me a question").await;

    // The questions wait for the user as an approval that carries them.
    let conv = wait_for(&d, &sid, "the questions", |c| {
        activities(c, "approval")
            .iter()
            .any(|a| a["status"] == "pending")
    })
    .await;
    let approval = activities(&conv, "approval")[0].clone();
    assert_eq!(
        approval["summary"],
        "Which database should I use? (+1 more)"
    );
    let questions = approval["detail"]["questions"].as_array().unwrap();
    assert_eq!(questions.len(), 2, "{approval:#}");
    assert_eq!(questions[1]["multiSelect"], true);
    let options: Vec<&str> = approval["detail"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(options, ["answer", "skip"]);
    let rid = approval["requestId"].as_str().unwrap();
    let resolve = |body: Value| {
        d.json(
            reqwest::Method::POST,
            format!("/sessions/{sid}/conversation/approvals/{rid}/resolve"),
            Some(body),
        )
    };

    // Submitting needs an answer to every question; the request keeps waiting.
    let (status, body) = resolve(json!({ "decisionId": "answer" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "CHAT_ANSWERS_REQUIRED", "{body}");
    let (status, body) = resolve(json!({
        "decisionId": "answer",
        "answers": { "Which database should I use?": "SQLite" },
    }))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "CHAT_ANSWERS_INVALID", "{body}");

    // The answers reach Claude Code as the tool's `answers`, a list for the multi-select.
    let answers = json!({
        "Which database should I use?": "SQLite",
        "Which parts should I build?": ["API", "Tests"],
    });
    let (status, body) = resolve(json!({ "decisionId": "answer", "answers": answers })).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let conv = wait_for(&d, &sid, "the answered turn", |c| all_done(c, 1)).await;
    assert_eq!(
        texts(&conv, "assistant"),
        [format!("Answers: {answers}")],
        "{conv:#}"
    );
    let approval = activities(&conv, "approval")[0].clone();
    assert_eq!(approval["status"], "resolved");
    assert_eq!(approval["detail"]["decision"], "answer");
    assert_eq!(approval["detail"]["answers"], answers);

    // Skipping needs no answers and tells the agent so.
    assert_eq!(
        send(&d, &sid, "another question").await,
        StatusCode::ACCEPTED
    );
    resolve_first_pending(&d, &sid, "skip").await;
    let conv = wait_for(&d, &sid, "the skipped turn", |c| all_done(c, 2)).await;
    assert_eq!(texts(&conv, "assistant").last().unwrap(), "Skipped.");
    d.stop().await;
}

#[tokio::test]
async fn the_native_driver_chats_edits_asks_and_stops() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), native_claude()).await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "native").await;
    let sid = spawn_chat(&d, &project_id, "hello there").await;

    // Thinking, a read, streamed text, and the context it fills.
    let conv = wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;
    assert_eq!(turn_states(&conv), ["completed"]);
    assert_eq!(texts(&conv, "user"), ["hello there"]);
    assert_eq!(texts(&conv, "assistant"), ["You said: hello there"]);
    let thinking = activities(&conv, "reasoning");
    assert_eq!(thinking.len(), 1, "{conv:#}");
    assert_eq!(
        thinking[0]["detail"]["text"],
        "Let me look at the README first."
    );
    let read = activities(&conv, "mcp_tool");
    assert_eq!(read.len(), 1, "{conv:#}");
    assert_eq!(read[0]["summary"], "Read README.md");
    assert_eq!(read[0]["status"], "completed");
    assert_eq!(conv["usage"]["contextUsed"], 22_050);
    assert_eq!(conv["usage"]["contextWindow"], 1_000_000);

    // An edit carries Claude Code's patch; TodoWrite is the turn's plan.
    assert_eq!(send(&d, &sid, "make an edit").await, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the edit", |c| all_done(c, 2)).await;
    assert_eq!(turn_states(&conv)[1], "completed");
    let edits = activities(&conv, "file_change");
    assert_eq!(edits.len(), 1, "{conv:#}");
    assert_eq!(edits[0]["status"], "completed");
    let files = conv["turns"][1]["diff"]["files"]
        .as_array()
        .expect("a diff");
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0]["path"].as_str().unwrap().ends_with("lib.rs"));
    assert_eq!(
        (
            files[0]["additions"].as_u64(),
            files[0]["deletions"].as_u64()
        ),
        (Some(1), Some(0))
    );
    let plan = activities(&conv, "plan");
    assert_eq!(plan.len(), 1, "{conv:#}");
    assert_eq!(texts(&conv, "assistant")[1], "Added a function.");

    // Permission prompts: allowed, then denied.
    assert_eq!(send(&d, &sid, "ask permission").await, StatusCode::ACCEPTED);
    let approval = resolve_first_pending(&d, &sid, "allow").await;
    assert_eq!(approval["summary"], "Write notes.txt");
    let ids: Vec<&str> = approval["detail"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["reject", "allow", "allow_always"]);
    let conv = wait_for(&d, &sid, "the allowed write", |c| all_done(c, 3)).await;
    assert_eq!(texts(&conv, "assistant")[2], "Wrote notes.txt.");
    assert_eq!(
        send(&d, &sid, "ask permission again").await,
        StatusCode::ACCEPTED
    );
    resolve_first_pending(&d, &sid, "reject").await;
    let conv = wait_for(&d, &sid, "the denied write", |c| all_done(c, 4)).await;
    assert_eq!(turn_states(&conv)[3], "completed");
    assert_eq!(texts(&conv, "assistant")[3], "Permission denied.");

    // Interrupting a streaming turn.
    assert_eq!(send(&d, &sid, "go slow").await, StatusCode::ACCEPTED);
    wait_for(&d, &sid, "streaming", |c| {
        texts(c, "assistant").iter().any(|t| t.contains("tick"))
    })
    .await;
    let (status, _) = d
        .json(
            reqwest::Method::POST,
            format!("/sessions/{sid}/conversation/interrupt"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let conv = wait_for(&d, &sid, "the interrupted turn", |c| all_done(c, 5)).await;
    assert_eq!(turn_states(&conv)[4], "interrupted");

    // An API error fails the turn.
    assert_eq!(send(&d, &sid, "please fail").await, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the failed turn", |c| all_done(c, 6)).await;
    let failed = &conv["turns"][5];
    assert_eq!(failed["state"], "failed");
    assert!(
        failed["errorMessage"]
            .as_str()
            .unwrap()
            .contains("failed on purpose"),
        "{failed}"
    );

    // Claude Code crashing mid-turn fails that turn; the next message
    // starts it again on the same conversation.
    assert_eq!(send(&d, &sid, "exit now").await, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the crashed turn", |c| all_done(c, 7)).await;
    assert_eq!(turn_states(&conv)[6], "failed");
    assert_eq!(send(&d, &sid, "still there?").await, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the turn after the crash", |c| all_done(c, 8)).await;
    assert_eq!(turn_states(&conv)[7], "completed");
    assert_eq!(
        texts(&conv, "assistant").last().unwrap(),
        "(resumed) You said: still there?"
    );

    let (status, _) = d
        .json(reqwest::Method::DELETE, &format!("/sessions/{sid}"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    d.stop().await;
}

#[tokio::test]
async fn the_native_driver_resumes_after_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), native_claude()).await;
    let project_id = project(&d, work.path(), "nativeresume").await;
    let sid = spawn_chat(&d, &project_id, "hello").await;
    wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;
    d.stop().await;

    let d = Daemon::start_in(home.path().join("orcd"), native_claude()).await;
    assert_eq!(send(&d, &sid, "are you back?").await, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the resumed turn", |c| all_done(c, 2)).await;
    assert_eq!(
        texts(&conv, "assistant"),
        ["You said: hello", "(resumed) You said: are you back?"]
    );
    assert!(activities(&conv, "system").is_empty(), "{conv:#}");

    // A conversation Claude Code no longer has starts over, and says so.
    let workspace = session(&d, &sid).await["workspacePath"]
        .as_str()
        .unwrap()
        .to_string();
    d.stop().await;
    std::fs::remove_dir_all(fake_claude_bookkeeping(Path::new(&workspace))).unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), native_claude()).await;
    assert_eq!(send(&d, &sid, "anyone?").await, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the restarted turn", |c| all_done(c, 3)).await;
    assert_eq!(texts(&conv, "assistant")[2], "You said: anyone?");
    assert_eq!(activities(&conv, "system").len(), 1, "{conv:#}");
    d.stop().await;
    let _ = project_id;
}

/// The fake Claude Code's bookkeeping folder for a worktree. Must match
/// `bookkeeping_dir` in `fake-claude/main.rs`.
fn fake_claude_bookkeeping(workspace: &Path) -> PathBuf {
    let abs = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let mut hash = 0xcbf29ce484222325u64;
    for byte in abs.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    std::env::temp_dir()
        .join("orcd-fake-claude")
        .join(format!("{hash:016x}"))
}

async fn models_of(d: &Daemon, sid: &str) -> Value {
    let (status, models) = d
        .json(
            reqwest::Method::GET,
            format!("/sessions/{sid}/conversation/models"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{models}");
    models
}

/// The native driver with its own Claude Code config folder (where the
/// scripted Claude Code keeps transcripts).
fn native_claude_in(config: &Path) -> AgentSettings {
    AgentSettings {
        env: vec![("CLAUDE_CONFIG_DIR".into(), p(config))],
        ..native_claude()
    }
}

#[tokio::test]
async fn the_native_driver_offers_settings_titles_and_plan_mode() {
    let home = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), native_claude_in(config.path())).await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "nativeplan").await;
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions",
            Some(json!({ "projectId": project_id, "prompt": "hello there", "model": "haiku" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["session"]["id"].as_str().unwrap().to_string();
    let conv = wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;
    assert_eq!(
        conv["settings"],
        json!({ "model": "haiku", "approvalMode": "default" })
    );

    // Claude Code's title names the chat.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while session(&d, &sid).await["displayName"] != "Fake: hello there" {
        assert!(tokio::time::Instant::now() < deadline, "no title");
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    // Models and modes, as the agent offers them.
    let models = models_of(&d, &sid).await;
    assert_eq!(model_ids(&models), ["default", "opus", "haiku"]);
    assert_eq!(models["selected"]["model"], "haiku");
    let mode_names = |models: &Value| -> Vec<String> {
        models["permissionModes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap().to_string())
            .collect()
    };
    assert!(
        !mode_names(&models).contains(&"Auto".to_string()),
        "haiku has no auto mode"
    );
    let (status, selected) = patch_settings(&d, &sid, json!({ "model": "opus" })).await;
    assert_eq!(status, StatusCode::OK, "{selected}");
    assert_eq!(selected["model"], "opus");
    let models = models_of(&d, &sid).await;
    assert!(
        mode_names(&models).contains(&"Auto".to_string()),
        "{models}"
    );

    // Claude Code enters plan mode, then asks to leave it.
    assert_eq!(send(&d, &sid, "plan it first").await, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "plan mode and the question", |c| {
        c["settings"]["planMode"] == true
            && activities(c, "approval")
                .iter()
                .any(|a| a["status"] == "pending")
    })
    .await;
    let approval = activities(&conv, "approval")[0].clone();
    assert_eq!(approval["summary"], "Ready to code?");
    let ids: Vec<&str> = approval["detail"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    for id in ["auto", "acceptEdits", "default", "plan"] {
        assert!(ids.contains(&id), "{ids:?}");
    }
    resolve_first_pending(&d, &sid, "acceptEdits").await;
    let conv = wait_for(&d, &sid, "the approved plan", |c| all_done(c, 2)).await;
    assert_eq!(texts(&conv, "assistant")[1], "Plan approved.");
    assert_eq!(
        conv["settings"],
        json!({ "model": "opus", "approvalMode": "accept-edits" })
    );

    // Keeping on planning stays in plan mode.
    assert_eq!(send(&d, &sid, "plan again").await, StatusCode::ACCEPTED);
    resolve_first_pending(&d, &sid, "plan").await;
    let conv = wait_for(&d, &sid, "the rejected plan", |c| all_done(c, 3)).await;
    assert_eq!(texts(&conv, "assistant")[2], "Still planning.");
    assert_eq!(conv["settings"]["planMode"], true, "{}", conv["settings"]);

    // A task list is the turn's plan.
    assert_eq!(send(&d, &sid, "tasks please").await, StatusCode::ACCEPTED);
    let conv = wait_for(&d, &sid, "the task turn", |c| all_done(c, 4)).await;
    let plans = activities(&conv, "plan");
    assert!(
        plans
            .iter()
            .any(|p| p.to_string().contains("Writing the tests")),
        "{plans:?}"
    );
    d.stop().await;
}

fn orcd_cli(home: &std::path::Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_orcd"))
        .args(args)
        .env("ORC_HOME", home)
        .env_remove("ORC_TOKEN")
        .env_remove("ORC_LISTEN")
        .env_remove("ORC_ALLOW_INSECURE_HTTP")
        .output()
        .expect("orcd runs")
}

/// `orcd token` makes, lists and revokes device tokens, before and while a
/// daemon runs, and the daemon accepts exactly the live ones.
#[tokio::test]
async fn device_tokens_from_the_cli() {
    use tokio::io::AsyncBufReadExt;

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("orcd");

    // Made before the daemon has ever run: the command creates the database.
    let created = orcd_cli(&home, &["token", "create", "laptop"]);
    assert!(created.status.success(), "{created:?}");
    let created_stderr = String::from_utf8_lossy(&created.stderr).to_string();
    let laptop = String::from_utf8(created.stdout)
        .unwrap()
        .trim()
        .to_string();
    assert!(laptop.starts_with("orc_"), "{laptop}");
    assert!(
        created_stderr.contains("not shown again"),
        "{created_stderr}"
    );
    let taken = orcd_cli(&home, &["token", "create", "laptop"]);
    assert!(!taken.status.success());

    let mut daemon = tokio::process::Command::new(env!("CARGO_BIN_EXE_orcd"))
        .args([
            "serve",
            "--listen",
            "127.0.0.1:0",
            "--port",
            "1",
            "--exit-on-stdin-close",
        ])
        .env("ORC_HOME", &home)
        .env("ORC_TOKEN", TOKEN)
        .env_remove("ORC_LISTEN")
        .env_remove("ORC_ALLOW_INSECURE_HTTP")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("orcd starts");
    let mut stdout = tokio::io::BufReader::new(daemon.stdout.take().unwrap()).lines();
    let ready: Value =
        serde_json::from_str(&stdout.next_line().await.unwrap().expect("ready line")).unwrap();
    assert_eq!(ready["host"], "127.0.0.1");
    assert_ne!(ready["port"], 1, "the port in --listen wins over --port");
    let base = format!("http://127.0.0.1:{}/api/v1", ready["port"]);
    let client = reqwest::Client::new();
    let status_with = |token: String| {
        let req = client.get(format!("{base}/daemon")).bearer_auth(token);
        async move { req.send().await.unwrap().status() }
    };

    assert_eq!(status_with(laptop.clone()).await, StatusCode::OK);
    assert_eq!(status_with(TOKEN.to_string()).await, StatusCode::OK);
    assert_eq!(
        status_with(format!("{laptop}0")).await,
        StatusCode::UNAUTHORIZED
    );

    // Made while the daemon runs: accepted at once.
    let desktop = orcd_cli(&home, &["token", "create", "desktop"]);
    assert!(desktop.status.success(), "{desktop:?}");
    let desktop = String::from_utf8(desktop.stdout)
        .unwrap()
        .trim()
        .to_string();
    assert_eq!(status_with(desktop.clone()).await, StatusCode::OK);

    let listed = orcd_cli(&home, &["token", "list"]);
    let listed = String::from_utf8(listed.stdout).unwrap();
    let laptop_row = listed
        .lines()
        .find(|l| l.starts_with("laptop"))
        .unwrap_or_else(|| panic!("no laptop row in {listed}"));
    assert!(
        !laptop_row.ends_with("never"),
        "its use is recorded: {listed}"
    );
    assert!(
        !listed.contains("orc_"),
        "list never shows a token: {listed}"
    );

    let revoked = orcd_cli(&home, &["token", "revoke", "laptop"]);
    assert!(revoked.status.success(), "{revoked:?}");
    assert_eq!(status_with(laptop).await, StatusCode::UNAUTHORIZED);
    assert_eq!(status_with(desktop).await, StatusCode::OK);
    let again = orcd_cli(&home, &["token", "revoke", "laptop"]);
    assert!(!again.status.success());

    drop(daemon.stdin.take()); // --exit-on-stdin-close: a clean stop
    let _ = tokio::time::timeout(Duration::from_secs(10), daemon.wait()).await;
}

/// Listening where other computers can reach the daemon is refused without
/// the explicit opt-in, before anything binds or touches the home.
#[test]
fn listening_beyond_loopback_needs_the_opt_in() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("orcd");
    let refused = orcd_cli(&home, &["serve", "--listen", "0.0.0.0:0"]);
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("ORC_ALLOW_INSECURE_HTTP"), "{stderr}");
    assert!(!home.exists(), "nothing was created");

    let bad = orcd_cli(&home, &["serve", "--listen", "not-an-ip"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("not an IP address"));
}

/// `ORC_ALLOW_INSECURE_HTTP` takes the usual spellings (`1`, `true`, `yes`),
/// as the Docker image sets it. A TEST-NET address gets past the opt-in and
/// then fails to bind, so nothing listens.
#[test]
fn the_insecure_http_opt_in_reads_from_the_environment() {
    let dir = tempfile::tempdir().unwrap();
    let serve = |value: &str| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_orcd"))
            .args(["serve", "--listen", "192.0.2.1:0"])
            .env("ORC_HOME", dir.path().join("orcd"))
            .env_remove("ORC_TOKEN")
            .env_remove("ORC_LISTEN")
            .env("ORC_ALLOW_INSECURE_HTTP", value)
            .output()
            .expect("orcd runs");
        assert!(!out.status.success());
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    for yes in ["1", "true", "yes", "on"] {
        let stderr = serve(yes);
        assert!(stderr.contains("bind 192.0.2.1:0"), "{yes}: {stderr}");
    }
    for no in ["0", "false", "no", "off"] {
        let stderr = serve(no);
        assert!(stderr.contains("refusing to listen"), "{no}: {stderr}");
    }
}

/// A `file://` URL for a local repository, which git clones without a network.
fn file_url(path: &Path) -> String {
    let path = p(path).replace('\\', "/");
    if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("file:///{path}")
    }
}

/// A repository with one committed file, to clone.
fn upstream(parent: &Path, name: &str) -> PathBuf {
    let dir = repo(parent, name, true);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    git(&dir, &["add", "README.md"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    dir
}

#[tokio::test]
async fn clone_registers_a_project_from_a_url() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let source = upstream(work.path(), "tool");
    let parent = work.path().join("clones");
    let url = file_url(&source);

    let (status, check) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone/check",
            Some(json!({ "remoteUrl": url, "destinationParent": p(&parent) })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{check}");
    assert_eq!(check["path"], p(&parent.join("tool")));
    assert_eq!(check["exists"], false);

    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone",
            Some(json!({ "remoteUrl": url, "destinationParent": p(&parent), "name": "The Tool" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let checkout = parent.join("tool");
    assert_eq!(body["project"]["id"], "tool");
    assert_eq!(body["project"]["name"], "The Tool");
    assert_eq!(body["project"]["path"], p(&checkout));
    assert_eq!(body["project"]["repo"], url);
    assert_eq!(
        std::fs::read_to_string(checkout.join("README.md"))
            .unwrap()
            .trim(),
        "hello"
    );
    assert!(
        !checkout.join(".git").join(".orc-clone-prepared").exists(),
        "a registered clone keeps no marker"
    );
    let leftovers: Vec<_> = std::fs::read_dir(&parent)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        leftovers,
        vec!["tool".to_string()],
        "no staging folder left"
    );

    // The destination now exists: check says so (and offers reuse), clone refuses.
    let (_, check) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone/check",
            Some(json!({ "remoteUrl": url, "destinationParent": p(&parent) })),
        )
        .await;
    assert_eq!(check["exists"], true);
    assert_eq!(check["canUseExisting"], true);
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone",
            Some(json!({ "remoteUrl": url, "destinationParent": p(&parent) })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "CLONE_DESTINATION_EXISTS");
    d.stop().await;
}

#[tokio::test]
async fn clone_defaults_to_the_homes_repos_folder() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let source = upstream(work.path(), "site");
    let (_, info) = d.json(reqwest::Method::GET, "/daemon", None).await;
    let home = PathBuf::from(info["home"].as_str().unwrap());

    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone",
            Some(json!({ "remoteUrl": file_url(&source) })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["project"]["path"], p(&home.join("repos").join("site")));
    d.stop().await;
}

#[tokio::test]
async fn clone_failures_leave_nothing_behind() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let parent = work.path().join("clones");

    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone",
            Some(json!({
                "remoteUrl": file_url(&work.path().join("missing")),
                "destinationParent": p(&parent),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "GIT_CLONE_FAILED");
    let left = std::fs::read_dir(&parent).map(|r| r.count()).unwrap_or(0);
    assert_eq!(left, 0, "no staging folder left");

    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone",
            Some(json!({ "remoteUrl": "https://me:secret@forgejo.example/me/app.git" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "GIT_URL_CONTAINS_CREDENTIALS");

    // An empty repository clones but cannot be a project; its checkout goes.
    let empty = repo(work.path(), "empty", true);
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone",
            Some(json!({ "remoteUrl": file_url(&empty), "destinationParent": p(&parent) })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "CLONE_EMPTY_REPOSITORY");
    assert!(!parent.join("empty").exists());
    d.stop().await;
}

/// The two-step flow: a streamed preparation, then registering it (only with
/// its own id), or cleaning it up.
#[tokio::test]
async fn prepared_clones_stream_then_register_or_clean_up() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let source = upstream(work.path(), "api");
    let parent = work.path().join("clones");

    let text = d
        .req(reqwest::Method::POST, "/projects/clone/prepare/stream")
        .json(&json!({ "remoteUrl": file_url(&source), "destinationParent": p(&parent) }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let frames: Vec<Value> = text
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .map(|d| serde_json::from_str(d).unwrap())
        .collect();
    let last = frames
        .last()
        .unwrap_or_else(|| panic!("no frames in {text:?}"));
    for progress in &frames[..frames.len() - 1] {
        assert!(progress["progress"]["phase"].is_string(), "{progress}");
        assert_eq!(progress["progress"]["attempt"], 1);
    }
    let result = &last["result"];
    let checkout = parent.join("api");
    assert_eq!(result["path"], p(&checkout), "{last}");
    let preparation_id = result["preparationId"].as_str().unwrap().to_string();
    assert_eq!(preparation_id.len(), 64);

    let (status, body) = d
        .add(json!({ "path": p(&checkout), "clonePreparationId": "ab".repeat(32) }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "CLONE_PREPARATION_MISMATCH");
    let (status, body) = d
        .add(json!({ "path": p(&checkout), "clonePreparationId": preparation_id }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // Registered: cleanup leaves it alone.
    let (status, _) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone/cleanup",
            Some(json!({ "path": p(&checkout), "preparationId": preparation_id })),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(checkout.join("README.md").exists());

    // A second preparation, abandoned: cleanup removes it.
    let other = upstream(work.path(), "web");
    let (status, prepared) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone/prepare",
            Some(json!({ "remoteUrl": file_url(&other), "destinationParent": p(&parent) })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{prepared}");
    let web = parent.join("web");
    assert!(web.join("README.md").exists());
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone/cleanup",
            Some(json!({ "path": p(&web), "preparationId": "cd".repeat(32) })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(web.exists());
    let (status, _) = d
        .json(
            reqwest::Method::POST,
            "/projects/clone/cleanup",
            Some(json!({ "path": p(&web), "preparationId": prepared["preparationId"] })),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!web.exists());
    d.stop().await;
}

#[tokio::test]
async fn fs_dirs_lists_the_daemons_folders() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    upstream(work.path(), "repo-a");
    std::fs::create_dir(work.path().join("plain")).unwrap();
    std::fs::create_dir(work.path().join(".secret")).unwrap();

    let (status, body) = d
        .json(
            reqwest::Method::GET,
            format!("/fs/dirs?path={}", urlencode(&p(work.path()))),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entries: Vec<(String, bool)> = body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap().to_string(),
                e["gitRepo"] == true,
            )
        })
        .collect();
    assert_eq!(
        entries,
        vec![("plain".to_string(), false), ("repo-a".to_string(), true)]
    );

    let (status, body) = d
        .json(reqwest::Method::GET, "/fs/dirs?path=relative", None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "FS_PATH_NOT_ABSOLUTE");
    d.stop().await;
}

fn urlencode(raw: &str) -> String {
    raw.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A client that goes away mid-clone cancels it: git is ended and its
/// staging folder removed.
#[tokio::test]
async fn a_dropped_clone_request_cancels_the_clone() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let parent = work.path().join("clones");

    // An HTTP "server" that accepts and never answers: git waits on it.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let held = tokio::spawn(async move {
        let mut conns = Vec::new();
        while let Ok((conn, _)) = listener.accept().await {
            conns.push(conn);
        }
    });

    let staging = || -> Vec<String> {
        std::fs::read_dir(&parent)
            .map(|r| {
                r.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    };
    let response = d
        .req(reqwest::Method::POST, "/projects/clone/prepare/stream")
        .json(&json!({
            "remoteUrl": format!("http://127.0.0.1:{port}/me/slow.git"),
            "destinationParent": p(&parent),
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !staging().iter().any(|n| n.starts_with(".orc-clone-")) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "git never started: {:?}",
            staging()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Still running: git waits on the silent server, not failing by itself.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        staging().iter().any(|n| n.starts_with(".orc-clone-")),
        "the clone ended before it was cancelled"
    );

    drop(response);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !staging().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the staging folder outlived the request: {:?}",
            staging()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    held.abort();
    d.stop().await;
}

// ── Schedules ───────────────────────────────────────────────────────────────

async fn create_schedule(d: &Daemon, body: Value) -> (StatusCode, Value) {
    d.json(reqwest::Method::POST, "/schedules", Some(body))
        .await
}

async fn schedule_runs(d: &Daemon, id: &str) -> Vec<Value> {
    let (status, body) = d
        .json(reqwest::Method::GET, format!("/schedules/{id}/runs"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["runs"].as_array().unwrap().clone()
}

/// Polls a schedule's runs until `done` holds (10 s at most).
async fn wait_for_runs(d: &Daemon, id: &str, done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let runs = schedule_runs(d, id).await;
        if done(&runs) {
            return runs;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for the runs of {id}: {runs:#?}"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

#[tokio::test]
async fn schedules_are_checked_listed_changed_and_deleted() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "scheduled").await;

    let bad = [
        (
            json!({ "prompt": "hi", "cron": "0 9 * * *" }),
            "PROJECT_ID_REQUIRED",
        ),
        (
            json!({ "projectId": project_id, "cron": "0 9 * * *" }),
            "SCHEDULE_PROMPT_REQUIRED",
        ),
        (
            json!({ "projectId": project_id, "prompt": "hi" }),
            "SCHEDULE_TRIGGER_REQUIRED",
        ),
        (
            json!({ "projectId": project_id, "prompt": "hi", "cron": "nope" }),
            "INVALID_CRON",
        ),
        (
            json!({ "projectId": project_id, "prompt": "hi", "cron": "0 9 * * *", "timezone": "Nowhere" }),
            "INVALID_TIMEZONE",
        ),
        (
            json!({ "projectId": project_id, "prompt": "hi", "runAt": "2020-01-01T00:00:00Z" }),
            "RUN_AT_IN_PAST",
        ),
        (
            json!({ "projectId": project_id, "prompt": "hi", "cron": "0 9 * * *", "harness": "nope" }),
            "UNKNOWN_HARNESS",
        ),
        (
            json!({ "projectId": project_id, "prompt": "hi", "cron": "0 9 * * *", "permissionMode": "yolo" }),
            "INVALID_PERMISSION_MODE",
        ),
        (
            json!({ "projectId": "nope", "prompt": "hi", "cron": "0 9 * * *" }),
            "PROJECT_NOT_FOUND",
        ),
        (
            json!({ "projectId": project_id, "prompt": "hi", "cron": "0 9 * * *", "sessionId": "nope" }),
            "SESSION_NOT_FOUND",
        ),
    ];
    for (body, code) in bad {
        let (status, err) = create_schedule(&d, body.clone()).await;
        assert!(status.is_client_error(), "{body}: {status} {err}");
        assert_eq!(err["code"], code, "{body}: {err}");
    }

    let (status, body) = create_schedule(
        &d,
        json!({
            "projectId": project_id,
            "prompt": "Triage the open PRs\nand summarise them",
            "cron": "0 9 * * 1-5",
            "timezone": "Europe/Stockholm",
            "permissionMode": "auto",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let s = &body["schedule"];
    let id = s["id"].as_str().unwrap().to_string();
    assert_eq!(s["name"], "Triage the open PRs", "named after the prompt");
    assert_eq!(s["enabled"], true);
    assert_eq!(s["permissionMode"], "auto");
    let next: chrono::DateTime<chrono::Utc> = s["nextRunAt"].as_str().unwrap().parse().unwrap();
    assert!(next > chrono::Utc::now());
    assert!(s.get("lastRunAt").is_none());

    let (_, list) = d.json(reqwest::Method::GET, "/schedules", None).await;
    assert_eq!(list["schedules"].as_array().unwrap().len(), 1);
    let (_, list) = d
        .json(reqwest::Method::GET, "/schedules?project=other", None)
        .await;
    assert!(list["schedules"].as_array().unwrap().is_empty());

    // Turning it off clears the next run; on again brings it back.
    let path = format!("/schedules/{id}");
    let (status, body) = d
        .json(
            reqwest::Method::PATCH,
            &path,
            Some(json!({ "enabled": false })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["schedule"].get("nextRunAt").is_none(), "{body}");
    let (_, body) = d
        .json(
            reqwest::Method::PATCH,
            &path,
            Some(json!({ "enabled": true, "name": "Morning triage", "cron": "*/5 * * * *" })),
        )
        .await;
    assert_eq!(body["schedule"]["name"], "Morning triage");
    assert_eq!(body["schedule"]["cron"], "*/5 * * * *");
    assert!(body["schedule"]["nextRunAt"].is_string());
    let (status, err) = d
        .json(
            reqwest::Method::PATCH,
            &path,
            Some(json!({ "cron": "bad" })),
        )
        .await;
    assert_eq!(
        (status, err["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("INVALID_CRON"))
    );

    let (status, _) = d.json(reqwest::Method::DELETE, &path, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, err) = d.json(reqwest::Method::GET, &path, None).await;
    assert_eq!(
        (status, err["code"].as_str()),
        (StatusCode::NOT_FOUND, Some("SCHEDULE_NOT_FOUND"))
    );

    // Removing the project takes its schedules with it.
    create_schedule(
        &d,
        json!({ "projectId": project_id, "prompt": "hi", "cron": "0 9 * * *" }),
    )
    .await;
    d.json(
        reqwest::Method::DELETE,
        format!("/projects/{project_id}"),
        None,
    )
    .await;
    let (_, list) = d.json(reqwest::Method::GET, "/schedules", None).await;
    assert!(list["schedules"].as_array().unwrap().is_empty(), "{list}");
    d.stop().await;
}

#[tokio::test]
async fn a_one_off_schedule_starts_a_chat_when_it_is_due() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "scheduled-once").await;

    let at = chrono::Utc::now() + chrono::TimeDelta::seconds(1);
    let (status, body) = create_schedule(
        &d,
        json!({ "projectId": project_id, "name": "Soon", "prompt": "good morning", "runAt": at }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["schedule"]["id"].as_str().unwrap().to_string();

    let runs = wait_for_runs(&d, &id, |runs| {
        runs.iter().any(|r| r["sessionId"].is_string())
    })
    .await;
    assert_eq!(runs.len(), 1, "{runs:#?}");
    assert_eq!(runs[0]["status"], "started");
    let sid = runs[0]["sessionId"].as_str().unwrap().to_string();
    let conv = wait_for(&d, &sid, "the scheduled turn", |c| all_done(c, 1)).await;
    assert_eq!(texts(&conv, "user"), ["good morning"]);
    assert_eq!(session(&d, &sid).await["displayName"], "Soon");

    // A one-off is done once it has run.
    let (_, body) = d
        .json(reqwest::Method::GET, format!("/schedules/{id}"), None)
        .await;
    assert_eq!(body["schedule"]["enabled"], false, "{body}");
    assert!(body["schedule"].get("nextRunAt").is_none(), "{body}");
    assert!(body["schedule"]["lastRunAt"].is_string(), "{body}");
    d.stop().await;
}

#[tokio::test]
async fn a_scheduled_message_does_not_reopen_a_chat_that_was_put_away() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "scheduled-away").await;
    let chat = spawn_chat(&d, &project_id, "hello").await;
    wait_for(&d, &chat, "the first turn", |c| all_done(c, 1)).await;
    let soon = || chrono::Utc::now() + chrono::TimeDelta::milliseconds(300);

    // Archived: the run is skipped and the chat stays archived.
    let archive = format!("/sessions/{chat}/done");
    d.json(reqwest::Method::POST, &archive, None).await;
    let (status, body) = create_schedule(
        &d,
        json!({ "projectId": project_id, "prompt": "any news?", "runAt": soon(), "sessionId": chat }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["schedule"]["id"].as_str().unwrap().to_string();
    let path = format!("/schedules/{id}");
    let runs = wait_for_runs(&d, &id, |r| r.len() == 1).await;
    assert_eq!(runs[0]["status"], "skipped", "{runs:?}");
    assert!(
        runs[0]["note"].as_str().unwrap().contains("archived"),
        "{runs:?}"
    );
    let session = format!("/sessions/{chat}");
    let (_, body) = d.json(reqwest::Method::GET, &session, None).await;
    assert!(body["session"]["doneAt"].is_string(), "{body}");

    // The one-off is over. Changing its prompt leaves it so; a new time puts
    // it back on. Marked done: skipped too, and the end keeps its time.
    let (_, body) = d
        .json(
            reqwest::Method::PATCH,
            &path,
            Some(json!({ "prompt": "still there?" })),
        )
        .await;
    assert_eq!(body["schedule"]["enabled"], false, "{body}");
    let (_, body) = d
        .json(
            reqwest::Method::POST,
            format!("/sessions/{chat}/finish"),
            None,
        )
        .await;
    let ends = body["session"]["endsAt"].clone();
    assert!(ends.is_string(), "{body}");
    let (status, body) = d
        .json(
            reqwest::Method::PATCH,
            &path,
            Some(json!({ "runAt": soon() })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["schedule"]["enabled"], true, "{body}");
    let runs = wait_for_runs(&d, &id, |r| r.len() == 2).await;
    assert_eq!(runs[0]["status"], "skipped", "{runs:?}");
    let (_, body) = d.json(reqwest::Method::GET, &session, None).await;
    assert_eq!(body["session"]["endsAt"], ends, "{body}");

    // Reopened: it sends again.
    d.json(
        reqwest::Method::DELETE,
        format!("/sessions/{chat}/finish"),
        None,
    )
    .await;
    d.json(
        reqwest::Method::PATCH,
        &path,
        Some(json!({ "runAt": soon() })),
    )
    .await;
    let conv = wait_for(&d, &chat, "the scheduled message", |c| all_done(c, 2)).await;
    assert_eq!(texts(&conv, "user"), ["hello", "still there?"]);

    // A schedule that was turned off on purpose stays off when it is retimed.
    let (_, body) = create_schedule(
        &d,
        json!({ "projectId": project_id, "prompt": "nightly", "cron": "0 3 * * *" }),
    )
    .await;
    let path = format!("/schedules/{}", body["schedule"]["id"].as_str().unwrap());
    d.json(
        reqwest::Method::PATCH,
        &path,
        Some(json!({ "enabled": false })),
    )
    .await;
    let (_, body) = d
        .json(
            reqwest::Method::PATCH,
            &path,
            Some(json!({ "cron": "0 4 * * *" })),
        )
        .await;
    assert_eq!(body["schedule"]["enabled"], false, "{body}");
    d.stop().await;
}

/// A plain chat's agent is told when each message was sent, on the sender's
/// clock; the message itself is kept as written. A coding chat's is not told.
#[tokio::test]
async fn a_plain_chat_is_told_when_its_messages_were_sent() {
    let d = Daemon::start().await;
    let (status, body) = spawn_plain_chat(
        &d,
        json!({ "prompt": "sentnote one", "timeZone": "Asia/Tokyo", "locale": "sv-SE" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["session"]["id"].as_str().unwrap().to_string();
    let message = json!({ "text": "sentnote two", "timeZone": "Asia/Kolkata" });
    let path = format!("/sessions/{sid}/conversation/messages");
    let (status, body) = d.json(reqwest::Method::POST, &path, Some(message)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    // An older app names no timezone.
    send(&d, &sid, "sentnote three").await;
    let conv = wait_for(&d, &sid, "the replies", |c| all_done(c, 3)).await;
    assert_eq!(
        texts(&conv, "user"),
        ["sentnote one", "sentnote two", "sentnote three"]
    );
    let replies = texts(&conv, "assistant");
    for (reply, expected) in replies.iter().zip([
        "(Asia/Tokyo, UTC+09:00). Region: sv-SE.]",
        "(Asia/Kolkata, UTC+05:30).]",
        "(the server's clock, UTC",
    ]) {
        assert!(
            reply.contains("[Sent: ") && reply.contains(expected),
            "{reply}"
        );
    }

    // A scheduled message is on its schedule's clock.
    let (status, body) = create_schedule(
        &d,
        json!({ "kind": "chat", "prompt": "sentnote", "cron": "0 7 * * *", "timezone": "Asia/Tokyo" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["schedule"]["id"].as_str().unwrap();
    let (_, body) = d
        .json(reqwest::Method::POST, format!("/schedules/{id}/run"), None)
        .await;
    let sid = body["run"]["sessionId"].as_str().unwrap().to_string();
    let conv = wait_for(&d, &sid, "the scheduled reply", |c| all_done(c, 1)).await;
    let reply = &texts(&conv, "assistant")[0];
    assert!(reply.contains("(Asia/Tokyo, UTC+09:00).]"), "{reply}");

    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "coder").await;
    let coder = spawn_chat(&d, &project_id, "sentnote").await;
    let conv = wait_for(&d, &coder, "the coder's reply", |c| all_done(c, 1)).await;
    let reply = &texts(&conv, "assistant")[0];
    assert!(reply.contains("[none]"), "{reply}");
}

/// A schedule of plain chats has no project: it starts a plain chat (with the
/// chat profile), or sends to one, and only plain chats are its targets.
#[tokio::test]
async fn schedules_of_plain_chats() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();

    let (status, body) = create_schedule(
        &d,
        json!({ "kind": "chat", "prompt": "profile", "cron": "0 7 * * *" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["schedule"]["kind"], "chat");
    assert_eq!(body["schedule"]["projectId"], "");
    let morning = body["schedule"]["id"].as_str().unwrap().to_string();
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            format!("/schedules/{morning}/run"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let sid = body["run"]["sessionId"].as_str().unwrap().to_string();
    assert!(sid.starts_with("chat-"), "{sid}");
    let conv = wait_for(&d, &sid, "the scheduled plain chat", |c| all_done(c, 1)).await;
    assert_eq!(texts(&conv, "assistant"), ["profile: chat"]);
    let s = session(&d, &sid).await;
    assert_eq!(s["workspace"]["kind"], "chat");
    assert_eq!(s["displayName"], "profile");

    // A follow-up on a plain chat sends to it.
    let (status, body) = create_schedule(
        &d,
        json!({ "kind": "chat", "prompt": "any news?", "cron": "0 * * * *", "sessionId": sid }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let follow_up = body["schedule"]["id"].as_str().unwrap().to_string();
    let (_, body) = d
        .json(
            reqwest::Method::POST,
            format!("/schedules/{follow_up}/run"),
            None,
        )
        .await;
    assert_eq!(body["run"]["sessionId"], sid.as_str(), "{body}");
    let conv = wait_for(&d, &sid, "the follow-up", |c| all_done(c, 2)).await;
    assert_eq!(texts(&conv, "user"), ["profile", "any news?"]);

    // Plain and coding targets do not mix; plain chats have no modes or other agents.
    let project_id = project(&d, work.path(), "coder").await;
    let coder = spawn_chat(&d, &project_id, "hello").await;
    let refused = [
        (
            json!({ "kind": "chat", "prompt": "x", "cron": "0 * * * *", "sessionId": coder }),
            "SESSION_PROJECT_MISMATCH",
        ),
        (
            json!({ "projectId": project_id, "prompt": "x", "cron": "0 * * * *", "sessionId": sid }),
            "SESSION_PROJECT_MISMATCH",
        ),
        (
            json!({ "kind": "chat", "prompt": "x", "cron": "0 * * * *", "harness": "cursor" }),
            "HARNESS_NOT_SUPPORTED",
        ),
        (
            json!({ "kind": "chat", "prompt": "x", "cron": "0 * * * *", "permissionMode": "auto" }),
            "INVALID_PERMISSION_MODE",
        ),
        (
            json!({ "kind": "nope", "prompt": "x", "cron": "0 * * * *" }),
            "KIND_NOT_SUPPORTED",
        ),
        (
            json!({ "prompt": "x", "cron": "0 * * * *" }),
            "PROJECT_ID_REQUIRED",
        ),
    ];
    for (body, code) in refused {
        let (status, answer) = create_schedule(&d, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} → {answer}");
        assert_eq!(answer["code"], code, "{body} → {answer}");
    }
    let (status, body) = d
        .json(
            reqwest::Method::PATCH,
            format!("/schedules/{morning}"),
            Some(json!({ "planMode": true })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // A coding schedule says so.
    let (_, body) = create_schedule(
        &d,
        json!({ "projectId": project_id, "prompt": "nightly", "cron": "0 3 * * *" }),
    )
    .await;
    assert_eq!(body["schedule"]["kind"], "code");
    d.stop().await;
}

#[tokio::test]
async fn running_a_schedule_now_and_continuing_a_chat() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "scheduled-now").await;

    // A recurring schedule run by hand keeps its timetable.
    let (_, body) = create_schedule(
        &d,
        json!({ "projectId": project_id, "prompt": "nightly check", "cron": "0 3 * * *" }),
    )
    .await;
    let nightly = body["schedule"]["id"].as_str().unwrap().to_string();
    let next = body["schedule"]["nextRunAt"].clone();
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            format!("/schedules/{nightly}/run"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["run"]["status"], "started", "{body}");
    let sid = body["run"]["sessionId"].as_str().unwrap().to_string();
    wait_for(&d, &sid, "the hand-run turn", |c| all_done(c, 1)).await;
    let (_, body) = d
        .json(reqwest::Method::GET, format!("/schedules/{nightly}"), None)
        .await;
    assert_eq!(body["schedule"]["nextRunAt"], next);

    // A schedule aimed at a chat sends it the prompt.
    let chat = spawn_chat(&d, &project_id, "hello").await;
    wait_for(&d, &chat, "the first turn", |c| all_done(c, 1)).await;
    let (status, body) = create_schedule(
        &d,
        json!({ "projectId": project_id, "prompt": "any news?", "cron": "0 * * * *", "sessionId": chat }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let follow_up = body["schedule"]["id"].as_str().unwrap().to_string();
    assert_eq!(body["schedule"]["sessionId"], chat.as_str());
    let (_, body) = d
        .json(
            reqwest::Method::POST,
            format!("/schedules/{follow_up}/run"),
            None,
        )
        .await;
    assert_eq!(body["run"]["sessionId"], chat.as_str(), "{body}");
    let conv = wait_for(&d, &chat, "the scheduled message", |c| all_done(c, 2)).await;
    assert_eq!(texts(&conv, "user"), ["hello", "any news?"]);

    // Once the chat has ended, the run fails and the schedule turns off.
    d.json(reqwest::Method::DELETE, format!("/sessions/{chat}"), None)
        .await;
    let (_, body) = d
        .json(
            reqwest::Method::POST,
            format!("/schedules/{follow_up}/run"),
            None,
        )
        .await;
    assert_eq!(body["run"]["status"], "failed", "{body}");
    assert!(body["run"]["note"].is_string(), "{body}");
    let (_, body) = d
        .json(
            reqwest::Method::GET,
            format!("/schedules/{follow_up}"),
            None,
        )
        .await;
    assert_eq!(body["schedule"]["enabled"], false, "{body}");
    let runs = schedule_runs(&d, &follow_up).await;
    assert_eq!(
        runs.iter()
            .map(|r| r["status"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["failed", "started"],
        "newest first"
    );
    d.stop().await;
}

#[tokio::test]
async fn a_chat_reports_its_uncommitted_files_and_commits() {
    let d = Daemon::start().await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "gitty").await;
    let sid = spawn_chat(&d, &project_id, "hello").await;
    wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;
    let view = session(&d, &sid).await;
    let dir = PathBuf::from(view["workspacePath"].as_str().unwrap());
    std::fs::write(dir.join("done.txt"), "a\n").unwrap();
    git(&dir, &["add", "done.txt"]);
    git(&dir, &["commit", "-q", "-m", "feat: done"]);
    std::fs::write(dir.join("done.txt"), "a\nb\n").unwrap();

    let get = async |path: String| d.json(reqwest::Method::GET, path, None).await;
    let (status, body) = get(format!("/sessions/{sid}/workspace/git")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["branch"], view["branch"]);
    assert_eq!(body["base"]["ref"], view["workspace"]["base"]["ref"]);
    assert_eq!(body["commitsTotal"], 1);
    assert_eq!(body["commits"][0]["subject"], "feat: done");
    assert_eq!(
        body["files"],
        json!([{ "path": "done.txt", "status": "modified", "additions": 1, "deletions": 0 }])
    );

    let commit = format!("/sessions/{sid}/workspace/git/commit");
    let sha = body["commits"][0]["sha"].as_str().unwrap().to_string();
    let (status, body) = get(format!("{commit}?sha={sha}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["sha"], sha.as_str());
    assert_eq!(body["subject"], "feat: done");
    assert_eq!(body["filesTotal"], 1);
    let (status, body) = get(format!("{commit}/file?sha={sha}&path=done.txt")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "path": "done.txt", "status": "added", "newText": "a\n" })
    );
    let (status, _) = get(format!("{commit}/file?sha={sha}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = get(format!("{commit}?sha=HEAD")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "COMMIT_NOT_FOUND");

    let (status, body) = get(format!("/sessions/{sid}/workspace/git/file?path=done.txt")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["newText"], "a\nb\n");
    let (status, _) = get(format!("/sessions/{sid}/workspace/git/file")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = get("/sessions/nope/workspace/git".into()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Its repository is on no code host, so nobody is asked.
    let pr = format!("/sessions/{sid}/pr");
    let (status, body) = get(format!("{pr}?refresh=true")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "sessionId": sid, "prs": [], "linkedPrs": [] })
    );
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            pr.clone(),
            Some(json!({ "pr": "#1" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "NO_FORGE_REMOTE");
    let (status, body) = d
        .json(reqwest::Method::DELETE, format!("{pr}?url=x"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], "PR_NOT_ATTACHED");
    d.stop().await;
}

/// The agent of a coding chat gets orc's own tools, through `orcd mcp`, with a
/// key that opens nothing else.
#[tokio::test]
async fn an_agent_has_tools_for_its_own_chats_pull_requests() {
    let home = tempfile::tempdir().unwrap();
    let agents = AgentSettings {
        orcd_executable: Some(env!("CARGO_BIN_EXE_orcd").into()),
        ..fake_agent()
    };
    let d = Daemon::start_in(home.path().join("orcd"), agents).await;
    let work = tempfile::tempdir().unwrap();
    let project_id = project(&d, work.path(), "tooled").await;
    let sid = spawn_chat(&d, &project_id, "tool list_attached_pull_requests").await;
    let conv = wait_for(&d, &sid, "the list", |c| all_done(c, 1)).await;
    assert_eq!(
        texts(&conv, "assistant"),
        ["3 tools, error false: No pull requests are attached to this chat."]
    );
    // What goes wrong is told to the agent.
    send(&d, &sid, "tool attach_pull_request #1").await;
    let conv = wait_for(&d, &sid, "the attach", |c| all_done(c, 2)).await;
    let reply = texts(&conv, "assistant").last().unwrap().clone();
    assert!(
        reply.starts_with("3 tools, error true: This chat's repository has no GitHub remote."),
        "{reply}"
    );

    // Neither token opens the other's door.
    let root = d.base.strip_suffix("/api/v1").unwrap();
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    for key in [TOKEN.to_string(), format!("{sid}.{}", "0".repeat(64))] {
        let res = d
            .client
            .post(format!("{root}{}", orc_daemon::agent_tools::PATH))
            .bearer_auth(key)
            .json(&ping)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    }

    // A plain chat has only its web tools.
    let (_, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions",
            Some(json!({ "kind": "chat", "prompt": "tool list_attached_pull_requests" })),
        )
        .await;
    let plain = body["session"]["id"].as_str().unwrap().to_string();
    let conv = wait_for(&d, &plain, "the plain chat", |c| all_done(c, 1)).await;
    assert_eq!(texts(&conv, "assistant"), ["no tools"]);
    d.stop().await;
}

async fn upload(d: &Daemon, name: &str, data: Vec<u8>) -> (StatusCode, Value) {
    let res = d
        .req(reqwest::Method::POST, "/attachments")
        .query(&[("name", name)])
        .body(data)
        .send()
        .await
        .unwrap();
    (res.status(), res.json().await.unwrap())
}

/// The path of the file called `name` in what the agent was told.
fn told_path(reply: &str, name: &str) -> PathBuf {
    let line = reply
        .lines()
        .find(|l| l.starts_with("- ") && l.contains(name))
        .unwrap_or_else(|| panic!("{name} in {reply}"));
    PathBuf::from(line[2..].split(" (").next().unwrap())
}

/// Any file can go with a message: it is uploaded, the agent is told where it
/// is, and it is removed when the chat ends.
#[tokio::test]
async fn messages_carry_files() {
    let work = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), fake_agent()).await;
    let project_id = project(&d, work.path(), "filer").await;

    // With a new chat's first message, which can be files alone.
    let (status, body) = upload(&d, "../data 1.bin", vec![0, 159, 146]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["file"]["name"], "data 1.bin");
    assert_eq!(body["file"]["size"], 3);
    let first = body["file"]["id"].clone();
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions",
            Some(json!({ "projectId": project_id, "files": [first] })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["session"]["id"].as_str().unwrap().to_string();
    let conv = wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;
    let path = told_path(&texts(&conv, "assistant")[0], "data 1.bin");
    assert_eq!(std::fs::read(&path).unwrap(), [0, 159, 146]);
    assert!(path.starts_with(home.path()), "{path:?}");
    // The user's own message is only what they wrote, and names its files.
    assert_eq!(texts(&conv, "user"), [""]);
    let user = &conv["messages"][0];
    assert_eq!(
        user["files"],
        json!([{ "id": first, "name": "data 1.bin", "size": 3 }])
    );

    // With a later message; sending it again does not need the upload again.
    let (_, body) = upload(&d, "notes.txt", b"hi".to_vec()).await;
    let second = body["file"]["id"].clone();
    let post = |body: Value| {
        d.json(
            reqwest::Method::POST,
            format!("/sessions/{sid}/conversation/messages"),
            Some(body),
        )
    };
    let message = json!({ "text": "see this", "clientMessageId": "m1", "files": [second] });
    let (status, body) = post(message.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let (status, body) = post(message).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["duplicate"], true);
    let conv = wait_for(&d, &sid, "the second turn", |c| all_done(c, 2)).await;
    let reply = &texts(&conv, "assistant")[1];
    assert!(reply.contains("see this\n\nAttached files:\n- "), "{reply}");
    assert!(told_path(reply, "notes.txt").is_file());
    assert_eq!(texts(&conv, "user")[1], "see this");

    // Refused: a file already sent, unknown ones, too many, an empty one, one too large.
    for files in [json!([second]), json!(["../x"]), json!(["file-1"])] {
        let (status, body) = post(json!({ "text": "x", "files": files })).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::BAD_REQUEST, Some("ATTACHMENT_NOT_FOUND"))
        );
    }
    let (status, body) = post(json!({ "text": "x", "files": vec!["file-1"; 11] })).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("TOO_MANY_ATTACHMENTS"))
    );
    let (status, body) = upload(&d, "empty", Vec::new()).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("INVALID_ATTACHMENT_DATA"))
    );
    let (status, body) = upload(&d, "big", vec![1; 50 * 1024 * 1024 + 1]).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("ATTACHMENT_TOO_LARGE"))
    );
    assert_eq!(turn_states(&conversation(&d, &sid).await).len(), 2);

    // Ending the chat removes its files; the conversation still names them.
    let (status, _) = d
        .json(reqwest::Method::DELETE, format!("/sessions/{sid}"), None)
        .await;
    assert!(status.is_success());
    retired(&d, &sid).await;
    assert!(!path.exists());
    assert_eq!(
        conversation(&d, &sid).await["messages"][0]["files"][0]["name"],
        "data 1.bin"
    );
    d.stop().await;
}

#[tokio::test]
async fn a_plain_chat_carries_files() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), fake_agent()).await;
    let (_, body) = upload(&d, "paper.pdf", b"%PDF-".to_vec()).await;
    let (status, body) = spawn_plain_chat(
        &d,
        json!({ "prompt": "sum up", "files": [body["file"]["id"]] }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let sid = body["session"]["id"].as_str().unwrap().to_string();
    let conv = wait_for(&d, &sid, "the first turn", |c| all_done(c, 1)).await;
    assert!(told_path(&texts(&conv, "assistant")[0], "paper.pdf").is_file());
    d.stop().await;
}

/// Bots need the daemon's own program for their tools.
fn bot_agent() -> AgentSettings {
    AgentSettings {
        orcd_executable: Some(env!("CARGO_BIN_EXE_orcd").into()),
        ..fake_agent()
    }
}

async fn new_bot(d: &Daemon, body: Value) -> Value {
    let (status, body) = d.json(reqwest::Method::POST, "/bots", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["bot"].clone()
}

async fn bot(d: &Daemon, id: &str) -> Value {
    let (status, body) = d
        .json(reqwest::Method::GET, format!("/bots/{id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["bot"].clone()
}

async fn bot_tasks(d: &Daemon, id: &str) -> Vec<Value> {
    let (status, body) = d
        .json(reqwest::Method::GET, format!("/bots/{id}/tasks"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["tasks"].as_array().unwrap().clone()
}

/// The messages in a bot's chat that brought a task's result.
fn results(conv: &Value) -> Vec<String> {
    conv["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["origin"] == "task")
        .map(|m| m["text"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_bot_is_made_changed_and_removed() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let made = new_bot(
        &d,
        json!({ "name": " Ada ", "role": "Finds papers", "instructions": "Be brief.",
            "color": "violet", "shape": "cloud" }),
    )
    .await;
    let id = made["id"].as_str().unwrap().to_string();
    assert_eq!(id, "bot-1");
    assert_eq!(made["name"], "Ada");
    assert_eq!(made["color"], "violet");
    assert_eq!(made["unread"], false);
    assert_eq!(made["session"]["status"], "idle");
    assert_eq!(made["session"]["workspace"]["kind"], "bot");
    let folder = PathBuf::from(made["session"]["workspacePath"].as_str().unwrap());
    assert!(
        folder.ends_with(Path::new("bots").join("bot-1")),
        "{folder:?}"
    );
    assert!(folder.is_dir());

    send(&d, &id, "profile").await;
    send(&d, &id, "persona").await;
    let conv = wait_for(&d, &id, "who it is", |c| all_done(c, 2)).await;
    assert_eq!(
        texts(&conv, "assistant"),
        [
            "profile: bot",
            "Your name is Ada. Your job: Finds papers\n\nHow the user wants you to work:\nBe brief."
        ]
    );

    // It is not a chat: it has a list of its own and does not end like one.
    let (_, body) = d.json(reqwest::Method::GET, "/sessions", None).await;
    assert_eq!(body["sessions"], json!([]));
    for (method, path) in [
        (reqwest::Method::DELETE, format!("/sessions/{id}")),
        (reqwest::Method::POST, format!("/sessions/{id}/done")),
        (reqwest::Method::POST, format!("/sessions/{id}/finish")),
    ] {
        let (status, body) = d.json(method, path, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "BOT_SESSION");
    }
    let (status, body) = patch_settings(&d, &id, json!({ "approvalMode": "auto" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // What it said is unread until the user has seen it.
    let view = bot(&d, &id).await;
    assert_eq!(view["unread"], true);
    assert_eq!(view["lastMessage"]["role"], "assistant");
    let (status, body) = d
        .json(
            reqwest::Method::PATCH,
            format!("/bots/{id}"),
            Some(json!({ "readSequence": 9999, "pinned": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["bot"]["unread"], false);
    assert_eq!(body["bot"]["pinned"], true);
    assert_eq!(body["bot"]["role"], "Finds papers", "the rest stays");

    // A change reaches the agent that is running, in the same conversation.
    let (status, body) = d
        .json(
            reqwest::Method::PATCH,
            format!("/bots/{id}"),
            Some(json!({ "name": "Grace", "instructions": "" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    send(&d, &id, "persona").await;
    send(&d, &id, "hello").await;
    let conv = wait_for(&d, &id, "who it is now", |c| all_done(c, 4)).await;
    assert_eq!(
        texts(&conv, "assistant")[2..],
        [
            "Your name is Grace. Your job: Finds papers",
            "(resumed) You said: hello."
        ]
    );
    assert_eq!(bot(&d, &id).await["name"], "Grace", "no title replaces it");

    for (body, code) in [
        (json!({ "name": "  " }), "BOT_NAME_REQUIRED"),
        (
            json!({ "name": "x", "role": "y".repeat(300) }),
            "BOT_FIELD_TOO_LONG",
        ),
        (json!({ "name": "x", "color": "<b>" }), "BOT_LOOK_INVALID"),
        (json!({ "name": "x", "model": "nope" }), "MODEL_NOT_OFFERED"),
    ] {
        let (status, answer) = d.json(reqwest::Method::POST, "/bots", Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["code"], code);
    }

    let (status, _) = d
        .json(reqwest::Method::DELETE, format!("/bots/{id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = d.json(reqwest::Method::GET, "/bots", None).await;
    assert_eq!(body["bots"], json!([]));
    assert_eq!(retired(&d, &id).await["workspace"]["state"], "removed");
    assert!(!folder.exists());
    d.stop().await;
}

/// What was said to a bot goes with it, and what its tasks did.
#[tokio::test]
async fn a_deleted_bots_conversation_is_gone() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let id = new_bot(&d, json!({ "name": "Ada" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    // With a picture, whose row belongs to its message.
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            format!("/sessions/{id}/conversation/messages"),
            Some(json!({ "text": "look at this", "attachments": [
                { "mimeType": "image/png", "data": "iVBORw0KGgo=" } ] })),
        )
        .await;
    assert!(status.is_success(), "{body}");
    let start = json!({ "title": "Secret", "instructions": "look it up" });
    send(&d, &id, &format!("tool start_task {start}")).await;
    wait_for(&d, &id, "the task's result", |c| {
        results(c).len() == 1 && all_done(c, 3)
    })
    .await;
    let task = bot_tasks(&d, &id).await[0]["id"].clone();
    let task = task.as_str().unwrap();
    assert!(!texts(&conversation(&d, task).await, "assistant").is_empty());

    let (status, body) = d
        .json(reqwest::Method::DELETE, format!("/bots/{id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for sid in [id.as_str(), task] {
        let conv = conversation(&d, sid).await;
        for part in ["messages", "activities", "turns"] {
            assert_eq!(conv[part], json!([]), "{sid} {part}");
        }
    }
    d.stop().await;
}

/// A bot hands work to a task and stays free to talk; the result comes to it
/// as a message of its own.
#[tokio::test]
async fn a_bot_talks_while_its_tasks_work() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let id = new_bot(&d, json!({ "name": "Ada", "role": "Helps" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let tool = |name: &str, args: Value| format!("tool {name} {args}");

    // One that takes a while, and meanwhile an answer from the bot.
    send(
        &d,
        &id,
        &tool(
            "start_task",
            json!({ "title": "Long one", "instructions": "go slow" }),
        ),
    )
    .await;
    send(&d, &id, "how are you?").await;
    let conv = wait_for(&d, &id, "an answer meanwhile", |c| all_done(c, 2)).await;
    let said = texts(&conv, "assistant");
    assert!(
        said[0].starts_with("10 tools, error false: Started task-2 (Long one)."),
        "{said:?}"
    );
    assert_eq!(said[1], "You said: how are you?.");
    let tasks = bot_tasks(&d, &id).await;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["id"], "task-2");
    assert_eq!(tasks[0]["state"], "running");
    assert_eq!(bot(&d, &id).await["runningTasks"], 1);

    // The user can follow it, but only the bot talks to it.
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            "/sessions/task-2/conversation/messages",
            Some(json!({ "text": "hi" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "BOT_TASK");

    // New instructions replace what it was doing; then its answer arrives.
    send(
        &d,
        &id,
        &tool(
            "message_task",
            json!({ "task": "task-2", "message": "say hi" }),
        ),
    )
    .await;
    let conv = wait_for(&d, &id, "the result", |c| {
        results(c).len() == 1 && all_done(c, 4)
    })
    .await;
    let result = "<task_result task=\"task-2\" title=\"Long one\" status=\"completed\">\n\
                  You said: say hi.\n</task_result>";
    assert_eq!(results(&conv), [result]);
    assert_eq!(
        texts(&conv, "assistant").last().unwrap(),
        &format!("You said: {result}.")
    );
    let task = conversation(&d, "task-2").await;
    assert_eq!(turn_states(&task), ["interrupted", "completed"]);
    assert_eq!(task["controller"], "hibernated", "its agent is stopped");
    assert_eq!(bot(&d, &id).await["runningTasks"], 0);

    // A finished one knows its work when it is asked again.
    send(
        &d,
        &id,
        &tool(
            "message_task",
            json!({ "task": "task-2", "message": "and again" }),
        ),
    )
    .await;
    let conv = wait_for(&d, &id, "the second result", |c| {
        results(c).len() == 2 && all_done(c, 6)
    })
    .await;
    assert!(
        results(&conv)[1].contains("(resumed) You said: and again."),
        "{conv:#}"
    );

    // Three at once, no more.
    for n in 1..=4 {
        send(
            &d,
            &id,
            &tool(
                "start_task",
                json!({ "title": format!("No {n}"), "instructions": "go slow" }),
            ),
        )
        .await;
    }
    let conv = wait_for(&d, &id, "four starts", |c| all_done(c, 10)).await;
    let last = texts(&conv, "assistant").last().unwrap().clone();
    assert!(
        last.starts_with("10 tools, error true: 3 tasks are already running"),
        "{last}"
    );

    // Stopped for good, by the user or the bot, without a word to the bot.
    let running: Vec<String> = bot_tasks(&d, &id)
        .await
        .iter()
        .filter(|t| t["state"] == "running")
        .map(|t| t["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(running.len(), 3);
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            format!("/bots/{id}/tasks/{}/stop", running[0]),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "stopped");
    send(
        &d,
        &id,
        &tool("stop_task", json!({ "task": running[1].as_str() })),
    )
    .await;
    send(
        &d,
        &id,
        &tool(
            "message_task",
            json!({ "task": running[1].as_str(), "message": "hi" }),
        ),
    )
    .await;
    send(&d, &id, &tool("check_task", json!({}))).await;
    let conv = wait_for(&d, &id, "the stops", |c| all_done(c, 13)).await;
    let said = texts(&conv, "assistant");
    assert!(said[10].contains("is stopped."), "{said:?}");
    assert!(said[11].contains("error true: This task was stopped"));
    assert_eq!(said[12].matches("(stopped, ").count(), 2, "{}", said[12]);
    assert_eq!(said[12].matches("(running, ").count(), 1, "{}", said[12]);
    assert_eq!(results(&conv).len(), 2);

    // Another bot's tasks are none of its business.
    let other = new_bot(&d, json!({ "name": "Eve" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    send(
        &d,
        &other,
        &tool("check_task", json!({ "task": running[2].as_str() })),
    )
    .await;
    let conv = wait_for(&d, &other, "a refusal", |c| all_done(c, 1)).await;
    assert!(texts(&conv, "assistant")[0].contains("error true: This bot has no such task"));

    // Removing the bot ends what still runs.
    let folder = PathBuf::from(
        bot(&d, &id).await["session"]["workspacePath"]
            .as_str()
            .unwrap(),
    );
    let (status, _) = d
        .json(reqwest::Method::DELETE, format!("/bots/{id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(session(&d, &running[2]).await["isTerminated"], true);
    retired(&d, &id).await;
    assert!(!folder.exists());
    d.stop().await;
}

/// Work under way when the daemon stops is taken up by the next one.
#[tokio::test]
async fn a_bots_task_outlives_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let id = new_bot(&d, json!({ "name": "Ada" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let args = json!({ "title": "Long one", "instructions": "go slow" });
    send(&d, &id, &format!("tool start_task {args}")).await;
    wait_for(&d, &id, "the start", |c| all_done(c, 1)).await;
    wait_for(&d, "task-2", "the work", |c| turn_states(c) == ["running"]).await;
    d.stop().await;

    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let conv = wait_for(&d, "task-2", "the work again", |c| {
        turn_states(c) == ["interrupted", "running"]
    })
    .await;
    let told = texts(&conv, "user");
    assert!(told[1].starts_with("The app was restarted"), "{told:?}");
    assert!(told[1].ends_with("go slow"), "{told:?}");
    assert_eq!(bot_tasks(&d, &id).await[0]["state"], "running");
    assert_eq!(results(&conversation(&d, &id).await).len(), 0);
    d.stop().await;
}

/// A result that waited for the bot when the daemon stopped still reaches it,
/// once.
#[tokio::test]
async fn a_result_outlives_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let id = new_bot(&d, json!({ "name": "Ada" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let args = json!({ "title": "Quick", "instructions": "say hi" });
    send(&d, &id, &format!("tool start_task {args}")).await;
    send(&d, &id, "go slow").await;
    wait_for(&d, &id, "the result to wait", |c| {
        turn_states(c) == ["completed", "running", "queued"]
    })
    .await;
    d.stop().await;

    let after = ["completed", "interrupted", "interrupted", "completed"];
    for _ in 0..2 {
        let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
        let conv = wait_for(&d, &id, "the result again", |c| turn_states(c) == after).await;
        let results = results(&conv);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0], results[1]);
        assert!(texts(&conv, "assistant").last().unwrap().contains("say hi"));
        // The next start has nothing left to send.
        d.stop().await;
    }
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(turn_states(&conversation(&d, &id).await), after);
    d.stop().await;
}

/// A bot's schedule: each run is a task of its own, and only what came of it
/// reaches the bot's chat.
#[tokio::test]
async fn a_bots_routine_runs_as_a_task() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let id = new_bot(&d, json!({ "name": "Ada" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let routine = |change: Value| {
        let mut body = json!({ "kind": "bot", "sessionId": id, "name": "News", "prompt": "the news",
            "cron": "0 9 * * *", "timezone": "Europe/Stockholm" });
        for (key, value) in change.as_object().unwrap() {
            body[key] = value.clone();
        }
        body
    };

    for (change, code) in [
        (json!({ "sessionId": null }), "SESSION_ID_REQUIRED"),
        (json!({ "sessionId": "bot-99" }), "SESSION_NOT_FOUND"),
        (json!({ "kind": "chat" }), "SESSION_PROJECT_MISMATCH"),
        (json!({ "model": "sonnet" }), "MODEL_NOT_OFFERED"),
        (
            json!({ "permissionMode": "auto" }),
            "INVALID_PERMISSION_MODE",
        ),
        // More than a task can be told: it would fail at every run.
        (
            json!({ "prompt": "x".repeat(30_001) }),
            "SCHEDULE_PROMPT_TOO_LONG",
        ),
    ] {
        let (_, body) = create_schedule(&d, routine(change)).await;
        assert_eq!(body["code"], code, "{body}");
    }
    let (status, body) = create_schedule(&d, routine(json!({}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["schedule"]["kind"], "bot");
    assert_eq!(body["schedule"]["sessionId"], id);
    let sid = body["schedule"]["id"].as_str().unwrap().to_string();
    let (_, body) = d
        .json(
            reqwest::Method::PATCH,
            format!("/schedules/{sid}"),
            Some(json!({ "prompt": "x".repeat(30_001) })),
        )
        .await;
    assert_eq!(body["code"], "SCHEDULE_PROMPT_TOO_LONG", "{body}");

    // Now: a task does it, and the bot is told.
    let run = |sid: String| {
        let d = &d;
        async move {
            let path = format!("/schedules/{sid}/run");
            let (status, body) = d.json(reqwest::Method::POST, path, None).await;
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
            body["run"].clone()
        }
    };
    let first = run(sid.clone()).await;
    assert_eq!(first["status"], "started", "{first}");
    let task = first["sessionId"].as_str().unwrap().to_string();
    let conv = wait_for(&d, &id, "the first result", |c| {
        results(c).len() == 1 && all_done(c, 1)
    })
    .await;
    assert_eq!(
        results(&conv),
        [format!(
            "<task_result task=\"{task}\" title=\"News\" routine=\"yes\" status=\"completed\">\n\
             You said: the news.\n</task_result>"
        )]
    );
    let tasks = bot_tasks(&d, &id).await;
    assert_eq!(tasks[0]["id"], task);
    assert_eq!(tasks[0]["routineId"], sid);

    // A one-off that is due runs by itself. It has no next run, so when it
    // comes due while its last run works, it waits for that one.
    let at = chrono::Utc::now() + chrono::TimeDelta::seconds(1);
    let (status, body) = create_schedule(
        &d,
        routine(json!({ "name": "Once", "prompt": "go slow", "cron": null, "runAt": at })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let once = body["schedule"]["id"].as_str().unwrap().to_string();
    let runs = wait_for_runs(&d, &once, |r| {
        r.first().is_some_and(|r| r["sessionId"].is_string())
    })
    .await;
    assert_eq!(runs[0]["status"], "started");
    let again = chrono::Utc::now() + chrono::TimeDelta::milliseconds(300);
    let (status, body) = d
        .json(
            reqwest::Method::PATCH,
            format!("/schedules/{once}"),
            Some(json!({ "runAt": again })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    tokio::time::sleep(Duration::from_millis(900)).await;
    let runs = wait_for_runs(&d, &once, |r| !r.is_empty()).await;
    assert_eq!(runs.len(), 1, "{runs:?}");
    let (_, list) = d.json(reqwest::Method::GET, "/schedules", None).await;
    let waiting = list["schedules"].as_array().unwrap();
    let waiting = waiting.iter().find(|s| s["id"] == once.as_str()).unwrap();
    assert_eq!(waiting["enabled"], true, "{waiting}");
    let busy = runs[0]["sessionId"].as_str().unwrap();
    let path = format!("/bots/{id}/tasks/{busy}/stop");
    let (status, _) = d.json(reqwest::Method::POST, path, None).await;
    assert_eq!(status, StatusCode::OK);
    let runs = wait_for_runs(&d, &once, |r| r.len() == 2 && r[0]["sessionId"].is_string()).await;
    assert_eq!(runs[0]["status"], "started", "{runs:?}");

    // Its routines go with the bot.
    let (status, _) = d
        .json(reqwest::Method::DELETE, format!("/bots/{id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = d.json(reqwest::Method::GET, "/schedules", None).await;
    assert_eq!(list["schedules"], json!([]));
    d.stop().await;
}

/// Has the bot call a tool, as the `turn`th thing said to it, and returns
/// what the tool answered.
async fn bot_calls(d: &Daemon, id: &str, turn: usize, tool: &str, args: Value) -> String {
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            format!("/sessions/{id}/conversation/messages"),
            Some(json!({ "text": format!("tool {tool} {args}") })),
        )
        .await;
    assert!(status.is_success(), "{body}");
    let conv = wait_for(d, id, "the tool's answer", |c| all_done(c, turn)).await;
    let said = texts(&conv, "assistant").last().unwrap().clone();
    // "10 tools, error false: …"
    said.split_once(": ").unwrap().1.to_string()
}

#[tokio::test]
async fn a_bot_remembers() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let id = new_bot(&d, json!({ "name": "Ada" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let other = new_bot(&d, json!({ "name": "Bo" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let path = format!("/bots/{id}/memories");
    let memories = || async {
        let (status, body) = d.json(reqwest::Method::GET, path.clone(), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["memories"].as_array().unwrap().clone()
    };

    // The bot keeps, corrects and drops something.
    let said = bot_calls(&d, &id, 1, "remember", json!({ "text": "Likes\n tea" })).await;
    assert_eq!(said, "Remembered as number 1.");
    let args = json!({ "text": "Likes coffee", "replaces": "#1" });
    assert_eq!(
        bot_calls(&d, &id, 2, "remember", args).await,
        "Remembered as number 1."
    );
    assert_eq!(memories().await[0]["text"], "Likes coffee");
    let said = bot_calls(&d, &id, 3, "forget", json!({ "memory": "7" })).await;
    assert!(said.contains("You remember:\n1. Likes coffee"), "{said}");

    // The user adds one and corrects the bot's; its agent hears of both.
    for text in ["", "x".repeat(501).as_str()] {
        let (status, _) = d
            .json(
                reqwest::Method::POST,
                path.clone(),
                Some(json!({ "text": text })),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let (status, body) = d
        .json(
            reqwest::Method::POST,
            path.clone(),
            Some(json!({ "text": "Lives in Lund" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["memory"]["text"], "Lives in Lund");
    let (status, body) = d
        .json(
            reqwest::Method::PATCH,
            format!("{path}/1"),
            Some(json!({ "text": "Likes cocoa" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    d.json(
        reqwest::Method::POST,
        format!("/sessions/{id}/conversation/messages"),
        Some(json!({ "text": "persona" })),
    )
    .await;
    let conv = wait_for(&d, &id, "who it is", |c| all_done(c, 4)).await;
    let who = texts(&conv, "assistant").last().unwrap().clone();
    assert!(
        who.ends_with("What you remember, each with its number:\n1. Likes cocoa\n2. Lives in Lund"),
        "{who}"
    );

    // So does a task.
    let args = json!({ "title": "Who", "instructions": "persona" });
    send(&d, &id, &format!("tool start_task {args}")).await;
    let conv = wait_for(&d, &id, "the task's result", |c| results(c).len() == 1).await;
    assert!(
        results(&conv)[0].contains("- Likes cocoa\n- Lives in Lund"),
        "{:?}",
        results(&conv)
    );

    // Another bot's memory is its own, and all of it has a limit.
    let elsewhere = format!("/bots/{other}/memories");
    let (status, _) = d
        .json(reqwest::Method::DELETE, format!("{elsewhere}/1"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for n in 0..13 {
        let text = format!("{n:0>500}");
        let (status, body) = d
            .json(
                reqwest::Method::POST,
                elsewhere.clone(),
                Some(json!({ "text": text })),
            )
            .await;
        if n < 12 {
            assert_eq!(status, StatusCode::CREATED, "{body}");
        } else {
            assert_eq!(body["code"], "MEMORY_FULL");
        }
    }
    let (status, _) = d
        .json(reqwest::Method::DELETE, format!("{path}/1"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(memories().await.len(), 1);
    d.stop().await;
}

#[tokio::test]
async fn a_bot_makes_its_own_routines() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let id = new_bot(&d, json!({ "name": "Ada" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let schedules = || async {
        let (_, body) = d.json(reqwest::Method::GET, "/schedules", None).await;
        body["schedules"].as_array().unwrap().clone()
    };

    let mut args = json!({ "title": "News", "instructions": "the news", "cron": "* * * * *",
        "timezone": "Europe/Stockholm" });
    let said = bot_calls(&d, &id, 1, "create_routine", args.clone()).await;
    assert!(said.contains("every 15 minutes at most"), "{said}");
    args["cron"] = json!("0 9 * * *");
    let said = bot_calls(&d, &id, 2, "create_routine", args).await;
    assert!(said.starts_with("Made the routine \"News\""), "{said}");
    assert!(said.contains(" 09:00"), "{said}");
    let made = schedules().await[0].clone();
    assert_eq!(made["kind"], "bot");
    assert_eq!(made["sessionId"], id);
    let routine = made["id"].as_str().unwrap().to_string();

    let said = bot_calls(&d, &id, 3, "list_routines", json!({})).await;
    assert!(
        said.contains(&routine) && said.contains("Does: the news"),
        "{said}"
    );
    let args = json!({ "routine": routine, "state": "off", "title": "Old news" });
    let said = bot_calls(&d, &id, 4, "change_routine", args).await;
    assert!(said.ends_with("is off"), "{said}");
    assert_eq!(schedules().await[0]["name"], "Old news");

    // Another bot has no say in it.
    let other = new_bot(&d, json!({ "name": "Bo" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let args = json!({ "routine": routine });
    let said = bot_calls(&d, &other, 1, "delete_routine", args.clone()).await;
    assert!(said.starts_with("You have no routine"), "{said}");
    let said = bot_calls(&d, &id, 5, "delete_routine", args).await;
    assert_eq!(said, "Deleted the routine \"Old news\".");
    assert!(schedules().await.is_empty());
    d.stop().await;
}

/// The user gives a bot a plugin, and takes it back.
#[tokio::test]
async fn a_bot_gets_a_plugin() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let id = new_bot(&d, json!({ "name": "Ada" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let path = format!("/bots/{id}/plugins");
    let github = || async {
        let (status, body) = d.json(reqwest::Method::GET, path.clone(), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let all = body["plugins"].as_array().unwrap().clone();
        all.into_iter().find(|p| p["id"] == "github").unwrap()
    };
    let put = |plugin: &str, repos: &str| {
        d.json(
            reqwest::Method::PUT,
            format!("{path}/{plugin}"),
            Some(json!({ "settings": { "repos": repos } })),
        )
    };
    assert_eq!(github().await["added"], false);
    let (status, body) = put("github", "not a repo").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "PLUGIN_SETTINGS_INVALID");
    let (status, _) = put("nothing", "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The bot's agent runs already, and gets the plugin all the same.
    send(&d, &id, "hello").await;
    wait_for(&d, &id, "the first turn", |c| all_done(c, 1)).await;
    let (status, body) = put("github", "acme/app").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(github().await["settings"]["repos"], "acme/app");

    // Refused before GitHub is asked anything.
    let call = json!({ "repo": "acme/secret", "number": "1" });
    let call = format!("plugin read_issue {call}");
    send(&d, &id, &call).await;
    let conv = wait_for(&d, &id, "the plugin's answer", |c| all_done(c, 2)).await;
    let said = texts(&conv, "assistant").last().unwrap().clone();
    assert!(
        said.contains("11 tools, error true: The user has not given you acme/secret."),
        "{said}"
    );
    // A task has it too.
    let start = json!({ "title": "Look", "instructions": call });
    send(&d, &id, &format!("tool start_task {start}")).await;
    let conv = wait_for(&d, &id, "the task's result", |c| results(c).len() == 1).await;
    assert!(
        results(&conv)[0].contains("has not given you acme/secret"),
        "{:?}",
        results(&conv)
    );

    let (status, _) = d
        .json(reqwest::Method::DELETE, format!("{path}/github"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(github().await["added"], false);

    // What it read stays in the conversation, so web pages go on asking, but
    // for those the user wrote the address of.
    let after = conversation(&d, &id).await;
    let turns = after["turns"].as_array().unwrap().len();
    send(&d, &id, "read acme.example/news").await;
    wait_for(&d, &id, "an answer", |c| all_done(c, turns + 1)).await;
    d.stop().await;
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    send(&d, &id, "webguard").await;
    let conv = wait_for(&d, &id, "the guard", |c| all_done(c, turns + 2)).await;
    let said = texts(&conv, "assistant").last().unwrap().clone();
    assert!(said.starts_with("guard: true"), "{said}");
    assert!(said.contains("acme.example/news"), "{said}");
    let other = new_bot(&d, json!({ "name": "Eve" })).await["id"].clone();
    let other = other.as_str().unwrap();
    send(&d, other, "webguard").await;
    let conv = wait_for(&d, other, "no guard", |c| all_done(c, 1)).await;
    assert_eq!(texts(&conv, "assistant"), ["guard: false given: null"]);
    d.stop().await;
}

/// "Always" was said of one server, so it does not count for the next.
#[tokio::test]
async fn a_plugin_that_moves_asks_again() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    // Answers everything with an empty list, as a new Forgejo would.
    async fn forge() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.read(&mut [0; 4096]).await;
                let answer = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n[]";
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        at
    }
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let id = new_bot(&d, json!({ "name": "Ada" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let put = |server: String, repos: &'static str| {
        d.json(
            reqwest::Method::PUT,
            format!("/bots/{id}/plugins/forgejo"),
            Some(json!({ "settings": { "server": server, "token": "t", "repos": repos } })),
        )
    };
    let grants = || async {
        let path = format!("/bots/{id}/grants");
        let (_, body) = d.json(reqwest::Method::GET, path, None).await;
        let grants = body["grants"].as_array().unwrap().clone();
        let tools = grants
            .iter()
            .map(|g| g["tool"].as_str().unwrap().to_string());
        tools.collect::<Vec<_>>()
    };
    let (first, second) = (forge().await, forge().await);
    let (status, body) = put(first.clone(), "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tools = ["mcp__forgejo__comment", "WebFetch(domain:a.org)"];
    for (turn, tool) in tools.into_iter().enumerate() {
        send(&d, &id, &format!("permission {tool} {{}}")).await;
        let pending = |c: &Value| {
            let asks = activities(c, "approval");
            asks.into_iter().find(|a| a["status"] == "pending").cloned()
        };
        let conv = wait_for(&d, &id, "the question", |c| pending(c).is_some()).await;
        let request = pending(&conv).unwrap()["requestId"].clone();
        let request = request.as_str().unwrap();
        let (status, body) = d
            .json(
                reqwest::Method::POST,
                format!("/sessions/{id}/conversation/approvals/{request}/resolve"),
                Some(json!({ "decisionId": "allow_always" })),
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        wait_for(&d, &id, "the turn's end", |c| all_done(c, turn + 1)).await;
    }
    let both = ["WebFetch(domain:a.org)", "mcp__forgejo__comment"];
    assert_eq!(grants().await, both);
    // Something else about the same server changes nothing.
    assert_eq!(put(first, "acme/app").await.0, StatusCode::OK);
    assert_eq!(grants().await, both);
    assert_eq!(put(second, "acme/app").await.0, StatusCode::OK);
    assert_eq!(grants().await, both[..1]);
    d.stop().await;
}

/// A task that has to ask shows its question to the bot's user; "always" is
/// remembered for the bot, until it is taken back.
#[tokio::test]
async fn a_bots_task_asks_the_user() {
    let home = tempfile::tempdir().unwrap();
    let d = Daemon::start_in(home.path().join("orcd"), bot_agent()).await;
    let id = new_bot(&d, json!({ "name": "Ada" })).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let start = json!({ "title": "Note it", "instructions": "permission" });
    let start = format!("tool start_task {start}");
    let grants = || async {
        let (status, body) = d
            .json(reqwest::Method::GET, format!("/bots/{id}/grants"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["grants"].as_array().unwrap().clone()
    };
    // Starts a task and answers its question; the answer names the choice.
    let asked = |decision: &'static str| {
        let (d, id, start) = (&d, &id, &start);
        async move {
            send(d, id, start).await;
            for _ in 0..200 {
                let task = bot_tasks(d, id).await.into_iter().next();
                if let Some(task) = task
                    && let Some(asks) = task["approvals"].as_array()
                {
                    let seen = bot(d, id).await;
                    assert_eq!(seen["waitingTasks"], 1, "{seen}");
                    assert_eq!(asks[0]["summary"], "Edit README.md");
                    let task = task["id"].as_str().unwrap();
                    let (_, view) = d
                        .json(reqwest::Method::GET, format!("/sessions/{task}"), None)
                        .await;
                    assert_eq!(view["session"]["workspace"]["botId"], *id, "{view}");
                    let request = asks[0]["requestId"].as_str().unwrap();
                    let (status, body) = d
                        .json(
                            reqwest::Method::POST,
                            format!("/sessions/{task}/conversation/approvals/{request}/resolve"),
                            Some(json!({ "decisionId": decision })),
                        )
                        .await;
                    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("the task did not ask");
        }
    };
    let result = |n: usize, text: &'static str| {
        let (d, id) = (&d, &id);
        async move {
            let conv = wait_for(d, id, "the task's result", |c| results(c).len() == n).await;
            let last = results(&conv).pop().unwrap();
            assert!(last.contains(text), "{last}");
        }
    };

    asked("reject").await;
    result(1, "Skipped the edit.").await;
    asked("allow").await;
    result(2, "Edited README.md.").await;
    assert!(grants().await.is_empty());
    asked("allow_always").await;
    result(3, "Edited README.md.").await;
    assert_eq!(grants().await[0]["tool"], "mcp__notes__edit_note");
    assert_eq!(bot(&d, &id).await["waitingTasks"], 0);

    // Now without asking, until it is taken back.
    send(&d, &id, &start).await;
    result(4, "Edited README.md.").await;
    let (status, _) = d
        .json(
            reqwest::Method::DELETE,
            format!("/bots/{id}/grants/mcp__notes__edit_note"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    asked("reject").await;
    result(5, "Skipped the edit.").await;

    // A command on a server is shown whole, and never allowed for good.
    let command = json!({ "server": "nas", "command": "df -h" });
    send(
        &d,
        &id,
        &format!("permission mcp__ssh__run_command {command}"),
    )
    .await;
    let pending = |c: &Value| {
        let asks = activities(c, "approval");
        asks.into_iter().find(|a| a["status"] == "pending").cloned()
    };
    let conv = wait_for(&d, &id, "the question", |c| pending(c).is_some()).await;
    let ask = pending(&conv).unwrap();
    assert_eq!(ask["summary"], "run a command on nas");
    assert_eq!(ask["detail"]["preview"], "df -h");
    assert_eq!(ask["detail"]["options"].as_array().unwrap().len(), 2);
    let request = ask["requestId"].as_str().unwrap();
    for (decision, expected) in [
        ("allow_always", StatusCode::BAD_REQUEST),
        ("allow", StatusCode::NO_CONTENT),
    ] {
        let (status, body) = d
            .json(
                reqwest::Method::POST,
                format!("/sessions/{id}/conversation/approvals/{request}/resolve"),
                Some(json!({ "decisionId": decision })),
            )
            .await;
        assert_eq!(status, expected, "{decision}: {body}");
    }
    assert!(grants().await.is_empty());
    d.stop().await;
}
