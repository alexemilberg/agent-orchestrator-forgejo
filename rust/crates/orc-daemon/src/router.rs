//! HTTP routes.
//!
//! `/healthz` and `/readyz` match the Go daemon's probes (`status`,
//! `service`, `pid`) and need no token, so a supervisor can poll them before
//! it has one. Everything under `/api/v1` goes through [`auth::require_token`]
//! and uses the paths and JSON shapes of
//! `backend/internal/httpd/apispec/openapi.yaml`.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, FromRef, State};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router, middleware};
use chrono::{DateTime, Utc};
use orc_store::Store;
use serde::Serialize;
use serde_json::{Value, json};

use crate::accounts::{self, Accounts};
use crate::attachments;
use crate::auth::{self, Auth};
use crate::bots::{self, Bots};
use crate::envelope::ApiError;
use crate::events;
use crate::projects::{self, Projects};
use crate::pull_requests::{self, PullRequests};
use crate::schedules::{self, Schedules};
use crate::sessions::{self, Sessions};
use crate::{agent_tools, clone, fs_dirs};
use crate::{bot_memory, bot_plugins};

/// Service name reported by the probes; the Go daemon reports its own.
pub const SERVICE_NAME: &str = "orcd";

/// Facts about this daemon process, fixed at start.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonInfo {
    pub service: &'static str,
    pub version: &'static str,
    pub pid: u32,
    pub started_at: DateTime<Utc>,
    pub home: PathBuf,
    pub data_dir: PathBuf,
    /// What this daemon can do that an older one ignores without saying so.
    pub features: &'static [&'static str],
}

/// `DaemonInfo::features`: `POST /sessions` takes the first message's images and files.
/// `bots`: there is a `/bots`.
pub const FEATURES: &[&str] = &["firstMessageAttachments", "bots"];

/// Becomes `true` when the daemon starts shutting down. Long-lived responses
/// (the event stream) end on it, so they do not hold the shutdown open.
#[derive(Clone)]
pub struct Stopping(pub tokio::sync::watch::Receiver<bool>);

impl Stopping {
    /// A signal that never fires, for tests.
    #[cfg(test)]
    pub fn never() -> Self {
        let (tx, rx) = tokio::sync::watch::channel(false);
        // Keep the sender alive for the life of the program.
        std::mem::forget(tx);
        Self(rx)
    }

    /// Resolves once shutdown has begun (or the sender is gone).
    pub async fn wait(mut self) {
        let _ = self.0.wait_for(|stopping| *stopping).await;
    }
}

#[derive(Clone)]
struct AppState {
    info: Arc<DaemonInfo>,
    store: Store,
    projects: Arc<Projects>,
    sessions: Arc<Sessions>,
    schedules: Arc<Schedules>,
    bots: Arc<Bots>,
    accounts: Arc<Accounts>,
    pull_requests: Arc<PullRequests>,
    stopping: Stopping,
}

impl FromRef<AppState> for Store {
    fn from_ref(state: &AppState) -> Self {
        state.store.clone()
    }
}

impl FromRef<AppState> for Arc<Projects> {
    fn from_ref(state: &AppState) -> Self {
        state.projects.clone()
    }
}

impl FromRef<AppState> for Arc<Sessions> {
    fn from_ref(state: &AppState) -> Self {
        state.sessions.clone()
    }
}

impl FromRef<AppState> for Arc<Schedules> {
    fn from_ref(state: &AppState) -> Self {
        state.schedules.clone()
    }
}

impl FromRef<AppState> for Arc<Bots> {
    fn from_ref(state: &AppState) -> Self {
        state.bots.clone()
    }
}

impl FromRef<AppState> for Arc<Accounts> {
    fn from_ref(state: &AppState) -> Self {
        state.accounts.clone()
    }
}

impl FromRef<AppState> for Arc<PullRequests> {
    fn from_ref(state: &AppState) -> Self {
        state.pull_requests.clone()
    }
}

impl FromRef<AppState> for Stopping {
    fn from_ref(state: &AppState) -> Self {
        state.stopping.clone()
    }
}

/// What answers the requests, made by the server (some run on their own too).
pub struct Services {
    pub sessions: Arc<Sessions>,
    pub schedules: Arc<Schedules>,
    pub bots: Arc<Bots>,
    pub accounts: Arc<Accounts>,
}

pub fn build(
    info: DaemonInfo,
    token: Arc<str>,
    store: Store,
    services: Services,
    stopping: Stopping,
) -> Router {
    let Services {
        sessions,
        schedules,
        bots,
        accounts,
    } = services;
    let auth = Auth {
        token,
        store: store.clone(),
    };
    let state = AppState {
        pull_requests: Arc::new(PullRequests::new(store.clone())),
        projects: Arc::new(Projects::new(store.clone(), info.home.clone())),
        info: Arc::new(info),
        sessions,
        schedules,
        bots,
        accounts,
        store,
        stopping,
    };

    let api = Router::new()
        .route("/daemon", get(daemon_info))
        .route(
            "/projects",
            get(projects::list_handler).post(projects::add_handler),
        )
        // Matched before `/projects/{id}`: axum prefers static segments.
        .route("/projects/clone", post(clone::clone_handler))
        .route("/projects/clone/check", post(clone::check_handler))
        .route("/projects/clone/prepare", post(clone::prepare_handler))
        .route(
            "/projects/clone/prepare/stream",
            post(clone::prepare_stream_handler),
        )
        .route("/projects/clone/cleanup", post(clone::cleanup_handler))
        .route("/fs/dirs", get(fs_dirs::handler))
        .route(
            "/projects/{id}",
            get(projects::get_handler).delete(sessions::remove_project_handler),
        )
        .route(
            "/sessions",
            get(sessions::list_handler)
                .post(sessions::create_handler)
                // The first message may carry screenshots too.
                .layer(DefaultBodyLimit::max(sessions::MAX_SEND_BODY)),
        )
        .route(
            "/attachments",
            post(attachments::upload_handler)
                .layer(DefaultBodyLimit::max(attachments::MAX_FILE_BYTES)),
        )
        .route(
            "/sessions/{id}",
            get(sessions::get_handler).delete(sessions::delete_handler),
        )
        .route(
            "/sessions/{id}/done",
            post(sessions::mark_done_handler).delete(sessions::reopen_handler),
        )
        .route(
            "/sessions/{id}/finish",
            post(sessions::finish_handler).delete(sessions::unfinish_handler),
        )
        .route(
            "/sessions/{id}/conversation",
            get(sessions::conversation_handler),
        )
        .route(
            "/sessions/{id}/conversation/file-diff",
            get(sessions::file_diff_handler),
        )
        .route(
            "/sessions/{id}/pr",
            get(pull_requests::list_handler)
                .post(pull_requests::attach_handler)
                .delete(pull_requests::detach_handler),
        )
        .route(
            "/sessions/{id}/workspace/git",
            get(sessions::workspace_git_handler),
        )
        .route(
            "/sessions/{id}/workspace/git/file",
            get(sessions::workspace_git_file_handler),
        )
        .route(
            "/sessions/{id}/workspace/git/commit",
            get(sessions::workspace_git_commit_handler),
        )
        .route(
            "/sessions/{id}/workspace/git/commit/file",
            get(sessions::workspace_git_commit_file_handler),
        )
        .route(
            "/sessions/{id}/conversation/messages",
            // A message may carry screenshots, well past axum's 2 MB default.
            post(sessions::send_handler).layer(DefaultBodyLimit::max(sessions::MAX_SEND_BODY)),
        )
        .route(
            "/sessions/{id}/conversation/messages/{message_id}/images/{index}",
            get(sessions::message_image_handler),
        )
        .route(
            "/sessions/{id}/conversation/interrupt",
            post(sessions::interrupt_handler),
        )
        .route(
            "/sessions/{id}/conversation/approvals/{request_id}/resolve",
            post(sessions::resolve_handler),
        )
        .route(
            "/sessions/{id}/conversation/models",
            get(sessions::models_handler),
        )
        .route(
            "/sessions/{id}/conversation/skills",
            get(sessions::skills_handler),
        )
        .route(
            "/sessions/{id}/conversation/settings",
            patch(sessions::settings_handler),
        )
        .route(
            "/schedules",
            get(schedules::list_handler).post(schedules::create_handler),
        )
        .route(
            "/schedules/{id}",
            get(schedules::get_handler)
                .patch(schedules::patch_handler)
                .delete(schedules::delete_handler),
        )
        .route("/schedules/{id}/run", post(schedules::run_handler))
        .route("/schedules/{id}/runs", get(schedules::runs_handler))
        .route("/bots", get(bots::list_handler).post(bots::create_handler))
        .route(
            "/bots/{id}",
            get(bots::get_handler)
                .patch(bots::patch_handler)
                .delete(bots::delete_handler),
        )
        .route("/bots/{id}/tasks", get(bots::tasks_handler))
        .route("/bots/{id}/plugins", get(bot_plugins::list_handler))
        .route(
            "/bots/{id}/plugins/{plugin}",
            put(bot_plugins::put_handler).delete(bot_plugins::delete_handler),
        )
        .route("/bots/{id}/grants", get(bots::grants_handler))
        .route("/bots/{id}/grants/{tool}", delete(bots::revoke_handler))
        .route(
            "/bots/{id}/memories",
            get(bot_memory::list_handler).post(bot_memory::create_handler),
        )
        .route(
            "/bots/{id}/memories/{memory}",
            patch(bot_memory::patch_handler).delete(bot_memory::delete_handler),
        )
        .route(
            "/bots/{id}/tasks/{task}/stop",
            post(bots::stop_task_handler),
        )
        .route("/agents/accounts", get(accounts::list_handler))
        .route(
            "/agents/{agent}/models",
            get(sessions::agent_models_handler),
        )
        .route(
            "/agents/{agent}/skills",
            get(sessions::agent_skills_handler),
        )
        .route("/events", get(events::stream_handler))
        .fallback(|| async { ApiError::route_not_found() })
        // `layer`, not `route_layer`: the guard must also cover the fallback,
        // so an unauthenticated caller cannot probe which routes exist.
        .layer(middleware::from_fn_with_state(auth, auth::require_token));

    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        // Has a key of its own (see `agent_tools`), not the API's token.
        .route(agent_tools::PATH, post(agent_tools::handler))
        .nest("/api/v1", api)
        .fallback(|| async { ApiError::route_not_found() })
        .with_state(state)
}

fn probe(status: &str, info: &DaemonInfo) -> Json<Value> {
    Json(json!({
        "status": status,
        "service": info.service,
        "pid": info.pid,
        "version": info.version,
    }))
}

async fn healthz(State(state): State<AppState>) -> Json<Value> {
    probe("ok", &state.info)
}

async fn readyz(State(state): State<AppState>) -> Json<Value> {
    probe("ready", &state.info)
}

async fn daemon_info(State(state): State<AppState>) -> Json<DaemonInfo> {
    Json((*state.info).clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn app() -> Router {
        app_with(Store::open_in_memory().unwrap())
    }

    fn app_with(store: Store) -> Router {
        let info = DaemonInfo {
            service: SERVICE_NAME,
            version: "0.0.0-test",
            pid: 99,
            started_at: Utc::now(),
            home: PathBuf::from("/tmp/orcd"),
            data_dir: PathBuf::from("/tmp/orcd/data"),
            features: FEATURES,
        };
        let sessions = Sessions::new(
            store.clone(),
            crate::agent::AgentSettings::default(),
            PathBuf::from("/tmp/orcd/data/worktrees"),
        );
        let bots = Bots::new(store.clone(), sessions.clone());
        build(
            info,
            Arc::from(TOKEN),
            store.clone(),
            Services {
                schedules: Schedules::new(store.clone(), sessions.clone(), bots.clone()),
                bots,
                accounts: Accounts::new(crate::agent::AgentSettings::default()),
                sessions,
            },
            Stopping::never(),
        )
    }

    async fn call(req: Request<Body>) -> (StatusCode, Value) {
        let res = app().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, body)
    }

    fn get(path: &str) -> axum::http::request::Builder {
        Request::builder().method("GET").uri(path)
    }

    #[tokio::test]
    async fn probes_need_no_token() {
        for (path, status) in [("/healthz", "ok"), ("/readyz", "ready")] {
            let (code, body) = call(get(path).body(Body::empty()).unwrap()).await;
            assert_eq!(code, StatusCode::OK, "{path}");
            assert_eq!(body["status"], status);
            assert_eq!(body["service"], SERVICE_NAME);
            assert_eq!(body["pid"], 99);
        }
    }

    #[tokio::test]
    async fn api_requires_token() {
        let (code, body) = call(get("/api/v1/daemon").body(Body::empty()).unwrap()).await;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
        assert_eq!(body["error"], "unauthorized");
        assert_eq!(body["code"], "UNAUTHORIZED");
        assert!(body["requestId"].as_str().is_some_and(|id| !id.is_empty()));
    }

    #[tokio::test]
    async fn api_rejects_wrong_token() {
        let req = get("/api/v1/daemon")
            .header(header::AUTHORIZATION, "Bearer nope")
            .body(Body::empty())
            .unwrap();
        let (code, _) = call(req).await;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn api_rejects_browser_origin_even_with_token() {
        let req = get("/api/v1/daemon")
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .header(header::ORIGIN, "https://evil.example")
            .body(Body::empty())
            .unwrap();
        let (code, body) = call(req).await;
        assert_eq!(code, StatusCode::FORBIDDEN);
        assert_eq!(body["code"], "ORIGIN_NOT_ALLOWED");
    }

    #[tokio::test]
    async fn daemon_info_with_token() {
        let req = get("/api/v1/daemon")
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .body(Body::empty())
            .unwrap();
        let (code, body) = call(req).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(body["service"], SERVICE_NAME);
        assert_eq!(body["version"], "0.0.0-test");
        assert!(body["startedAt"].is_string());
        assert!(body["dataDir"].is_string());
    }

    #[tokio::test]
    async fn api_accepts_a_device_token_until_it_is_revoked() {
        let store = Store::open_in_memory().unwrap();
        let (_, device) = crate::device_tokens::create(&store, "laptop")
            .await
            .unwrap();
        let status = |token: String| {
            let app = app_with(store.clone());
            async move {
                let req = get("/api/v1/daemon")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap();
                app.oneshot(req).await.unwrap().status()
            }
        };
        assert_eq!(status(device.clone()).await, StatusCode::OK);
        assert_eq!(status(TOKEN.to_string()).await, StatusCode::OK);
        crate::device_tokens::revoke(&store, "laptop")
            .await
            .unwrap();
        assert_eq!(status(device).await, StatusCode::UNAUTHORIZED);
        assert_eq!(status(TOKEN.to_string()).await, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_device_token_from_a_browser_is_still_refused() {
        let store = Store::open_in_memory().unwrap();
        let (_, device) = crate::device_tokens::create(&store, "laptop")
            .await
            .unwrap();
        let req = get("/api/v1/daemon")
            .header(header::AUTHORIZATION, format!("Bearer {device}"))
            .header(header::ORIGIN, "http://192.168.1.50:3301")
            .body(Body::empty())
            .unwrap();
        let res = app_with(store).oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn unknown_api_route_is_unauthorized_without_token() {
        // The fallback sits behind the guard, so route names do not leak.
        let (code, _) = call(get("/api/v1/nope").body(Body::empty()).unwrap()).await;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn unknown_api_route_is_404_envelope_with_token() {
        let req = get("/api/v1/nope")
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .body(Body::empty())
            .unwrap();
        let (code, body) = call(req).await;
        assert_eq!(code, StatusCode::NOT_FOUND);
        assert_eq!(body["code"], "ROUTE_NOT_FOUND");
    }

    #[tokio::test]
    async fn unknown_top_level_route_is_404() {
        let (code, body) = call(get("/nope").body(Body::empty()).unwrap()).await;
        assert_eq!(code, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "not_found");
    }
}
