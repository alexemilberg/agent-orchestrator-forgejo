//! The tools orc gives agents, over MCP. A coding chat's: attaching,
//! detaching and listing the chat's pull requests. A bot's: its background
//! tasks ([`crate::bots`]), its memory ([`crate::bot_memory`]) and its
//! routines ([`crate::bot_routines`]).
//!
//! The agent starts `orcd mcp` ([`AgentTools::server`]), which only carries
//! messages between its stdio and `POST /agent-tools/mcp` here; stdio is what
//! every ACP agent supports.
//!
//! An agent must never hold the daemon's token: it could answer its own
//! permission prompts. It gets a key of its own instead, which opens nothing
//! but this endpoint and names the one chat the tools act on. Keys are
//! derived from a secret made at each start, so none is stored and all end
//! with the daemon, as its agents do.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::{AUTHORIZATION, ORIGIN};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use orc_acp::McpServer;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::auth;
use crate::bots::{self, Bots};
use crate::envelope::ApiError;
use crate::plugins::{self, Plugin};
use crate::pull_requests::{AttachInput, PullRequests};
use crate::schedules::Schedules;
use crate::sessions::Sessions;
use crate::{bot_memory, bot_routines};

/// The endpoint's path, outside `/api/v1`: the daemon's token does not open it.
pub const PATH: &str = "/agent-tools/mcp";
/// What `orcd mcp` reads: where to send messages, and the chat's key.
pub const URL_ENV: &str = "ORC_MCP_URL";
pub const KEY_ENV: &str = "ORC_MCP_KEY";
/// The server's name; Claude Code calls its tools `mcp__orc__<tool>`.
pub const SERVER_NAME: &str = "orc";

const LATEST_PROTOCOL: &str = "2025-06-18";
const PROTOCOLS: &[&str] = &["2024-11-05", "2025-03-26", LATEST_PROTOCOL];

pub struct AgentTools {
    url: String,
    secret: String,
}

impl AgentTools {
    /// For a daemon this computer reaches at `addr`.
    pub fn new(addr: SocketAddr) -> anyhow::Result<Self> {
        Ok(Self {
            url: format!("http://{addr}{PATH}"),
            secret: auth::generate_token()?,
        })
    }

    fn key(&self, session_id: &str) -> String {
        // The secret comes last, so a key says nothing about a longer id's.
        let hash = Sha256::digest(format!("{session_id}\0{}", self.secret));
        let hash: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        format!("{session_id}.{hash}")
    }

    /// The chat a key belongs to.
    fn session<'a>(&self, key: &'a str) -> Option<&'a str> {
        let (session_id, _) = key.rsplit_once('.')?;
        auth::constant_time_eq(key.as_bytes(), self.key(session_id).as_bytes())
            .then_some(session_id)
    }

    /// How the chat's agent starts its tools.
    pub fn server(&self, orcd: PathBuf, session_id: &str) -> McpServer {
        self.named(SERVER_NAME, orcd, session_id)
    }

    /// The same for a plugin of a bot's. Its key says which plugin it opens.
    pub fn plugin_server(&self, orcd: PathBuf, session_id: &str, plugin: &str) -> McpServer {
        self.named(plugin, orcd, &format!("{session_id}/{plugin}"))
    }

    fn named(&self, name: &str, orcd: PathBuf, opens: &str) -> McpServer {
        McpServer {
            name: name.into(),
            command: orcd,
            args: vec!["mcp".into()],
            env: vec![
                (URL_ENV.into(), self.url.clone()),
                (KEY_ENV.into(), self.key(opens)),
            ],
        }
    }
}

pub async fn handler(
    State(sessions): State<Arc<Sessions>>,
    State(prs): State<Arc<PullRequests>>,
    State(bots): State<Arc<Bots>>,
    State(schedules): State<Arc<Schedules>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if headers.contains_key(ORIGIN) {
        return ApiError::browser_origin().into_response();
    }
    let session_id = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|key| sessions.agent_tools()?.session(key));
    let Some(session_id) = session_id else {
        return ApiError::unauthorized().into_response();
    };
    let message: Value = match serde_json::from_slice(&body) {
        Ok(message) => message,
        Err(e) => return ApiError::invalid_json(&e).into_response(),
    };
    if let Some((session_id, plugin)) = session_id.split_once('/') {
        let Some(plugin) = plugins::find(plugin) else {
            return ApiError::unauthorized().into_response();
        };
        return match answer(Set::Plugin(&bots, plugin), session_id, &message).await {
            Some(answer) => Json(answer).into_response(),
            None => StatusCode::NO_CONTENT.into_response(),
        };
    }
    let set = match sessions.is_bot(session_id).await {
        Ok(true) => Set::Bot(&bots, &schedules),
        Ok(false) => Set::Code(&prs),
        Err(e) => return e.into_response(),
    };
    match answer(set, session_id, &message).await {
        Some(answer) => Json(answer).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

/// The tools a session has, by what does their work.
#[derive(Clone, Copy)]
enum Set<'a> {
    Code(&'a PullRequests),
    Bot(&'a Bots, &'a Schedules),
    Plugin(&'a Bots, &'a dyn Plugin),
}

/// The answer to one JSON-RPC message; `None` for a notification.
async fn answer(set: Set<'_>, session_id: &str, message: &Value) -> Option<Value> {
    let id = message.get("id").filter(|id| !id.is_null())?;
    let params = &message["params"];
    let result = match message["method"].as_str().unwrap_or("") {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let version = PROTOCOLS.iter().find(|v| **v == asked);
            Ok(json!({
                "protocolVersion": version.unwrap_or(&LATEST_PROTOCOL),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": SERVER_NAME, "title": "orc", "version": crate::VERSION },
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": match set {
            Set::Code(_) => tools(),
            Set::Bot(..) => {
                json!([bots::tools(), bot_memory::tools(), bot_routines::tools()].concat())
            }
            Set::Plugin(_, plugin) => json!(plugins::listed(plugin)),
        } })),
        "tools/call" => match set {
            Set::Code(prs) => call(prs, session_id, params).await,
            Set::Plugin(bots, plugin) => {
                let name = params["name"].as_str().unwrap_or("");
                let done = bots
                    .call_plugin(session_id, plugin, name, &params["arguments"])
                    .await;
                let failed = done.is_err();
                Ok(told(done.unwrap_or_else(|e| e), failed))
            }
            Set::Bot(bots, schedules) => {
                let name = params["name"].as_str().unwrap_or("");
                let args = &params["arguments"];
                let done = match bots.call_tool(session_id, name, args).await {
                    None => bot_routines::call(schedules, session_id, name, args).await,
                    done => done,
                };
                match done {
                    Some(Ok(text)) => Ok(told(text, false)),
                    Some(Err(text)) => Ok(told(text, true)),
                    None => Err(unknown_tool(name)),
                }
            }
        },
        method => Err((-32601, format!("Method not found: {method}"))),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    })
}

fn tools() -> Value {
    let named = |description: &str| {
        json!({
            "type": "object",
            "properties": { "pull_request": { "type": "string", "description": description } },
            "required": ["pull_request"],
            "additionalProperties": false,
        })
    };
    json!([
        {
            "name": "attach_pull_request",
            "description": "Attach a pull request to this orc chat, so the user sees its state, checks and \
                review beside the conversation. A pull request opened from this chat's own branch attaches \
                by itself. Use this after opening one from another branch or in another repository, or when \
                the user asks for one to be attached. It changes nothing on the code host.",
            "inputSchema": named("The pull request's link, its number in this chat's repository (#12), or owner/name#12."),
        },
        {
            "name": "detach_pull_request",
            "description": "Detach a pull request from this orc chat, when the user asks for it. \
                The pull request itself is not closed or changed.",
            "inputSchema": named("The attached pull request's link or number (#12)."),
        },
        {
            "name": "list_attached_pull_requests",
            "description": "List the pull requests attached to this orc chat, with their current state, \
                checks, review and mergeability.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": { "readOnlyHint": true },
        },
    ])
}

/// Runs a tool. What goes wrong in it is a result the agent reads
/// (`isError`), not a protocol error.
async fn call(
    prs: &PullRequests,
    session_id: &str,
    params: &Value,
) -> Result<Value, (i32, String)> {
    let named = params["arguments"]["pull_request"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let done = match params["name"].as_str().unwrap_or("") {
        "attach_pull_request" => prs.attach(session_id, AttachInput { pr: named }).await,
        "detach_pull_request" => prs.detach_named(session_id, &named).await,
        "list_attached_pull_requests" => prs.list(session_id, true).await,
        name => return Err(unknown_tool(name)),
    };
    let (text, failed) = match done {
        Ok(view) => (summary(&view), false),
        Err(e) => (e.message, true),
    };
    Ok(told(text, failed))
}

/// A tool's result, for the agent to read.
fn told(text: String, failed: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
}

fn unknown_tool(name: &str) -> (i32, String) {
    (-32602, format!("Unknown tool: {name}"))
}

/// The chat's pull requests, one per line.
fn summary(view: &Value) -> String {
    let word = |value: &Value| value.as_str().unwrap_or("unknown").replace('_', " ");
    let mut lines: Vec<String> = view["prs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|pr| {
            format!(
                "- {}#{} {:?}: {}, checks {}, review {}, merge {}. {}",
                word(&pr["repo"]),
                pr["number"],
                pr["title"].as_str().unwrap_or(""),
                word(&pr["state"]),
                word(&pr["ci"]["state"]),
                word(&pr["review"]["decision"]),
                word(&pr["mergeability"]["state"]),
                pr["url"].as_str().unwrap_or(""),
            )
        })
        .collect();
    lines.insert(
        0,
        if lines.is_empty() {
            "No pull requests are attached to this chat.".into()
        } else {
            "Attached to this chat:".into()
        },
    );
    if let Some(problem) = view["problem"]["message"].as_str() {
        lines.push(format!("This may be out of date. {problem}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_opens_only_its_own_chat() {
        let tools = AgentTools::new("127.0.0.1:1".parse().unwrap()).unwrap();
        let key = tools.key("app-1");
        assert_eq!(tools.session(&key), Some("app-1"));
        let hash = key.strip_prefix("app-1.").unwrap();
        for forged in [
            format!("app-2.{hash}"),
            "app-1.".into(),
            hash.into(),
            String::new(),
        ] {
            assert_eq!(tools.session(&forged), None, "{forged}");
        }
        let restarted = AgentTools::new("127.0.0.1:1".parse().unwrap()).unwrap();
        assert_eq!(restarted.session(&key), None);
    }
}
