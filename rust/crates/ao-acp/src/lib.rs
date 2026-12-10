//! A client for the Agent Client Protocol (ACP, <https://agentclientprotocol.com>).
//!
//! ACP is JSON-RPC 2.0, one message per line, over the agent process's stdin
//! and stdout. The client sends `initialize`, `session/new`, `session/prompt`
//! and the `session/cancel` notification; the agent streams `session/update`
//! notifications and may ask `session/request_permission`, which the client
//! answers once the user decides. The client advertises no file-system or
//! terminal capability, so the agent uses its own tools; any other request
//! from the agent is answered with "method not found".
//!
//! [`Client::connect`] works over any reader/writer pair (tests use an
//! in-memory pipe); [`spawn`] starts an agent process and connects to it.

mod process;
mod types;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc, oneshot};

pub use process::{AgentProcess, LaunchSpec, spawn};
pub use types::*;

/// The ACP protocol version this client speaks.
pub const PROTOCOL_VERSION: u16 = 1;

/// JSON-RPC "method not found".
pub(crate) const METHOD_NOT_FOUND: i64 = -32601;

/// JSON-RPC "resource not found": an agent that no longer has a session.
pub const RESOURCE_NOT_FOUND: i64 = -32002;
/// JSON-RPC's invalid params.
pub const INVALID_PARAMS: i64 = -32602;

#[derive(Debug, Clone, thiserror::Error)]
pub enum AcpError {
    /// The agent answered with a JSON-RPC error.
    #[error("{message} (code {code})")]
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    /// The connection closed before an answer arrived.
    #[error("the agent connection closed: {0}")]
    Closed(String),
    /// Writing to the agent failed.
    #[error("could not write to the agent: {0}")]
    Io(String),
    /// The agent sent something this client cannot use.
    #[error("unexpected answer from the agent: {0}")]
    Protocol(String),
}

impl AcpError {
    /// The agent does not know the session (it lost or deleted it, or never
    /// kept it). ACP's answer is "resource not found" (-32002); Cursor answers
    /// "invalid params" (-32602) with `Session "…" not found`, as for a
    /// session that never had a prompt, which it does not save.
    pub fn is_resource_not_found(&self) -> bool {
        match self {
            AcpError::Rpc { code, .. } if *code == RESOURCE_NOT_FOUND => true,
            AcpError::Rpc {
                code,
                message,
                data,
            } if *code == INVALID_PARAMS => {
                let detail = data
                    .as_ref()
                    .and_then(|d| d["message"].as_str())
                    .unwrap_or(message);
                detail.contains("not found")
            }
            _ => false,
        }
    }
}

type Pending = HashMap<i64, oneshot::Sender<Result<Value, AcpError>>>;
type Writer = Box<dyn AsyncWrite + Send + Unpin>;

/// A connection to one agent. Cheap to clone.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

struct Inner {
    writer: Mutex<Writer>,
    pending: std::sync::Mutex<Option<Pending>>,
    next_id: AtomicI64,
}

impl Client {
    /// Connects over `reader` (the agent's stdout) and `writer` (its stdin).
    /// Everything the agent sends that is not an answer arrives on the
    /// returned channel, in order, ending with [`Incoming::Closed`].
    pub fn connect<R, W>(reader: R, writer: W) -> (Client, mpsc::UnboundedReceiver<Incoming>)
    where
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        let client = Client {
            inner: Arc::new(Inner {
                writer: Mutex::new(Box::new(writer)),
                pending: std::sync::Mutex::new(Some(HashMap::new())),
                next_id: AtomicI64::new(0),
            }),
        };
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(read_loop(client.clone(), reader, tx));
        (client, rx)
    }

    /// Sends a request and waits for its answer.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, AcpError> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.inner.pending.lock().expect("pending lock");
            match pending.as_mut() {
                Some(map) => {
                    map.insert(id, tx);
                }
                None => return Err(AcpError::Closed("the agent is gone".into())),
            }
        }
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if let Err(err) = self.write(&message).await {
            self.inner
                .pending
                .lock()
                .expect("pending lock")
                .as_mut()
                .map(|m| m.remove(&id));
            return Err(err);
        }
        rx.await
            .unwrap_or_else(|_| Err(AcpError::Closed("the agent is gone".into())))
    }

    /// Sends a notification (no answer).
    pub async fn notify(&self, method: &str, params: Value) -> Result<(), AcpError> {
        self.write(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .await
    }

    async fn write(&self, message: &Value) -> Result<(), AcpError> {
        let mut line = serde_json::to_vec(message).map_err(|e| AcpError::Io(e.to_string()))?;
        line.push(b'\n');
        let mut writer = self.inner.writer.lock().await;
        writer
            .write_all(&line)
            .await
            .map_err(|e| AcpError::Io(e.to_string()))?;
        writer
            .flush()
            .await
            .map_err(|e| AcpError::Io(e.to_string()))
    }

    /// `initialize`: protocol version and capabilities.
    pub async fn initialize(
        &self,
        client_name: &str,
        client_version: &str,
    ) -> Result<InitializeResult, AcpError> {
        self.initialize_with(client_name, client_version, &Value::Null)
            .await
    }

    /// `initialize` with more `clientCapabilities` (an object's keys are
    /// added), for an agent that offers features only to clients that say
    /// they handle them (Cursor's questions and plans).
    pub async fn initialize_with(
        &self,
        client_name: &str,
        client_version: &str,
        capabilities: &Value,
    ) -> Result<InitializeResult, AcpError> {
        let mut client_capabilities = json!({
            "fs": { "readTextFile": false, "writeTextFile": false },
            "terminal": false,
        });
        if let Some(extra) = capabilities.as_object() {
            for (key, value) in extra {
                client_capabilities[key] = value.clone();
            }
        }
        let result = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "clientCapabilities": client_capabilities,
                    "clientInfo": { "name": client_name, "version": client_version },
                }),
            )
            .await?;
        Ok(InitializeResult {
            protocol_version: result["protocolVersion"].as_u64().unwrap_or(0),
            load_session: result["agentCapabilities"]["loadSession"]
                .as_bool()
                .unwrap_or(false),
            resume_session: result["agentCapabilities"]["sessionCapabilities"]["resume"]
                .is_object(),
            agent_name: result["agentInfo"]["name"].as_str().map(str::to_string),
            agent_version: result["agentInfo"]["version"].as_str().map(str::to_string),
        })
    }

    /// `session/resume`: reopens an earlier session without replaying it, and
    /// returns its settings catalog. Only when [`InitializeResult::resume_session`].
    /// `meta` is sent as `_meta` (an agent's own extensions).
    pub async fn resume_session(
        &self,
        session_id: &str,
        cwd: &std::path::Path,
        meta: Option<&Value>,
    ) -> Result<Vec<ConfigOption>, AcpError> {
        self.request(
            "session/resume",
            with_meta(
                json!({ "sessionId": session_id, "cwd": cwd.to_string_lossy(), "mcpServers": [] }),
                meta,
            ),
        )
        .await
        .map(|result| parse_config_options(&result))
    }

    /// `session/load`: reopens an earlier session and returns its settings
    /// catalog. The agent replays its history as `session/update`s before
    /// answering; a caller that keeps its own history drops those. Only when
    /// [`InitializeResult::load_session`]. `meta` is sent as `_meta`.
    pub async fn load_session(
        &self,
        session_id: &str,
        cwd: &std::path::Path,
        meta: Option<&Value>,
    ) -> Result<Vec<ConfigOption>, AcpError> {
        self.request(
            "session/load",
            with_meta(
                json!({ "sessionId": session_id, "cwd": cwd.to_string_lossy(), "mcpServers": [] }),
                meta,
            ),
        )
        .await
        .map(|result| parse_config_options(&result))
    }

    /// `session/new` in `cwd`: the agent's session id and settings catalog.
    /// `meta` is sent as `_meta`.
    pub async fn new_session(
        &self,
        cwd: &std::path::Path,
        meta: Option<&Value>,
    ) -> Result<NewSession, AcpError> {
        let result = self
            .request(
                "session/new",
                with_meta(
                    json!({ "cwd": cwd.to_string_lossy(), "mcpServers": [] }),
                    meta,
                ),
            )
            .await?;
        let session_id = result["sessionId"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| AcpError::Protocol("session/new returned no sessionId".into()))?;
        Ok(NewSession {
            session_id,
            config_options: parse_config_options(&result),
        })
    }

    /// `session/set_config_option`: sets one setting (a select's value as a
    /// string, a switch as a bool). Returns the catalog the agent answered
    /// with, which can change other options too (a model switch rebuilds the
    /// effort choices); `None` when the answer carried no catalog.
    pub async fn set_config_option(
        &self,
        session_id: &str,
        config_id: &str,
        value: Value,
    ) -> Result<Option<Vec<ConfigOption>>, AcpError> {
        let result = self
            .request(
                "session/set_config_option",
                json!({ "sessionId": session_id, "configId": config_id, "value": value }),
            )
            .await?;
        Ok(result["configOptions"]
            .is_array()
            .then(|| parse_config_options(&result)))
    }

    /// `session/prompt` with one text block; resolves when the turn ends.
    pub async fn prompt(&self, session_id: &str, text: &str) -> Result<StopReason, AcpError> {
        let result = self
            .request(
                "session/prompt",
                json!({ "sessionId": session_id, "prompt": [{ "type": "text", "text": text }] }),
            )
            .await?;
        Ok(StopReason::from_wire(
            result["stopReason"].as_str().unwrap_or(""),
        ))
    }

    /// `session/cancel`: asks the agent to stop the running turn. The turn's
    /// `session/prompt` then resolves with [`StopReason::Cancelled`].
    pub async fn cancel(&self, session_id: &str) -> Result<(), AcpError> {
        self.notify("session/cancel", json!({ "sessionId": session_id }))
            .await
    }

    fn resolve(&self, id: i64, outcome: Result<Value, AcpError>) {
        let sender = self
            .inner
            .pending
            .lock()
            .expect("pending lock")
            .as_mut()
            .and_then(|m| m.remove(&id));
        if let Some(sender) = sender {
            let _ = sender.send(outcome);
        }
    }

    fn close(&self, reason: &str) {
        let pending = self.inner.pending.lock().expect("pending lock").take();
        for (_, sender) in pending.into_iter().flatten() {
            let _ = sender.send(Err(AcpError::Closed(reason.to_string())));
        }
    }

    async fn reply(&self, id: Value, result: Result<Value, (i64, &str)>) {
        let message = match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
            }
        };
        if let Err(err) = self.write(&message).await {
            tracing::debug!(error = %err, "could not answer the agent");
        }
    }
}

async fn read_loop<R>(client: Client, reader: R, events: mpsc::UnboundedSender<Incoming>)
where
    R: AsyncRead + Send + Unpin + 'static,
{
    let mut lines = BufReader::new(reader).lines();
    let reason = loop {
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break "the agent closed its output".to_string(),
            Err(err) => break format!("reading from the agent failed: {err}"),
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(line) {
            Ok(m) => m,
            Err(_) => {
                tracing::debug!(line, "ignoring a line that is not JSON");
                continue;
            }
        };
        handle_message(&client, &events, message).await;
    };
    client.close(&reason);
    let _ = events.send(Incoming::Closed { reason });
}

async fn handle_message(client: &Client, events: &mpsc::UnboundedSender<Incoming>, message: Value) {
    let method = message.get("method").and_then(Value::as_str);
    let id = message.get("id").cloned().filter(|id| !id.is_null());

    match (method, id) {
        // An answer to one of our requests.
        (None, Some(id)) => {
            let Some(id) = id.as_i64() else { return };
            let outcome = match message.get("error") {
                Some(error) => Err(AcpError::Rpc {
                    code: error["code"].as_i64().unwrap_or(0),
                    message: error["message"]
                        .as_str()
                        .unwrap_or("unknown error")
                        .to_string(),
                    data: error.get("data").cloned(),
                }),
                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            };
            client.resolve(id, outcome);
        }
        // A notification.
        (Some(method), None) => {
            if method == "session/update" {
                let params = &message["params"];
                let session_id = params["sessionId"].as_str().unwrap_or("").to_string();
                let update = SessionUpdate::from_wire(&params["update"]);
                let _ = events.send(Incoming::Update { session_id, update });
            }
        }
        // A request from the agent.
        (Some(method), Some(id)) => {
            if method == "session/request_permission" {
                let params = &message["params"];
                let (tx, rx) = oneshot::channel();
                let request = PermissionRequest {
                    session_id: params["sessionId"].as_str().unwrap_or("").to_string(),
                    tool_call: ToolCallUpdate::from_wire(&params["toolCall"]),
                    options: params["options"]
                        .as_array()
                        .map(|options| {
                            options
                                .iter()
                                .filter_map(PermissionOption::from_wire)
                                .collect()
                        })
                        .unwrap_or_default(),
                    responder: tx,
                };
                // Answer when the user decides; a dropped request counts as cancelled.
                let client = client.clone();
                tokio::spawn(async move {
                    let outcome = rx.await.unwrap_or(PermissionOutcome::Cancelled);
                    client.reply(id, Ok(outcome.to_wire())).await;
                });
                let _ = events.send(Incoming::PermissionRequest(request));
            } else {
                // Anything else is the client's to answer: the agent's own
                // methods (Cursor's `cursor/ask_question`, sent unprefixed, or
                // `_`-prefixed ACP extensions), which may wait for the user.
                // A client that does not know one answers "method not found".
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                let (tx, rx) = oneshot::channel();
                let request = ExtensionRequest {
                    session_id: params["sessionId"].as_str().unwrap_or("").to_string(),
                    method: method.to_string(),
                    params,
                    responder: ExtensionResponder(tx),
                };
                let client = client.clone();
                tokio::spawn(async move {
                    let answer = rx
                        .await
                        .unwrap_or_else(|_| Err((-32603, "The client stopped".into())));
                    match answer {
                        Ok(result) => client.reply(id, Ok(result)).await,
                        Err((code, message)) => client.reply(id, Err((code, &message))).await,
                    }
                });
                if let Err(unread) = events.send(Incoming::Extension(request))
                    && let Incoming::Extension(request) = unread.0
                {
                    request.responder.not_handled();
                }
            }
        }
        (None, None) => {}
    }
}

#[cfg(test)]
mod tests;

/// `params` with `_meta` added, when there is one.
fn with_meta(mut params: Value, meta: Option<&Value>) -> Value {
    if let Some(meta) = meta {
        params["_meta"] = meta.clone();
    }
    params
}
