//! A chat's background work: the shells and subagents its agent left running
//! (Claude Code's `run_in_background`), as `orcd claude-acp` reports them.
//!
//! - `GET /api/v1/sessions/{id}/background-tasks`
//! - `GET /api/v1/sessions/{id}/background-tasks/{taskId}/output`
//! - `POST /api/v1/sessions/{id}/background-tasks/{taskId}/stop`
//!
//! Shapes follow the Go daemon's `BackgroundTasksResponse`,
//! `BackgroundTaskOutputResponse` and its `BACKGROUND_TASK_NOT_STOPPABLE`
//! conflict. A chat whose agent is not running, or does not report its
//! background work (any harness but Claude Code), answers `unavailable`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use chrono::Utc;
use orc_acp::{AcpError, INVALID_PARAMS};
use serde_json::{Value, json};

use crate::chat::driver_unavailable;
use crate::envelope::ApiError;
use crate::sessions::Sessions;

/// The most output lines a reading returns (the Go daemon's limit).
const OUTPUT_LINES: usize = 200;
/// The most output bytes asked of the agent (64 KB, also the Go limit).
const OUTPUT_BYTES: u64 = 65_536;

/// The agent's own words for a request it could not serve, for the log.
fn unanswered(id: &str, what: &str, answer: &Option<Result<Value, AcpError>>) {
    if let Some(Err(err)) = answer {
        tracing::debug!(session = %id, error = %err, "the agent did not report its {what}");
    }
}

pub async fn list_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    let (generation, answer) = s
        .extension(&id, "_ao/session/background_tasks", json!({}))
        .await?;
    unanswered(&id, "background tasks", &answer);
    let tasks = match answer {
        Some(Ok(snapshot)) => snapshot["tasks"].as_array().cloned(),
        _ => None,
    };
    Ok(Json(json!({
        "sessionId": id,
        "controllerGeneration": generation.map(|g| g.to_string()).unwrap_or_default(),
        "availability": if tasks.is_some() { "ready" } else { "unavailable" },
        "observedAt": tasks.is_some().then(|| Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        "tasks": tasks.unwrap_or_default(),
    })))
}

pub async fn output_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath((id, task_id)): UrlPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let (_, answer) = s
        .extension(
            &id,
            "_ao/session/background_task_output",
            json!({ "taskId": task_id, "maxBytes": OUTPUT_BYTES }),
        )
        .await?;
    unanswered(&id, "background task output", &answer);
    let mut out = json!({ "sessionId": id, "taskId": task_id, "availability": "unavailable",
        "output": "", "truncated": false });
    if let Some(Ok(reading)) = answer {
        let (text, cut) = clean_output(reading["output"].as_str().unwrap_or(""));
        out["availability"] = json!("ready");
        out["output"] = json!(text);
        out["truncated"] = json!(cut || reading["truncated"] == true);
    }
    Ok(Json(out))
}

pub async fn stop_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath((id, task_id)): UrlPath<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (_, answer) = s
        .extension(
            &id,
            "_ao/session/stop_background_task",
            json!({ "taskId": task_id }),
        )
        .await?;
    match answer {
        Some(Ok(_)) => Ok(StatusCode::NO_CONTENT),
        // Not running (any more), or not this agent's to stop.
        Some(Err(AcpError::Rpc { code, .. })) if code == INVALID_PARAMS => Err(ApiError::conflict(
            "BACKGROUND_TASK_NOT_STOPPABLE",
            "this background task cannot be stopped",
        )),
        Some(Err(err)) => Err(ApiError::conflict(
            "BACKGROUND_TASK_STOP_FAILED",
            format!("The agent did not stop the task: {err}"),
        )),
        None => Err(driver_unavailable()),
    }
}

/// Output as a terminal would show it, in plain text: escape sequences and
/// control characters removed, a line rewritten with `\r` (a progress bar)
/// kept as last written, and at most the last [`OUTPUT_LINES`] lines. Also
/// whether lines were left out.
pub fn clean_output(raw: &str) -> (String, bool) {
    let mut plain = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // CSI: parameters up to a final byte in @..~.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC (and DCS, PM, APC): up to BEL or ESC \.
                Some(']' | 'P' | '^' | '_') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\n' | '\t' | '\r' => plain.push(c),
            c if c.is_control() => {}
            c => plain.push(c),
        }
    }
    let lines: Vec<&str> = plain
        .split('\n')
        .map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            line.rsplit('\r')
                .find(|part| !part.is_empty())
                .unwrap_or("")
        })
        .collect();
    // A trailing newline ends the last line rather than starting another.
    let lines = match lines.split_last() {
        Some((&"", rest)) => rest,
        _ => &lines[..],
    };
    let cut = lines.len() > OUTPUT_LINES;
    let kept = &lines[lines.len().saturating_sub(OUTPUT_LINES)..];
    let mut text = kept.join("\n");
    if !kept.is_empty() {
        text.push('\n');
    }
    (text, cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_reads_as_a_terminal_shows_it() {
        let (text, cut) =
            clean_output("\u{1b}[32mok\u{1b}[0m\r\n\u{1b}]0;title\u{7}50%\r100%\nbell\u{7}!\n");
        assert_eq!(text, "ok\n100%\nbell!\n");
        assert!(!cut);
        assert_eq!(clean_output(""), (String::new(), false));
        assert_eq!(clean_output("no newline").0, "no newline\n");
    }

    #[test]
    fn output_keeps_the_last_lines() {
        let raw: String = (0..250).map(|i| format!("line {i}\n")).collect();
        let (text, cut) = clean_output(&raw);
        assert!(cut);
        assert_eq!(text.lines().count(), OUTPUT_LINES);
        assert!(text.starts_with("line 50\n"));
        assert!(text.ends_with("line 249\n"));
    }
}
