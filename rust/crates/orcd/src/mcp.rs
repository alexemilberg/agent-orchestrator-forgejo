//! `orcd mcp`: carries MCP messages between a chat's agent (stdio, one JSON
//! object per line) and the daemon, which has the tools
//! ([`orc_daemon::agent_tools`]).

use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use orc_daemon::agent_tools::{KEY_ENV, URL_ENV};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Longer than any tool takes: two minutes for a command on a server, and a
/// little more for sending a mail. The daemon's own answer says what happened.
const TIMEOUT: Duration = Duration::from_secs(240);

pub fn run() -> Result<ExitCode> {
    let missing = "is not set: the orc daemon starts this for a chat's agent";
    let url = std::env::var(URL_ENV).with_context(|| format!("{URL_ENV} {missing}"))?;
    let key = std::env::var(KEY_ENV).with_context(|| format!("{KEY_ENV} {missing}"))?;
    crate::runtime()?.block_on(serve(&url, &key))?;
    Ok(ExitCode::SUCCESS)
}

async fn serve(url: &str, key: &str) -> Result<()> {
    // The daemon is on this computer, whatever proxy the user has.
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(TIMEOUT)
        .build()?;
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let answer = match send(&client, url, key, &line).await {
            Ok(answer) => answer,
            Err(e) => failure(&line, &format!("The orc daemon did not answer: {e:#}")),
        };
        if let Some(answer) = answer {
            let mut out = serde_json::to_vec(&answer)?;
            out.push(b'\n');
            stdout.write_all(&out).await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

/// The daemon's answer; `None` when the message wants none.
async fn send(client: &reqwest::Client, url: &str, key: &str, line: &str) -> Result<Option<Value>> {
    let res = client
        .post(url)
        .bearer_auth(key)
        .body(line.to_string())
        .send()
        .await?
        .error_for_status()?;
    if res.status() == reqwest::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    Ok(Some(res.json().await?))
}

/// A JSON-RPC error for a request; a notification gets no answer.
fn failure(line: &str, message: &str) -> Option<Value> {
    let request: Value = serde_json::from_str(line).ok()?;
    let id = request.get("id").filter(|id| !id.is_null())?;
    Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32603, "message": message } }))
}
