//! `orcd claude-acp` spoken to directly over ACP, with the scripted Claude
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
        let mut child = Command::new(env!("CARGO_BIN_EXE_orcd"))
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
    // The context probe after the turn runs in the background, so its update
    // (the old model's window) can still arrive after the switch.
    let window = loop {
        let usage = agent.wait_update("usage_update").await;
        if usage["size"] != 1_000_000 {
            break usage;
        }
    };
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

#[tokio::test]
async fn effort_fast_background_compaction_and_turn_endings() {
    let config = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    let mut agent = Agent::start(config.path());
    agent
        .call(
            "initialize",
            json!({ "protocolVersion": 1, "clientCapabilities": {} }),
        )
        .await;
    let opened = agent
        .call("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
        .await;
    let sid = opened["result"]["sessionId"].as_str().unwrap().to_string();
    let options = &opened["result"]["configOptions"];
    assert_eq!(option(options, "effort")["currentValue"], "default");
    assert_eq!(option(options, "effort")["category"], "thought_level");
    assert_eq!(option(options, "fast")["currentValue"], "off");

    // Effort and fast mode.
    let set = |id: &str, value: Value| json!({ "sessionId": sid, "configId": id, "value": value });
    let changed = agent
        .call("session/set_config_option", set("effort", json!("high")))
        .await;
    assert_eq!(
        option(&changed["result"]["configOptions"], "effort")["currentValue"],
        "high"
    );
    let changed = agent
        .call("session/set_config_option", set("fast", json!(true)))
        .await;
    assert_eq!(
        option(&changed["result"]["configOptions"], "fast")["currentValue"],
        "on"
    );
    let bad = agent
        .call("session/set_config_option", set("effort", json!("max")))
        .await;
    assert_eq!(bad["error"]["code"], -32602);

    let session = json!({ "sessionId": sid });
    let can_hibernate = agent
        .call("_ao/session/can_hibernate", session.clone())
        .await;
    assert_eq!(can_hibernate["result"]["canHibernate"], true);
    let early = agent
        .call("_ao/session/background_tasks", session.clone())
        .await;
    assert_eq!(early["error"]["code"], -32601, "no snapshot yet");

    let prompt =
        |text: &str| json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": text }] });

    // A background shell: listed, its output read, stopped.
    let answer = agent
        .call("session/prompt", prompt("start it in the background"))
        .await;
    assert_eq!(answer["result"]["stopReason"], "end_turn");
    let tasks = agent
        .call("_ao/session/background_tasks", session.clone())
        .await;
    let task = &tasks["result"]["tasks"][0];
    assert_eq!(task["id"], "bgfake1");
    assert_eq!(task["state"], "running");
    assert_eq!(task["kind"], "shell");
    assert_eq!(task["command"], "sleep 60");
    let output = agent
        .call(
            "_ao/session/background_task_output",
            json!({ "sessionId": sid, "taskId": "bgfake1" }),
        )
        .await;
    assert_eq!(output["result"]["output"], "tick 1\ntick 2\n", "{output}");
    let can_hibernate = agent
        .call("_ao/session/can_hibernate", session.clone())
        .await;
    assert_eq!(
        can_hibernate["result"]["canHibernate"], false,
        "a task runs"
    );
    let stopped = agent
        .call(
            "_ao/session/stop_background_task",
            json!({ "sessionId": sid, "taskId": "bgfake1" }),
        )
        .await;
    assert_eq!(stopped["result"], json!({}), "{stopped}");
    let mut state = Value::Null;
    for _ in 0..50 {
        let tasks = agent
            .call("_ao/session/background_tasks", session.clone())
            .await;
        state = tasks["result"]["tasks"][0]["state"].clone();
        if state == "stopped" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(state, "stopped");
    let again = agent
        .call(
            "_ao/session/stop_background_task",
            json!({ "sessionId": sid, "taskId": "bgfake1" }),
        )
        .await;
    assert_eq!(again["error"]["code"], -32602);

    // Compaction is status, not reply text.
    agent.take_updates();
    let answer = agent.call("session/prompt", prompt("compact now")).await;
    assert_eq!(answer["result"]["stopReason"], "end_turn");
    let mut steps = Vec::new();
    while steps.len() < 3 {
        let update = agent.wait_update("session_info_update").await;
        if let Some(step) = update["_meta"]["orc/compaction"].as_object() {
            steps.push(Value::Object(step.clone()));
        }
    }
    assert_eq!(steps[0]["status"], "started");
    assert_eq!(steps[1]["status"], "completed");
    let freed =
        steps[2]["tokensBefore"].as_u64().unwrap() - steps[2]["tokensAfter"].as_u64().unwrap();
    assert_eq!(freed, 130_000, "{:?}", steps[2]);
    let texts: Vec<Value> = agent
        .take_updates()
        .into_iter()
        .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
        .map(|u| u["content"]["text"].clone())
        .collect();
    assert!(
        !texts
            .iter()
            .any(|t| t.as_str().unwrap_or("").contains("Compacting")),
        "{texts:?}"
    );

    // A result from Claude Code's own cycle does not answer the prompt.
    agent.take_updates();
    let answer = agent.call("session/prompt", prompt("notice this")).await;
    assert_eq!(answer["result"]["stopReason"], "end_turn");
    let said: String = agent
        .take_updates()
        .into_iter()
        .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
        .filter_map(|u| u["content"]["text"].as_str().map(str::to_string))
        .collect();
    assert!(
        said.contains("After the notice."),
        "answered too early: {said}"
    );

    // Going idle without a result fails the turn.
    let lost = agent
        .call("session/prompt", prompt("noresult please"))
        .await;
    assert!(
        lost["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("without a result"),
        "{lost}"
    );
    agent.stop().await;
}

/// A bot's file tools work in its folder without asking and nowhere else, and
/// whatever else asks is refused: the user is never asked.
#[tokio::test]
async fn a_bot_stays_in_its_folder_and_never_asks() {
    let config = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    for profile in ["bot", "botTask"] {
        let mut agent = Agent::start(config.path());
        agent
            .call(
                "initialize",
                json!({ "protocolVersion": 1, "clientCapabilities": {} }),
            )
            .await;
        let opened = agent
            .call(
                "session/new",
                json!({
                    "cwd": cwd, "mcpServers": [],
                    "_meta": { "orc": { "profile": profile, "instructions": "Your name is Ada." } },
                }),
            )
            .await;
        let sid = opened["result"]["sessionId"].as_str().unwrap().to_string();
        agent
            .call(
                "session/prompt",
                json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "fenced" }] }),
            )
            .await;
        assert!(
            !agent
                .seen
                .iter()
                .any(|m| m["method"] == "session/request_permission"),
            "the user is not asked"
        );
        let said: String = agent
            .take_updates()
            .iter()
            .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
            .filter_map(|u| u["content"]["text"].as_str())
            .collect();
        assert_eq!(said, "Yes. No. No. No. No. ", "{profile}");
        agent.stop().await;
    }
}

/// A plain chat can read what Claude Code lets it (its attached files); a
/// Read that asks is for something else and is refused, without asking the user.
#[tokio::test]
async fn a_plain_chat_reads_nothing_but_its_files() {
    let config = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    let mut agent = Agent::start(config.path());
    agent
        .call(
            "initialize",
            json!({ "protocolVersion": 1, "clientCapabilities": {} }),
        )
        .await;
    let opened = agent
        .call(
            "session/new",
            json!({
                "cwd": cwd, "mcpServers": [],
                "_meta": { "orc": { "profile": "chat", "filesDir": cwd } },
            }),
        )
        .await;
    let sid = opened["result"]["sessionId"].as_str().unwrap().to_string();
    let done = agent
        .call(
            "session/prompt",
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "look elsewhere" }] }),
        )
        .await;
    assert_eq!(done["result"]["stopReason"], "end_turn", "{done}");
    assert!(
        !agent
            .seen
            .iter()
            .any(|m| m["method"] == "session/request_permission"),
        "the user is not asked"
    );
    let said: String = agent
        .take_updates()
        .iter()
        .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
        .filter_map(|u| u["content"]["text"].as_str())
        .collect();
    assert_eq!(said, "Refused.");

    // The user's settings can allow Read everywhere; the hook still refuses.
    std::fs::write(work.path().join("note.txt"), "hi").unwrap();
    agent
        .call(
            "session/prompt",
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "hooked" }] }),
        )
        .await;
    let said: String = agent
        .take_updates()
        .iter()
        .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
        .filter_map(|u| u["content"]["text"].as_str())
        .collect();
    assert_eq!(said, "Read. Refused. Refused. ");

    // The client's note goes with its prompt, once, through the prompt hook.
    for (meta, expected) in [
        (
            json!({ "orc": { "context": "Sent: now." } }),
            "[Sent: now.][]",
        ),
        (json!({}), "[][]"),
    ] {
        agent
            .call(
                "session/prompt",
                json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "noted" }], "_meta": meta }),
            )
            .await;
        let said: String = agent
            .take_updates()
            .iter()
            .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
            .filter_map(|u| u["content"]["text"].as_str())
            .collect();
        assert_eq!(said, expected);
    }
    agent.stop().await;
}

/// What a bot's plugins do is for the user to allow; a tool of any other
/// server is refused without asking.
#[tokio::test]
async fn a_bots_plugin_asks() {
    let config = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    for (choice, said, reads) in [
        ("allow", "Yes. No. ", json!([])),
        ("allow_always", "Yes. No. ", json!([])),
        ("reject", "No. No. ", json!([])),
        // It only reads: nobody is asked.
        ("reject", "Yes. No. ", json!(["mcp__notes__add"])),
    ] {
        let mut agent = Agent::start(config.path());
        agent
            .call(
                "initialize",
                json!({ "protocolVersion": 1, "clientCapabilities": {} }),
            )
            .await;
        let opened = agent
            .call(
                "session/new",
                json!({
                    "cwd": work.path().to_string_lossy(),
                    "mcpServers": [{ "name": "notes", "command": "notes", "args": [], "env": [] }],
                    "_meta": { "orc": { "profile": "botTask", "allowedTools": reads } },
                }),
            )
            .await;
        let sid = opened["result"]["sessionId"].as_str().unwrap().to_string();
        let prompt = json!({ "jsonrpc": "2.0", "id": 99, "method": "session/prompt",
            "params": { "sessionId": sid, "prompt": [{ "type": "text", "text": "plugged" }] } });
        agent
            .stdin
            .write_all(format!("{prompt}\n").as_bytes())
            .await
            .unwrap();
        let mut asked = Vec::new();
        loop {
            let message = agent.read().await;
            if message["method"] == "session/request_permission" {
                let answer = json!({ "jsonrpc": "2.0", "id": message["id"], "result": {
                    "outcome": { "outcome": "selected", "optionId": choice } } });
                agent
                    .stdin
                    .write_all(format!("{answer}\n").as_bytes())
                    .await
                    .unwrap();
                asked.push(message["params"]["_meta"]["orc"]["tool"].clone());
            } else if message["id"] == 99 {
                break;
            } else {
                agent.seen.push(message);
            }
        }
        if reads == json!([]) {
            assert_eq!(asked, [json!("mcp__notes__add")]);
        } else {
            assert!(asked.is_empty(), "{asked:?}");
        }
        let text: String = agent
            .take_updates()
            .iter()
            .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
            .filter_map(|u| u["content"]["text"].as_str())
            .collect();
        assert_eq!(text, said, "{choice}");
        agent.stop().await;
    }
}

/// A bot that has a plugin opens the pages a search found or the user wrote
/// of; any other could carry what it read away, so the user is asked.
#[tokio::test]
async fn a_bot_with_a_plugin_asks_for_pages() {
    let config = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let made = "WebFetch(domain:made.example)";
    let given = "WebFetch(domain:given.example)";
    for (profile, note, expected, said) in [
        ("bot", true, vec![made], "Yes. Yes. No. "),
        // Not written by the user: a task's result, and what a task is told.
        ("bot", false, vec![given, made], "Yes. No. No. "),
        ("botTask", true, vec![given, made], "Yes. No. No. "),
    ] {
        let mut agent = Agent::start(config.path());
        agent
            .call(
                "initialize",
                json!({ "protocolVersion": 1, "clientCapabilities": {} }),
            )
            .await;
        let opened = agent
            .call(
                "session/new",
                json!({
                    "cwd": work.path().to_string_lossy(),
                    "mcpServers": [{ "name": "notes", "command": "notes", "args": [], "env": [] }],
                    "_meta": { "orc": { "profile": profile } },
                }),
            )
            .await;
        let sid = &opened["result"]["sessionId"];
        let (asked, text) = pages_asked_for(&mut agent, sid, "browse given.example", note).await;
        assert_eq!(asked, expected, "{profile} {note}");
        assert_eq!(text, said, "{profile} {note}");
        agent.stop().await;
    }
}

/// Sends a prompt and says no to every page. Returns what was asked for and
/// what the agent said.
async fn pages_asked_for(
    agent: &mut Agent,
    sid: &Value,
    text: &str,
    note: bool,
) -> (Vec<Value>, String) {
    let mut params = json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": text }] });
    if note {
        params["_meta"] = json!({ "orc": { "context": "Sent now." } });
    }
    let prompt =
        json!({ "jsonrpc": "2.0", "id": 99, "method": "session/prompt", "params": params });
    agent
        .stdin
        .write_all(format!("{prompt}\n").as_bytes())
        .await
        .unwrap();
    let mut asked = Vec::new();
    loop {
        let message = agent.read().await;
        if message["method"] == "session/request_permission" {
            let answer = json!({ "jsonrpc": "2.0", "id": message["id"], "result": {
                "outcome": { "outcome": "selected", "optionId": "reject" } } });
            agent
                .stdin
                .write_all(format!("{answer}\n").as_bytes())
                .await
                .unwrap();
            asked.push(message["params"]["_meta"]["orc"]["tool"].clone());
        } else if message["id"] == 99 {
            break;
        } else {
            agent.seen.push(message);
        }
    }
    let updates = agent.take_updates();
    let said = updates
        .iter()
        .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
        .filter_map(|u| u["content"]["text"].as_str());
    (asked, said.collect())
}

/// A bot whose last plugin was taken away still knows what it read, so pages
/// go on asking; those it knew before it was reopened go on opening.
#[tokio::test]
async fn a_reopened_bot_still_asks_for_pages() {
    let config = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let cwd = work.path().to_string_lossy().into_owned();
    let start = json!({ "protocolVersion": 1, "clientCapabilities": {} });
    let mut agent = Agent::start(config.path());
    agent.call("initialize", start.clone()).await;
    let opened = agent
        .call(
            "session/new",
            json!({ "cwd": cwd, "mcpServers": [], "_meta": { "orc": { "profile": "bot" } } }),
        )
        .await;
    let sid = opened["result"]["sessionId"].clone();
    // It never had a plugin: nothing asks.
    let (asked, _) = pages_asked_for(&mut agent, &sid, "browse", true).await;
    assert!(asked.is_empty(), "{asked:?}");
    agent.stop().await;

    let found = "WebFetch(domain:found.example)";
    let given = "WebFetch(domain:given.example)";
    let made = "WebFetch(domain:made.example)";
    for (profile, written, expected) in [
        ("bot", "(https://given.example)", vec![made]),
        ("bot", "", vec![given, made]),
        // What a task is told the bot wrote.
        ("botTask", "https://given.example", vec![given, made]),
    ] {
        let mut agent = Agent::start(config.path());
        agent.call("initialize", start.clone()).await;
        let meta = json!({ "profile": profile, "guardPages": true, "given": written });
        let params = json!({ "sessionId": sid, "cwd": cwd, "mcpServers": [],
            "_meta": { "orc": meta } });
        let opened = agent.call("session/resume", params).await;
        assert!(opened["error"].is_null(), "{opened}");
        let (asked, _) = pages_asked_for(&mut agent, &sid, "revisit", true).await;
        assert_eq!(asked, expected, "{profile} {written}");
        assert!(!asked.contains(&json!(found)));
        agent.stop().await;
    }
}
