//! Cursor's own ACP requests, answered as the Go driver did
//! (`legacy/.../chatdriver/cursoracp/extensions.go`). Cursor's SDK sends them
//! as named, without ACP's `_` prefix (`cursor/task`); `_cursor/…` is accepted
//! too ([`method`]).
//!
//! - `cursor/task`: a subagent started. Its work arrives as ordinary updates,
//!   so the request only needs an empty answer.
//! - `cursor/create_plan`: a plan to approve. Its todos become the turn's
//!   plan, and an approval asks "Approve plan" / "Reject plan"; Cursor gets
//!   `accepted`, `rejected` or `cancelled`.
//! - `cursor/ask_question`: questions with options (one or several each).
//!   They become a `user_input` activity whose detail is the Go shape
//!   (`inputMode: "form"`, `message`, a JSON-schema `schema`), answered
//!   through `.../conversation/inputs/{requestId}/resolve`; Cursor gets
//!   `answered` (with the chosen option ids), `skipped` or `cancelled`.

use serde_json::{Value, json};

pub const TASK: &str = "cursor/task";
pub const CREATE_PLAN: &str = "cursor/create_plan";
pub const ASK_QUESTION: &str = "cursor/ask_question";

/// A request method as Cursor's, whichever way it is spelled.
pub fn method(name: &str) -> &str {
    name.strip_prefix('_').unwrap_or(name)
}

/// The two choices a plan approval offers.
pub const PLAN_ACCEPT: &str = "accept";
pub const PLAN_REJECT: &str = "reject";

/// The `clientCapabilities` Cursor needs to see before it offers its
/// AskQuestion and CreatePlan tools at all (without them it asks in plain
/// text). As the Go driver: form elicitation and plans; URL elicitation is
/// not handled here, so it is not offered.
pub fn client_capabilities() -> Value {
    json!({ "elicitation": { "form": {} }, "planCapabilities": {} })
}

fn outcome(outcome: &str) -> Value {
    json!({ "outcome": { "outcome": outcome } })
}

/// What Cursor is told when a plan or question is cancelled (an interrupt,
/// the chat ending).
pub fn cancelled() -> Value {
    outcome("cancelled")
}

/// A `cursor/create_plan` request.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub tool_call_id: String,
    /// "Approve Cursor plan: <name>".
    pub summary: String,
    /// ACP plan entries (`content`, `status`, `priority`) from its todos.
    pub entries: Vec<Value>,
    pub overview: String,
    /// The plan itself, as Markdown.
    pub markdown: String,
}

pub fn parse_plan(params: &Value) -> Plan {
    let text = |key: &str| params[key].as_str().unwrap_or("").trim().to_string();
    let entries = params["todos"]
        .as_array()
        .map(|todos| {
            todos
                .iter()
                .map(|todo| {
                    let status = match todo["status"].as_str() {
                        Some("in_progress") => "in_progress",
                        Some("completed") => "completed",
                        _ => "pending",
                    };
                    json!({
                        "content": todo["content"].as_str().unwrap_or(""),
                        "status": status,
                        "priority": "medium",
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let name = text("name");
    Plan {
        tool_call_id: text("toolCallId"),
        summary: format!(
            "Approve Cursor plan: {}",
            if name.is_empty() {
                "proposed changes"
            } else {
                &name
            }
        ),
        entries,
        overview: text("overview"),
        markdown: text("plan"),
    }
}

/// Cursor's answer for the decision taken on a plan.
pub fn plan_outcome(decision: &str) -> Value {
    match decision {
        PLAN_ACCEPT => outcome("accepted"),
        PLAN_REJECT => outcome("rejected"),
        _ => cancelled(),
    }
}

/// The plan approval's options, in the shape approval activities store.
pub fn plan_options() -> Value {
    json!([
        { "id": PLAN_ACCEPT, "name": "Approve plan", "kind": "allow_once" },
        { "id": PLAN_REJECT, "name": "Reject plan", "kind": "reject_once" },
    ])
}

/// One question and the option ids it accepts.
#[derive(Debug, Clone, PartialEq)]
struct Question {
    id: String,
    multiple: bool,
    options: Vec<String>,
}

/// A `cursor/ask_question` request.
#[derive(Debug, Clone, PartialEq)]
pub struct Questions {
    pub tool_call_id: String,
    /// The title, else "Cursor needs input".
    pub message: String,
    /// The Go detail's JSON schema: one required property per question.
    pub schema: Value,
    list: Vec<Question>,
}

/// The questions, or why the request is invalid (none, or one without an
/// id or options).
pub fn parse_questions(params: &Value) -> Result<Questions, String> {
    let raw = params["questions"].as_array().filter(|q| !q.is_empty());
    let Some(raw) = raw else {
        return Err("cursor/ask_question contains no questions".into());
    };
    let mut list = Vec::new();
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for question in raw {
        let id = question["id"].as_str().unwrap_or("").trim().to_string();
        let options = question["options"].as_array().filter(|o| !o.is_empty());
        let (false, Some(options)) = (id.is_empty(), options) else {
            return Err("cursor/ask_question contains an invalid question".into());
        };
        let multiple = question["allowMultiple"].as_bool().unwrap_or(false);
        let choices: Vec<Value> = options
            .iter()
            .map(|o| json!({ "const": o["id"], "title": o["label"] }))
            .collect();
        let mut property = json!({ "title": question["prompt"].as_str().unwrap_or("") });
        if multiple {
            property["type"] = json!("array");
            property["items"] = json!({ "anyOf": choices });
        } else {
            property["type"] = json!("string");
            property["oneOf"] = json!(choices);
        }
        properties.insert(id.clone(), property);
        required.push(json!(id));
        list.push(Question {
            id,
            multiple,
            options: options
                .iter()
                .filter_map(|o| o["id"].as_str().map(str::to_string))
                .collect(),
        });
    }
    let title = params["title"].as_str().unwrap_or("").trim();
    Ok(Questions {
        tool_call_id: params["toolCallId"].as_str().unwrap_or("").to_string(),
        message: if title.is_empty() {
            "Cursor needs input".into()
        } else {
            title.to_string()
        },
        schema: json!({ "type": "object", "properties": properties, "required": required }),
        list,
    })
}

impl Questions {
    /// The Go activity detail for these questions.
    pub fn detail(&self) -> Value {
        json!({
            "inputMode": "form",
            "message": self.message,
            "schema": self.schema,
            "toolCallId": self.tool_call_id,
        })
    }

    /// Cursor's answer for the user's `content` (question id → option id, or
    /// a list of them for a question that allows several), or why it does not
    /// fit the questions.
    pub fn answered(&self, content: &Value) -> Result<Value, String> {
        let mut answers = Vec::new();
        for question in &self.list {
            let value = &content[&question.id];
            let selected: Vec<String> = match value {
                Value::String(id) if !question.multiple => vec![id.clone()],
                Value::Array(ids) if question.multiple => ids
                    .iter()
                    .map(|id| id.as_str().map(str::to_string))
                    .collect::<Option<_>>()
                    .ok_or_else(|| format!("Answer {:?} with option ids.", question.id))?,
                Value::Null => return Err(format!("Question {:?} has no answer.", question.id)),
                _ if question.multiple => {
                    return Err(format!(
                        "Question {:?} takes a list of options.",
                        question.id
                    ));
                }
                _ => return Err(format!("Question {:?} takes one option.", question.id)),
            };
            if let Some(unknown) = selected.iter().find(|id| !question.options.contains(id)) {
                return Err(format!(
                    "{unknown:?} is not an option of question {:?}.",
                    question.id
                ));
            }
            answers.push(json!({ "questionId": question.id, "selectedOptionIds": selected }));
        }
        Ok(json!({ "outcome": { "outcome": "answered", "answers": answers } }))
    }
}

/// Cursor's answer when the user skips the questions.
pub fn skipped() -> Value {
    outcome("skipped")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn questions() -> Value {
        json!({
            "toolCallId": "t1",
            "title": "A few choices",
            "questions": [
                { "id": "db", "prompt": "Which database?", "options": [
                    { "id": "pg", "label": "Postgres" }, { "id": "sqlite", "label": "SQLite" } ] },
                { "id": "extras", "prompt": "Extras?", "allowMultiple": true, "options": [
                    { "id": "auth", "label": "Auth" }, { "id": "logs", "label": "Logs" } ] }
            ]
        })
    }

    #[test]
    fn questions_become_a_go_form() {
        let q = parse_questions(&questions()).unwrap();
        let detail = q.detail();
        assert_eq!(detail["inputMode"], "form");
        assert_eq!(detail["message"], "A few choices");
        assert_eq!(detail["schema"]["required"], json!(["db", "extras"]));
        assert_eq!(
            detail["schema"]["properties"]["db"],
            json!({ "title": "Which database?", "type": "string", "oneOf": [
                { "const": "pg", "title": "Postgres" }, { "const": "sqlite", "title": "SQLite" } ] })
        );
        assert_eq!(
            detail["schema"]["properties"]["extras"]["items"]["anyOf"][1],
            json!({ "const": "logs", "title": "Logs" })
        );
        assert_eq!(
            parse_questions(&json!({ "questions": [] })).unwrap_err(),
            "cursor/ask_question contains no questions"
        );
        assert!(parse_questions(&json!({ "questions": [{ "id": "x", "options": [] }] })).is_err());
        assert_eq!(
            parse_questions(&json!({ "questions": [{ "id": "x", "options": [{ "id": "a" }] }] }))
                .unwrap()
                .message,
            "Cursor needs input"
        );
    }

    #[test]
    fn answers_are_checked_against_the_options() {
        let q = parse_questions(&questions()).unwrap();
        assert_eq!(
            q.answered(&json!({ "db": "pg", "extras": ["auth", "logs"] }))
                .unwrap(),
            json!({ "outcome": { "outcome": "answered", "answers": [
                { "questionId": "db", "selectedOptionIds": ["pg"] },
                { "questionId": "extras", "selectedOptionIds": ["auth", "logs"] } ] } })
        );
        assert!(q.answered(&json!({ "db": "pg", "extras": [] })).is_ok());
        for bad in [
            json!({ "extras": [] }),
            json!({ "db": "mysql", "extras": [] }),
            json!({ "db": ["pg"], "extras": [] }),
            json!({ "db": "pg", "extras": "auth" }),
            json!({ "db": "pg", "extras": [1] }),
        ] {
            assert!(q.answered(&bad).is_err(), "{bad}");
        }
        assert_eq!(skipped(), json!({ "outcome": { "outcome": "skipped" } }));
    }

    #[test]
    fn plans_become_entries_and_an_approval() {
        let plan = parse_plan(&json!({
            "toolCallId": "t2", "name": "Add auth", "overview": "Login first", "plan": "# Steps",
            "todos": [
                { "id": "1", "content": "Schema", "status": "completed" },
                { "id": "2", "content": "Routes", "status": "in_progress" },
                { "id": "3", "content": "Tests" }
            ]
        }));
        assert_eq!(plan.summary, "Approve Cursor plan: Add auth");
        assert_eq!(
            plan.entries
                .iter()
                .map(|e| e["status"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["completed", "in_progress", "pending"]
        );
        assert_eq!(plan.markdown, "# Steps");
        assert_eq!(
            parse_plan(&json!({})).summary,
            "Approve Cursor plan: proposed changes"
        );
        assert_eq!(plan_outcome(PLAN_ACCEPT)["outcome"]["outcome"], "accepted");
        assert_eq!(plan_outcome(PLAN_REJECT)["outcome"]["outcome"], "rejected");
        assert_eq!(plan_outcome("other"), cancelled());
    }
}
