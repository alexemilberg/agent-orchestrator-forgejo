//! A chat's model and permission mode, and the agent's settings catalog.
//!
//! Claude Code over ACP advertises its settings as `configOptions`: a `mode`
//! select (its permission modes) and a `model` select, among others. The
//! daemon stores the catalog per chat, the values the chat runs with, and
//! answers in the Go API's shapes: `ConversationTurnSettingsPayload`
//! (`approvalMode`, `planMode`, `model`) and `ConversationModelsResponse`,
//! plus a Rust-only `permissionModes` list for the picker.
//!
//! Go's approval modes map onto Claude Code's mode ids: `default` →
//! `default`, `accept-edits` → `acceptEdits`, `auto` → `auto`,
//! `bypass-permissions` → `bypassPermissions`, and `planMode` → `plan`.
//! Claude Code's `dontAsk` has no Go name and is not offered.

use ao_acp::{ConfigOption, parse_config_options};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::envelope::ApiError;

/// Claude Code's `mode` value for Go's (`approvalMode`, `planMode`).
pub fn mode_for(approval: &str, plan: bool) -> Option<&'static str> {
    if plan {
        return Some("plan");
    }
    match approval {
        "default" => Some("default"),
        "accept-edits" => Some("acceptEdits"),
        "auto" => Some("auto"),
        "bypass-permissions" => Some("bypassPermissions"),
        _ => None,
    }
}

/// Go's (`approvalMode`, `planMode`) for one of Claude Code's mode ids.
pub fn go_mode(mode: &str) -> Option<(&'static str, bool)> {
    match mode {
        "default" => Some(("default", false)),
        "acceptEdits" => Some(("accept-edits", false)),
        "auto" => Some(("auto", false)),
        "bypassPermissions" => Some(("bypass-permissions", false)),
        "plan" => Some(("default", true)),
        _ => None,
    }
}

/// Permission modes offered before an agent has reported its own list
/// (Claude Code's, without the ones that depend on the model or account).
const FALLBACK_MODES: &[(&str, &str, &str)] = &[
    ("default", "Manual", "Asks before edits and commands"),
    (
        "acceptEdits",
        "Accept Edits",
        "File edits apply without asking",
    ),
    ("plan", "Plan Mode", "Plans without making changes"),
    (
        "bypassPermissions",
        "Bypass Permissions",
        "Never asks before acting",
    ),
];

/// The catalog as stored (empty when none was reported).
pub fn parse_stored(json: &str) -> Vec<ConfigOption> {
    if json.is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Value>(json)
        .map(|v| parse_config_options(&json!({ "configOptions": v })))
        .unwrap_or_default()
}

/// The catalog to store.
pub fn to_stored(catalog: &[ConfigOption]) -> String {
    Value::Array(catalog.iter().map(ConfigOption::to_wire).collect()).to_string()
}

/// The catalog's option for `kind` (`mode` or `model`): by category, else by id.
pub fn find<'a>(catalog: &'a [ConfigOption], kind: &str) -> Option<&'a ConfigOption> {
    catalog
        .iter()
        .find(|o| o.category.as_deref() == Some(kind))
        .or_else(|| catalog.iter().find(|o| o.id == kind))
}

/// The current value of the catalog's `kind` option, if it has one.
pub fn current<'a>(catalog: &'a [ConfigOption], kind: &str) -> Option<&'a str> {
    find(catalog, kind).and_then(ConfigOption::current)
}

/// Records that `kind` is now `value` (an agent that accepted a change
/// without answering a catalog, or reported only its new mode).
pub fn set_current(catalog: &mut [ConfigOption], kind: &str, value: &str) {
    let id = match find(catalog, kind) {
        Some(o) => o.id.clone(),
        None => return,
    };
    if let Some(ao_acp::ConfigValue::Select { current, .. }) = catalog
        .iter_mut()
        .find(|o| o.id == id)
        .map(|o| &mut o.value)
    {
        *current = value.to_string();
    }
}

/// Whether the catalog offers `value` for `kind`. Without such an option
/// (no catalog yet) anything is accepted, to be checked when the agent starts.
pub fn offers(catalog: &[ConfigOption], kind: &str, value: &str) -> bool {
    find(catalog, kind).is_none_or(|o| o.choices().iter().any(|c| c.value == value))
}

/// `ConversationTurnSettingsPayload` for the chat's model and mode.
pub fn selected_view(model: &str, mode: &str) -> Value {
    let mut v = json!({});
    if !model.is_empty() {
        v["model"] = json!(model);
    }
    if let Some((approval, plan)) = go_mode(mode) {
        v["approvalMode"] = json!(approval);
        if plan {
            v["planMode"] = json!(true);
        }
    }
    v
}

/// `ConversationModelsResponse` (plus `permissionModes`) for a catalog.
pub fn models_view(catalog: &[ConfigOption], model: &str, mode: &str) -> Value {
    let models: Vec<Value> = find(catalog, "model")
        .map(|o| {
            o.choices()
                .iter()
                .map(|c| {
                    let mut m = json!({
                        "id": c.value,
                        "displayName": c.name,
                        "default": c.value == "default",
                    });
                    if let Some(d) = &c.description {
                        m["description"] = json!(d);
                    }
                    m
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "models": models,
        "selected": selected_view(model, mode),
        "permissionModes": permission_modes(catalog),
    })
}

/// The permission picker's choices, in Go terms, as the agent names them.
fn permission_modes(catalog: &[ConfigOption]) -> Vec<Value> {
    let entry = |id: &str, name: &str, description: Option<&str>| {
        go_mode(id).map(|(approval, plan)| {
            let mut v = json!({ "approvalMode": approval, "planMode": plan, "name": name });
            if let Some(d) = description {
                v["description"] = json!(d);
            }
            v
        })
    };
    match find(catalog, "mode") {
        Some(option) => option
            .choices()
            .iter()
            .filter_map(|c| entry(&c.value, &c.name, c.description.as_deref()))
            .collect(),
        None => FALLBACK_MODES
            .iter()
            .filter_map(|(id, name, description)| entry(id, name, Some(description)))
            .collect(),
    }
}

/// `PATCH .../conversation/settings`: the parts this port uses.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsInput {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub approval_mode: Option<String>,
    #[serde(default)]
    pub plan_mode: Option<bool>,
}

/// What to change: the model and the agent's mode id (`None`: unchanged).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    pub model: Option<String>,
    pub mode: Option<String>,
}

impl Change {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.mode.is_none()
    }
}

fn invalid_approval(mode: &str) -> ApiError {
    ApiError::bad_request(
        "INVALID_APPROVAL_MODE",
        format!(
            "Unknown approval mode {mode:?}: use default, accept-edits, auto or bypass-permissions."
        ),
    )
}

/// Resolves Go's fields against the chat's current mode and catalog.
/// In Claude Code plan mode is one of the permission modes, not a switch on
/// top of one, so naming an approval mode leaves plan mode unless
/// `planMode: true` is sent with it (plan wins). Turning plan mode off
/// without naming an approval mode returns to `default`, as leaving plan
/// mode does in Claude Code.
pub fn resolve(
    input: &SettingsInput,
    current_mode: &str,
    catalog: &[ConfigOption],
) -> Result<Change, ApiError> {
    let model = input
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string);
    if let Some(model) = &model
        && !offers(catalog, "model", model)
    {
        return Err(ApiError::bad_request(
            "MODEL_NOT_OFFERED",
            format!("This agent does not offer the model {model:?}."),
        ));
    }
    let approval = input.approval_mode.as_deref().filter(|m| !m.is_empty());
    let mode = match (approval, input.plan_mode) {
        (None, None) => None,
        (approval, plan) => {
            // Only reached with an approval mode or a plan switch named.
            let plan = plan.unwrap_or(false);
            let approval = match approval {
                Some(a) => a,
                None if plan => "default",
                None => match go_mode(current_mode) {
                    Some((a, false)) => a,
                    _ => "default",
                },
            };
            let mode = mode_for(approval, plan).ok_or_else(|| invalid_approval(approval))?;
            if !offers(catalog, "mode", mode) {
                return Err(ApiError::bad_request(
                    "PERMISSION_MODE_NOT_OFFERED",
                    format!(
                        "This agent does not offer the permission mode {approval:?} right now."
                    ),
                ));
            }
            Some(mode.to_string())
        }
    };
    Ok(Change { model, mode })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Vec<ConfigOption> {
        parse_config_options(&json!({ "configOptions": [
            { "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default",
              "options": [
                { "value": "default", "name": "Manual" },
                { "value": "acceptEdits", "name": "Accept Edits", "description": "Edits apply" },
                { "value": "plan", "name": "Plan Mode" },
                { "value": "dontAsk", "name": "Don't Ask" }
              ] },
            { "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "default",
              "options": [{ "value": "default", "name": "Default (recommended)" }, { "value": "opus", "name": "Opus" }] }
        ] }))
    }

    fn input(model: Option<&str>, approval: Option<&str>, plan: Option<bool>) -> SettingsInput {
        SettingsInput {
            model: model.map(str::to_string),
            approval_mode: approval.map(str::to_string),
            plan_mode: plan,
        }
    }

    #[test]
    fn go_modes_map_both_ways() {
        for mode in [
            "default",
            "acceptEdits",
            "auto",
            "bypassPermissions",
            "plan",
        ] {
            let (approval, plan) = go_mode(mode).unwrap();
            assert_eq!(mode_for(approval, plan), Some(mode));
        }
        assert_eq!(go_mode("dontAsk"), None);
        assert_eq!(mode_for("sometimes", false), None);
    }

    #[test]
    fn resolving_changes() {
        let c = catalog();
        assert_eq!(
            resolve(&input(None, None, None), "default", &c).unwrap(),
            Change::default()
        );
        let change = resolve(
            &input(Some("opus"), Some("accept-edits"), None),
            "default",
            &c,
        )
        .unwrap();
        assert_eq!(change.model.as_deref(), Some("opus"));
        assert_eq!(change.mode.as_deref(), Some("acceptEdits"));
        // Plan on wins over the approval mode; plan off returns to default.
        assert_eq!(
            resolve(&input(None, None, Some(true)), "acceptEdits", &c)
                .unwrap()
                .mode
                .as_deref(),
            Some("plan")
        );
        assert_eq!(
            resolve(&input(None, None, Some(false)), "plan", &c)
                .unwrap()
                .mode
                .as_deref(),
            Some("default")
        );
        assert_eq!(
            resolve(&input(None, None, Some(false)), "acceptEdits", &c)
                .unwrap()
                .mode
                .as_deref(),
            Some("acceptEdits")
        );
        // An approval mode named while planning leaves plan mode, unless plan is kept on.
        assert_eq!(
            resolve(&input(None, Some("accept-edits"), None), "plan", &c)
                .unwrap()
                .mode
                .as_deref(),
            Some("acceptEdits")
        );
        assert_eq!(
            resolve(&input(None, Some("accept-edits"), Some(true)), "plan", &c)
                .unwrap()
                .mode
                .as_deref(),
            Some("plan")
        );
        // Errors: unknown names, and values this agent does not offer.
        assert_eq!(
            resolve(&input(None, Some("sometimes"), None), "default", &c)
                .unwrap_err()
                .code,
            "INVALID_APPROVAL_MODE"
        );
        assert_eq!(
            resolve(&input(Some("gpt"), None, None), "default", &c)
                .unwrap_err()
                .code,
            "MODEL_NOT_OFFERED"
        );
        assert_eq!(
            resolve(
                &input(None, Some("bypass-permissions"), None),
                "default",
                &c
            )
            .unwrap_err()
            .code,
            "PERMISSION_MODE_NOT_OFFERED"
        );
        // Without a catalog, anything known is accepted (checked when the agent starts).
        assert_eq!(
            resolve(&input(Some("gpt"), Some("auto"), None), "", &[])
                .unwrap()
                .mode
                .as_deref(),
            Some("auto")
        );
    }

    #[test]
    fn views() {
        let c = catalog();
        let v = models_view(&c, "opus", "plan");
        assert_eq!(
            v["models"][0],
            json!({ "id": "default", "displayName": "Default (recommended)", "default": true })
        );
        assert_eq!(v["models"][1]["id"], "opus");
        assert_eq!(
            v["selected"],
            json!({ "model": "opus", "approvalMode": "default", "planMode": true })
        );
        let modes = v["permissionModes"].as_array().unwrap();
        assert_eq!(modes.len(), 3, "dontAsk has no Go name: {modes:?}");
        assert_eq!(
            modes[1],
            json!({ "approvalMode": "accept-edits", "planMode": false, "name": "Accept Edits", "description": "Edits apply" })
        );
        assert_eq!(modes[2]["planMode"], true);

        let empty = models_view(&[], "", "");
        assert_eq!(empty["models"], json!([]));
        assert_eq!(empty["selected"], json!({}));
        assert_eq!(
            empty["permissionModes"].as_array().unwrap().len(),
            FALLBACK_MODES.len()
        );
        assert_eq!(parse_stored(&to_stored(&c)), c);
        assert!(parse_stored("").is_empty());
        assert!(parse_stored("not json").is_empty());
    }
}
