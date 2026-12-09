//! `aors claude-acp` spoken to directly over ACP, with the scripted Claude
//! Code (`fake-claude`): what the daemon does not keep (configuration options,
//! slash commands, titles, `session/load`'s replay) is checked here.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

struct Agent {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    next_id: i64,
    /// Notifications read and not yet taken.
    seen: Vec<Value>,
}

impl Agent {
    fn start(config: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_aors"))
            .arg("claude-acp")
            .env("CLAUDE_CODE_EXECUTABLE", env!("CARGO_BIN_EXE_fake-claude"))
            .env("CLAUDE_CONFIG_DIR", config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Self {
            child,
            stdin,
            lines,
            next_id: 0,
            seen: Vec::new(),
        }
    }

    async fn read(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
            .await
            .expect("the agent answers in time")
            .unwrap()
            .expect("the agent is still there");
        serde_json::from_str(&line).unwrap()
    }

    /// Sends a request; its answer (`result` or `error`), with the
    /// notifications that came first kept in `seen`.
    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        loop {
            let message = self.read().await;
            if message["id"] == id && message.get("method").is_none() {
                return message;
            }
            self.seen.push(message);
        }
    }

    /// Updates read so far (and drops them).
    fn take_updates(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.seen)
            .into_iter()
            .filter(|m| m["method"] == "session/update")
            .map(|m| m["params"]["update"].clone())
            .collect()
    }

    /// Reads until an update of `kind` arrives.
    async fn wait_update(&mut self, kind: &str) -> Value {
        if let Some(at) = self
            .seen
            .iter()
            .position(|m| m["params"]["update"]["sessionUpdate"] == kind)
        {
            return self.seen.remove(at)["params"]["update"].clone();
        }
        loop {
            let message = self.read().await;
            if message["params"]["update"]["sessionUpdate"] == kind {
                return message["params"]["update"].clone();
            }
            self.seen.push(message);
        }
    }

    async fn stop(mut self) {
        drop(self.stdin);
        let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

fn option<'a>(options: &'a Value, id: &str) -> &'a Value {
    options
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == id)
        .unwrap()
}

#[tokio::test]
async fn options_commands_titles_and_load() {
    let config = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();

    let mut agent = Agent::start(config.path());
    let init = agent
        .call(
            "initialize",
            json!({ "protocolVersion": 1, "clientCapabilities": {} }),
        )
        .await;
    let caps = &init["result"]["agentCapabilities"];
    assert_eq!(caps["loadSession"], true);
    assert!(caps["sessionCapabilities"]["resume"].is_object());

    let opened = agent
        .call("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = opened["result"]["sessionId"].as_str().unwrap().to_string();
    let options = &opened["result"]["configOptions"];
    assert_eq!(option(options, "mode")["currentValue"], "default");
    assert_eq!(option(options, "model")["currentValue"], "default");
    let commands = agent.wait_update("available_commands_update").await;
    assert_eq!(commands["availableCommands"][0]["name"], "compact");

    let answer = agent
        .call(
            "session/prompt",
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "hello" }] }),
        )
        .await;
    assert_eq!(answer["result"]["stopReason"], "end_turn");
    let title = agent.wait_update("session_info_update").await;
    assert_eq!(title["title"], "Fake: hello");

    let bad = agent
        .call(
            "session/set_config_option",
            json!({ "sessionId": sid, "configId": "mode", "value": "nope" }),
        )
        .await;
    assert_eq!(bad["error"]["code"], -32602);
    agent.take_updates();
    let changed = agent
        .call(
            "session/set_config_option",
            json!({ "sessionId": sid, "configId": "model", "value": "haiku" }),
        )
        .await;
    let options = &changed["result"]["configOptions"];
    assert_eq!(option(options, "model")["currentValue"], "haiku");
    let modes: Vec<&str> = option(options, "mode")["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["value"].as_str().unwrap())
        .collect();
    assert!(!modes.contains(&"auto"), "{modes:?}");
    let window = agent.wait_update("usage_update").await;
    assert_eq!(window["size"], 200_000, "the new model's window");
    agent.stop().await;

    // A new agent reopens the conversation and replays it before answering.
    let mut agent = Agent::start(config.path());
    agent
        .call(
            "initialize",
            json!({ "protocolVersion": 1, "clientCapabilities": {} }),
        )
        .await;
    let loaded = agent
        .call(
            "session/load",
            json!({ "sessionId": sid, "cwd": cwd, "mcpServers": [] }),
        )
        .await;
    assert!(loaded["result"]["configOptions"].is_array(), "{loaded}");
    let replay = agent.take_updates();
    let kinds: Vec<&str> = replay
        .iter()
        .map(|u| u["sessionUpdate"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "user_message_chunk",
            "agent_thought_chunk",
            "tool_call",
            "tool_call_update",
            "agent_message_chunk"
        ]
    );
    assert_eq!(replay[0]["content"]["text"], "hello");
    assert_eq!(replay[2]["title"], "Read README.md");
    assert_eq!(replay[3]["status"], "completed");
    assert_eq!(replay[4]["content"]["text"], "You said: hello");
    agent.wait_update("available_commands_update").await;

    let unknown = agent
        .call(
            "session/resume",
            json!({ "sessionId": "00000000-0000-4000-8000-000000000000", "cwd": cwd, "mcpServers": [] }),
        )
        .await;
    assert_eq!(unknown["error"]["code"], -32002);
    agent.stop().await;
}
