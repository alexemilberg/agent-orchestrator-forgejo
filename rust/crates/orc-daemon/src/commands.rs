//! Slash commands: what a chat's agent accepts after a `/`.
//!
//! Agents over ACP report their commands (built-ins, and skills and custom
//! commands, which they list the same way) in `available_commands_update`,
//! and run one when a prompt starts with `/name`. So orc needs no protocol of
//! its own to invoke them: the chat stores the latest list, the composer
//! offers it, and the text goes to the agent as typed.
//!
//! A chat's agent reports its list only once it runs, so a chat that has not
//! started yet is offered the list its agent last reported in the same
//! project (whose project skills it shares), else in any project.

use orc_acp::AvailableCommand;
use serde_json::{Value, json};

/// The list as stored on the session row.
pub fn to_stored(commands: &[AvailableCommand]) -> String {
    Value::Array(
        commands
            .iter()
            .map(|c| json!({ "name": c.name, "description": c.description, "hint": c.hint }))
            .collect(),
    )
    .to_string()
}

/// The stored list back; empty when there is none (or it does not parse).
pub fn parse_stored(stored: &str) -> Vec<AvailableCommand> {
    let value = serde_json::from_str::<Value>(stored).unwrap_or(Value::Null);
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some(AvailableCommand {
                name: c["name"].as_str().filter(|n| !n.is_empty())?.to_string(),
                description: c["description"].as_str().unwrap_or("").to_string(),
                hint: c["hint"].as_str().map(str::to_string),
            })
        })
        .collect()
}

/// `GET .../conversation/skills`, in the old daemon's shape
/// (`ConversationSkillsResponse`). `source` is `agent`: ACP does not say
/// whether a command is a built-in or a skill. `fromOtherProject`
/// (Rust-only) is true when the list was reported in another project's chat,
/// so its project skills may not exist here.
pub fn skills_view(commands: &[AvailableCommand], from_other_project: bool) -> Value {
    json!({
        "fromOtherProject": from_other_project,
        "skills": commands
            .iter()
            .map(|c| {
                let mut skill = json!({
                    "name": c.name,
                    "displayName": c.name,
                    "description": c.description,
                    "source": "agent",
                });
                if let Some(hint) = &c.hint {
                    skill["inputHint"] = json!(hint);
                }
                skill
            })
            .collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str, hint: Option<&str>) -> AvailableCommand {
        AvailableCommand {
            name: name.into(),
            description: format!("{name} it"),
            hint: hint.map(str::to_string),
        }
    }

    #[test]
    fn stored_round_trips() {
        let list = vec![
            command("compact", Some("<instructions>")),
            command("review", None),
        ];
        assert_eq!(parse_stored(&to_stored(&list)), list);
        assert!(parse_stored("").is_empty());
        assert!(parse_stored("not json").is_empty());
    }

    #[test]
    fn skills_view_matches_the_old_shape() {
        let view = skills_view(
            &[
                command("compact", Some("<instructions>")),
                command("review", None),
            ],
            false,
        );
        assert_eq!(
            view,
            json!({ "fromOtherProject": false, "skills": [
                { "name": "compact", "displayName": "compact", "description": "compact it",
                  "source": "agent", "inputHint": "<instructions>" },
                { "name": "review", "displayName": "review", "description": "review it",
                  "source": "agent" },
            ] })
        );
        assert_eq!(skills_view(&[], true)["fromOtherProject"], true);
    }
}
