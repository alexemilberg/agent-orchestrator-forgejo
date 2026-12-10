use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};
use tokio::sync::mpsc::UnboundedReceiver;

use super::*;

/// The agent's end of an in-memory connection.
struct Agent {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    writer: WriteHalf<DuplexStream>,
}

impl Agent {
    async fn recv(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(5), self.lines.next_line())
            .await
            .expect("the client sent nothing")
            .unwrap()
            .expect("the client closed");
        serde_json::from_str(&line).unwrap()
    }

    async fn send(&mut self, message: Value) {
        let mut line = serde_json::to_vec(&message).unwrap();
        line.push(b'\n');
        self.writer.write_all(&line).await.unwrap();
    }

    async fn answer(&mut self, request: &Value, result: Value) {
        self.send(json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }))
            .await;
    }

    async fn update(&mut self, update: Value) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": { "sessionId": "s1", "update": update },
        }))
        .await;
    }
}

fn connect() -> (Client, UnboundedReceiver<Incoming>, Agent) {
    let (client_end, agent_end) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_end);
    let (agent_read, agent_write) = tokio::io::split(agent_end);
    let (client, events) = Client::connect(client_read, client_write);
    let agent = Agent {
        lines: BufReader::new(agent_read).lines(),
        writer: agent_write,
    };
    (client, events, agent)
}

async fn next(events: &mut UnboundedReceiver<Incoming>) -> Incoming {
    tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("no event")
        .expect("events ended")
}

#[tokio::test]
async fn handshake_session_and_a_streamed_turn() {
    let (client, mut events, mut agent) = connect();

    let init = tokio::spawn({
        let client = client.clone();
        async move { client.initialize("aors", "0.1.0").await }
    });
    let req = agent.recv().await;
    assert_eq!(req["method"], "initialize");
    assert_eq!(req["params"]["protocolVersion"], 1);
    assert_eq!(req["params"]["clientCapabilities"]["terminal"], false);
    assert_eq!(
        req["params"]["clientCapabilities"]["fs"]["readTextFile"],
        false
    );
    assert_eq!(req["params"]["clientInfo"]["name"], "aors");
    agent
        .answer(
            &req,
            json!({ "protocolVersion": 1, "agentCapabilities": { "loadSession": true }, "agentInfo": { "name": "fake", "version": "9" } }),
        )
        .await;
    let init = init.await.unwrap().unwrap();
    assert_eq!(init.protocol_version, 1);
    assert!(init.load_session);
    assert!(
        !init.resume_session,
        "no sessionCapabilities.resume advertised"
    );
    assert_eq!(init.agent_name.as_deref(), Some("fake"));

    let session = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .new_session(std::path::Path::new("/repo"), None)
                .await
        }
    });
    let req = agent.recv().await;
    assert_eq!(req["method"], "session/new");
    assert_eq!(req["params"]["cwd"], "/repo");
    assert_eq!(req["params"]["mcpServers"], json!([]));
    agent.answer(&req, json!({ "sessionId": "s1" })).await;
    let opened = session.await.unwrap().unwrap();
    assert_eq!(opened.session_id, "s1");
    assert!(opened.config_options.is_empty(), "none advertised");

    let turn = tokio::spawn({
        let client = client.clone();
        async move { client.prompt("s1", "hello").await }
    });
    let req = agent.recv().await;
    assert_eq!(req["method"], "session/prompt");
    assert_eq!(
        req["params"]["prompt"],
        json!([{ "type": "text", "text": "hello" }])
    );

    agent
        .update(json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": "hmm" } }))
        .await;
    agent
        .update(json!({
            "sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read README.md", "kind": "read",
            "status": "pending", "locations": [{ "path": "/repo/README.md" }],
            "content": [{ "type": "content", "content": { "type": "text", "text": "# Title" } }]
        }))
        .await;
    agent
        .update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed" }))
        .await;
    agent
        .update(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "Hi" } }))
        .await;
    agent
        .update(json!({ "sessionUpdate": "plan", "entries": [{ "content": "Do it", "status": "pending", "priority": "high" }] }))
        .await;
    agent
        .update(json!({ "sessionUpdate": "session_info_update", "title": "Greeting" }))
        .await;
    agent
        .update(json!({ "sessionUpdate": "available_commands_update", "availableCommands": [] }))
        .await;
    agent
        .answer(&req, json!({ "stopReason": "end_turn" }))
        .await;

    let mut updates = Vec::new();
    for _ in 0..7 {
        match next(&mut events).await {
            Incoming::Update { session_id, update } => {
                assert_eq!(session_id, "s1");
                updates.push(update);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(
        updates[0],
        SessionUpdate::AgentThoughtChunk { text: "hmm".into() }
    );
    let SessionUpdate::ToolCall(call) = &updates[1] else {
        panic!("{:?}", updates[1])
    };
    assert_eq!(call.tool_call_id, "t1");
    assert_eq!(call.title, "Read README.md");
    assert_eq!(call.kind.as_deref(), Some("read"));
    assert_eq!(call.status.as_deref(), Some("pending"));
    assert_eq!(call.text, "# Title");
    assert_eq!(call.locations, vec!["/repo/README.md".to_string()]);
    assert!(call.diffs.is_empty());
    let SessionUpdate::ToolCallUpdate(change) = &updates[2] else {
        panic!()
    };
    assert_eq!(change.status.as_deref(), Some("completed"));
    assert_eq!(change.title, None, "absent fields stay None");
    assert_eq!(change.diffs, None);
    assert_eq!(
        updates[3],
        SessionUpdate::AgentMessageChunk { text: "Hi".into() }
    );
    let SessionUpdate::Plan { entries } = &updates[4] else {
        panic!()
    };
    assert_eq!(entries[0].content, "Do it");
    assert_eq!(
        updates[5],
        SessionUpdate::SessionInfo {
            title: Some("Greeting".into())
        }
    );
    assert_eq!(
        updates[6],
        SessionUpdate::Other {
            kind: "available_commands_update".into()
        }
    );

    assert_eq!(turn.await.unwrap().unwrap(), StopReason::EndTurn);
}

#[tokio::test]
async fn permission_requests_wait_for_the_user() {
    let (_client, mut events, mut agent) = connect();
    agent
        .send(json!({
            "jsonrpc": "2.0", "id": "perm-1", "method": "session/request_permission",
            "params": {
                "sessionId": "s1",
                "toolCall": { "toolCallId": "t9", "title": "Edit main.rs", "kind": "edit" },
                "options": [
                    { "optionId": "allow", "name": "Allow", "kind": "allow_once" },
                    { "optionId": "deny", "name": "Reject", "kind": "reject_once" }
                ]
            }
        }))
        .await;
    let Incoming::PermissionRequest(request) = next(&mut events).await else {
        panic!()
    };
    assert_eq!(request.session_id, "s1");
    assert_eq!(request.tool_call.title.as_deref(), Some("Edit main.rs"));
    assert_eq!(request.options.len(), 2);
    assert_eq!(request.options[1].kind, "reject_once");

    let (_facts, responder) = request.into_parts();
    responder.respond(PermissionOutcome::Selected("allow".into()));
    let answer = agent.recv().await;
    assert_eq!(answer["id"], "perm-1", "the agent's string id is echoed");
    assert_eq!(
        answer["result"]["outcome"],
        json!({ "outcome": "selected", "optionId": "allow" })
    );

    // A request dropped without an answer is cancelled.
    agent
        .send(json!({
            "jsonrpc": "2.0", "id": 7, "method": "session/request_permission",
            "params": { "sessionId": "s1", "toolCall": { "toolCallId": "t10" }, "options": [] }
        }))
        .await;
    let Incoming::PermissionRequest(request) = next(&mut events).await else {
        panic!()
    };
    drop(request);
    let answer = agent.recv().await;
    assert_eq!(answer["id"], 7);
    assert_eq!(
        answer["result"]["outcome"],
        json!({ "outcome": "cancelled" })
    );
}

#[tokio::test]
async fn unknown_agent_requests_get_method_not_found() {
    // The client is asked (Cursor's own methods come unprefixed) and declines.
    let (_client, mut events, mut agent) = connect();
    agent
        .send(json!({ "jsonrpc": "2.0", "id": 3, "method": "fs/read_text_file", "params": { "path": "/etc/passwd" } }))
        .await;
    let Incoming::Extension(request) = next(&mut events).await else {
        panic!("expected the request to reach the client")
    };
    assert_eq!(request.method, "fs/read_text_file");
    request.responder.not_handled();
    let answer = agent.recv().await;
    assert_eq!(answer["id"], 3);
    assert_eq!(answer["error"]["code"], -32601);

    // With nobody reading the events, the library declines on its own.
    let (_client, events, mut agent) = connect();
    drop(events);
    agent
        .send(json!({ "jsonrpc": "2.0", "id": 4, "method": "cursor/task", "params": {} }))
        .await;
    assert_eq!(agent.recv().await["error"]["code"], -32601);
}

#[tokio::test]
async fn extension_requests_are_the_clients_to_answer() {
    let (_client, mut events, mut agent) = connect();
    agent
        .send(json!({ "jsonrpc": "2.0", "id": 4, "method": "_cursor/task", "params": { "sessionId": "s1", "toolCallId": "t1" } }))
        .await;
    let Incoming::Extension(request) = next(&mut events).await else {
        panic!("expected an extension request")
    };
    assert_eq!(request.method, "_cursor/task");
    assert_eq!(request.session_id, "s1");
    assert_eq!(request.params["toolCallId"], "t1");
    request.responder.respond(json!({}));
    let answer = agent.recv().await;
    assert_eq!(answer, json!({ "jsonrpc": "2.0", "id": 4, "result": {} }));

    // One the client does not handle, and one it drops.
    agent
        .send(json!({ "jsonrpc": "2.0", "id": 5, "method": "_other/thing", "params": {} }))
        .await;
    let Incoming::Extension(request) = next(&mut events).await else {
        panic!("expected an extension request")
    };
    request.responder.not_handled();
    assert_eq!(agent.recv().await["error"]["code"], -32601);
    agent
        .send(json!({ "jsonrpc": "2.0", "id": 6, "method": "_other/thing", "params": {} }))
        .await;
    drop(next(&mut events).await);
    assert_eq!(agent.recv().await["error"]["code"], -32603);
}

#[tokio::test]
async fn rpc_errors_cancel_and_close() {
    let (client, mut events, mut agent) = connect();

    let failing = tokio::spawn({
        let client = client.clone();
        async move { client.prompt("s1", "x").await }
    });
    let req = agent.recv().await;
    agent
        .send(json!({ "jsonrpc": "2.0", "id": req["id"], "error": { "code": -32000, "message": "Authentication required" } }))
        .await;
    match failing.await.unwrap() {
        Err(AcpError::Rpc { code, message, .. }) => {
            assert_eq!(code, -32000);
            assert_eq!(message, "Authentication required");
        }
        other => panic!("{other:?}"),
    }

    client.cancel("s1").await.unwrap();
    let cancel = agent.recv().await;
    assert_eq!(cancel["method"], "session/cancel");
    assert_eq!(cancel["params"]["sessionId"], "s1");
    assert!(cancel.get("id").is_none(), "cancel is a notification");

    // Garbage lines are skipped, not fatal.
    agent.writer.write_all(b"not json\n\n").await.unwrap();

    // Closing fails what is still waiting and ends the event stream.
    let waiting = tokio::spawn({
        let client = client.clone();
        async move { client.prompt("s1", "y").await }
    });
    let _ = agent.recv().await;
    drop(agent);
    assert!(matches!(waiting.await.unwrap(), Err(AcpError::Closed(_))));
    assert!(matches!(next(&mut events).await, Incoming::Closed { .. }));
    assert!(client.prompt("s1", "z").await.is_err());
}

#[test]
fn diff_blocks_become_file_diffs() {
    let change = ToolCallUpdate::from_wire(&json!({
        "toolCallId": "t1",
        "content": [
            { "type": "diff", "path": "/repo/a.rs", "oldText": "a\n", "newText": "b\n" },
            { "type": "content", "content": { "type": "text", "text": "note" } },
            { "type": "diff", "path": "/repo/new.rs", "newText": "x\n" },
            { "type": "diff", "path": "", "newText": "nameless" }
        ]
    }));
    assert_eq!(
        change.diffs,
        Some(vec![
            FileDiff {
                path: "/repo/a.rs".into(),
                old_text: Some("a\n".into()),
                new_text: "b\n".into()
            },
            FileDiff {
                path: "/repo/new.rs".into(),
                old_text: None,
                new_text: "x\n".into()
            },
        ])
    );
    assert_eq!(
        change.text.as_deref(),
        Some("Edited /repo/a.rs\nnote\nEdited /repo/new.rs")
    );
    // Content without an edit says nothing about the edits.
    let text_only = ToolCallUpdate::from_wire(&json!({
        "toolCallId": "t1",
        "content": [{ "type": "content", "content": { "type": "text", "text": "done" } }]
    }));
    assert_eq!(text_only.diffs, None);
}

#[test]
fn stop_reasons() {
    assert_eq!(StopReason::from_wire("cancelled"), StopReason::Cancelled);
    assert_eq!(StopReason::from_wire("refusal"), StopReason::Refusal);
    assert_eq!(
        StopReason::from_wire("new_thing"),
        StopReason::Other("new_thing".into())
    );
}

#[tokio::test]
async fn reopening_sessions() {
    let (client, _events, mut agent) = connect();

    let init = tokio::spawn({
        let client = client.clone();
        async move { client.initialize("aors", "0.1.0").await }
    });
    let req = agent.recv().await;
    agent
        .answer(&req, json!({ "protocolVersion": 1, "agentCapabilities": { "loadSession": true, "sessionCapabilities": { "resume": {} } } }))
        .await;
    let init = init.await.unwrap().unwrap();
    assert!(init.load_session && init.resume_session);

    let resume = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .resume_session("s1", std::path::Path::new("/repo"), None)
                .await
        }
    });
    let req = agent.recv().await;
    assert_eq!(req["method"], "session/resume");
    assert_eq!(
        req["params"],
        json!({ "sessionId": "s1", "cwd": "/repo", "mcpServers": [] })
    );
    agent.answer(&req, json!({})).await;
    resume.await.unwrap().unwrap();

    let load = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .load_session("gone", std::path::Path::new("/repo"), None)
                .await
        }
    });
    let req = agent.recv().await;
    assert_eq!(req["method"], "session/load");
    agent
        .send(json!({ "jsonrpc": "2.0", "id": req["id"], "error": { "code": -32002, "message": "Resource not found" } }))
        .await;
    let err = load.await.unwrap().unwrap_err();
    assert!(err.is_resource_not_found(), "{err:?}");
    assert!(!AcpError::Closed("x".into()).is_resource_not_found());
    // Cursor: invalid params, saying the session is not found.
    let cursor = |data: Value| AcpError::Rpc {
        code: -32602,
        message: "Invalid params".into(),
        data: Some(data),
    };
    assert!(cursor(json!({ "message": "Session \"s1\" not found" })).is_resource_not_found());
    assert!(!cursor(json!({ "message": "cwd must be absolute" })).is_resource_not_found());
}

#[tokio::test]
async fn config_options_settings_and_usage() {
    let (client, mut events, mut agent) = connect();

    let session = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .new_session(std::path::Path::new("/repo"), None)
                .await
        }
    });
    let req = agent.recv().await;
    agent
        .answer(
            &req,
            json!({
                "sessionId": "s1",
                "configOptions": [
                    { "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default",
                      "options": [
                        { "value": "default", "name": "Manual", "description": "Asks first" },
                        { "value": "plan", "name": "Plan Mode" }
                      ] },
                    { "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "opus",
                      "options": [
                        { "group": "latest", "name": "Latest", "options": [{ "value": "opus", "name": "Opus" }] },
                        { "value": "haiku" }
                      ] },
                    { "id": "fast", "name": "Fast mode", "type": "boolean", "currentValue": true },
                    { "id": "future", "name": "Something new", "type": "slider", "currentValue": 3 }
                ]
            }),
        )
        .await;
    let opened = session.await.unwrap().unwrap();
    let ids: Vec<&str> = opened
        .config_options
        .iter()
        .map(|o| o.id.as_str())
        .collect();
    assert_eq!(ids, ["mode", "model", "fast"], "an unknown type is skipped");
    let mode = &opened.config_options[0];
    assert_eq!(mode.category.as_deref(), Some("mode"));
    assert_eq!(mode.current(), Some("default"));
    assert_eq!(mode.choices()[0].description.as_deref(), Some("Asks first"));
    let model = &opened.config_options[1];
    let values: Vec<&str> = model.choices().iter().map(|c| c.value.as_str()).collect();
    assert_eq!(values, ["opus", "haiku"], "groups are flattened");
    assert_eq!(
        model.choices()[1].name,
        "haiku",
        "a nameless choice is named by its value"
    );
    assert_eq!(opened.config_options[2].value, ConfigValue::Boolean(true));
    // The wire shape round-trips (flat).
    assert_eq!(
        ConfigOption::from_wire(&model.to_wire()).as_ref(),
        Some(model)
    );

    // Setting a value returns the agent's whole new catalog.
    let set = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .set_config_option("s1", "model", json!("haiku"))
                .await
        }
    });
    let req = agent.recv().await;
    assert_eq!(req["method"], "session/set_config_option");
    assert_eq!(
        req["params"],
        json!({ "sessionId": "s1", "configId": "model", "value": "haiku" })
    );
    agent
        .answer(&req, json!({ "configOptions": [
            { "id": "model", "name": "Model", "type": "select", "currentValue": "haiku", "options": [{ "value": "haiku", "name": "Haiku" }] }
        ] }))
        .await;
    let catalog = set.await.unwrap().unwrap().expect("a catalog");
    assert_eq!(catalog[0].current(), Some("haiku"));

    // An answer without a catalog says nothing about the others.
    let set = tokio::spawn({
        let client = client.clone();
        async move { client.set_config_option("s1", "fast", json!(false)).await }
    });
    let req = agent.recv().await;
    assert_eq!(req["params"]["value"], json!(false));
    agent.answer(&req, json!({})).await;
    assert_eq!(set.await.unwrap().unwrap(), None);

    agent
        .update(json!({ "sessionUpdate": "config_option_update", "configOptions": [
            { "id": "mode", "name": "Mode", "type": "select", "currentValue": "plan", "options": [{ "value": "plan", "name": "Plan Mode" }] }
        ] }))
        .await;
    agent
        .update(json!({ "sessionUpdate": "current_mode_update", "currentModeId": "acceptEdits" }))
        .await;
    agent
        .update(json!({ "sessionUpdate": "usage_update", "used": 52000, "size": 200000, "cost": { "amount": 0.4, "currency": "USD" } }))
        .await;
    let mut updates = Vec::new();
    for _ in 0..3 {
        match next(&mut events).await {
            Incoming::Update { update, .. } => updates.push(update),
            other => panic!("unexpected {other:?}"),
        }
    }
    let SessionUpdate::ConfigOptions(options) = &updates[0] else {
        panic!("{:?}", updates[0])
    };
    assert_eq!(options[0].current(), Some("plan"));
    assert_eq!(
        updates[1],
        SessionUpdate::CurrentMode {
            mode_id: "acceptEdits".into()
        }
    );
    assert_eq!(
        updates[2],
        SessionUpdate::Usage {
            used: 52000,
            size: 200000
        }
    );
}
