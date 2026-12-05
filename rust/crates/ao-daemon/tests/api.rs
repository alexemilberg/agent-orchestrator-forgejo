//! End-to-end API tests: a real daemon on a free port, real git repositories.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use ao_daemon::paths::Paths;
use ao_daemon::server::{self, ServeOptions};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::sync::oneshot;

const TOKEN: &str = "test-token-0123456789abcdef0123456789";

struct Daemon {
    base: String,
    client: reqwest::Client,
    stop: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<anyhow::Result<()>>>,
    _home: tempfile::TempDir,
}

impl Daemon {
    async fn start() -> Self {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::under(home.path().join("aors"));
        let (ready_tx, ready_rx) = oneshot::channel();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server::serve(
                &paths,
                ServeOptions {
                    port: 0,
                    token: Some(TOKEN.into()),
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
        let port = ready_rx.await.expect("daemon did not start");
        Self {
            base: format!("http://127.0.0.1:{port}/api/v1"),
            client: reqwest::Client::new(),
            stop: Some(stop_tx),
            task: Some(task),
            _home: home,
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
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = self.req(method, path);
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

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=aors",
            "-c",
            "user.email=aors@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .status()
        .expect("git is installed");
    assert!(status.success(), "git {args:?} failed");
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
        let after = res.headers()["x-ao-event-after"]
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
