//! A chat's model and permission mode, and the agent's settings catalog.
//!
//! Agents over ACP advertise their settings as `configOptions`: a `mode`
//! select (their permission modes) and a `model` select, among others. The
//! daemon stores the catalog per chat, the values the chat runs with, and
//! answers in the Go API's shapes: `ConversationTurnSettingsPayload`
//! (`approvalMode`, `planMode`, `model`) and `ConversationModelsResponse`,
//! plus a Rust-only `permissionModes` list for the picker.
//!
//! Go's approval modes map onto each agent's mode ids ([`MODES`]):
//!
//! - Claude Code: `default`, `acceptEdits`, `auto`, `bypassPermissions`,
//!   and `plan` for plan mode. Its `dontAsk` has no Go name and is not offered.
//! - OpenCode: the agents the launch adds (`ao-default`, `ao-accept-edits`,
//!   `ao-auto`, `ao-bypass`, see `agent`) and its own `plan` agent. Its other
//!   agents (`build`, the user's) are not offered.

use ao_acp::{ConfigOption, parse_config_options};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent::Harness;
use crate::envelope::ApiError;

/// One of an agent's permission modes in Go terms.
struct Mode {
    id: &'static str,
    approval: &'static str,
    plan: bool,
    name: &'static str,
    description: &'static str,
    /// Offered before the agent has reported its own list.
    fallback: bool,
}

const fn mode(
    id: &'static str,
    approval: &'static str,
    plan: bool,
    name: &'static str,
    description: &'static str,
    fallback: bool,
) -> Mode {
    Mode {
        id,
        approval,
        plan,
        name,
        description,
        fallback,
    }
}

const CLAUDE_MODES: &[Mode] = &[
    mode(
        "default",
        "default",
        false,
        "Manual",
        "Asks before edits and commands",
        true,
    ),
    mode(
        "acceptEdits",
        "accept-edits",
        false,
        "Accept Edits",
        "File edits apply without asking",
        true,
    ),
    // Depends on the model and account: only once Claude Code offers it.
    mode(
        "auto",
        "auto",
        false,
        "Auto",
        "Approves what a classifier judges safe",
        false,
    ),
    mode(
        "plan",
        "default",
        true,
        "Plan Mode",
        "Plans without making changes",
        true,
    ),
    mode(
        "bypassPermissions",
        "bypass-permissions",
        false,
        "Bypass Permissions",
        "Never asks before acting",
        true,
    ),
];

const OPENCODE_MODES: &[Mode] = &[
    mode(
        "ao-default",
        "default",
        false,
        "Manual",
        "Asks before edits and commands",
        true,
    ),
    mode(
        "ao-accept-edits",
        "accept-edits",
        false,
        "Accept Edits",
        "File edits apply without asking",
        true,
    ),
    mode(
        "ao-auto",
        "auto",
        false,
        "Auto",
        "Approves whatever is not denied",
        true,
    ),
    mode(
        "plan",
        "default",
        true,
        "Plan Mode",
        "Plans without making changes",
        true,
    ),
    mode(
        "ao-bypass",
        "bypass-permissions",
        false,
        "Bypass Permissions",
        "Never asks before acting",
        true,
    ),
];

/// The modes `harness` offers, in Go terms.
fn modes(harness: Harness) -> &'static [Mode] {
    match harness {
        Harness::ClaudeCode => CLAUDE_MODES,
        Harness::OpenCode => OPENCODE_MODES,
    }
}

/// Whether the picker shows our names rather than the agent's (OpenCode
/// names its modes after the agents, `ao-default` and so on).
fn names_modes(harness: Harness) -> bool {
    harness == Harness::OpenCode
}

/// The agent's `mode` value for Go's (`approvalMode`, `planMode`).
pub fn mode_for(harness: Harness, approval: &str, plan: bool) -> Option<&'static str> {
    if plan {
        return modes(harness).iter().find(|m| m.plan).map(|m| m.id);
    }
    if !matches!(
        approval,
        "default" | "accept-edits" | "auto" | "bypass-permissions"
    ) {
        return None;
    }
    modes(harness)
        .iter()
        .find(|m| !m.plan && m.approval == approval)
        .map(|m| m.id)
}

/// Go's (`approvalMode`, `planMode`) for one of the agent's mode ids.
pub fn go_mode(harness: Harness, mode: &str) -> Option<(&'static str, bool)> {
    modes(harness)
        .iter()
        .find(|m| m.id == mode)
        .map(|m| (m.approval, m.plan))
}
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
pub fn selected_view(harness: Harness, model: &str, mode: &str) -> Value {
    let mut v = json!({});
    if !model.is_empty() {
        v["model"] = json!(model);
    }
    if let Some((approval, plan)) = go_mode(harness, mode) {
        v["approvalMode"] = json!(approval);
        if plan {
            v["planMode"] = json!(true);
        }
    }
    v
}

/// `ConversationModelsResponse` (plus `permissionModes`) for a catalog.
pub fn models_view(harness: Harness, catalog: &[ConfigOption], model: &str, mode: &str) -> Value {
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
        "selected": selected_view(harness, model, mode),
        "permissionModes": permission_modes(harness, catalog),
    })
}

/// The permission picker's choices, in Go terms: as the agent names and
/// orders them, or (for an agent whose names are ids) as we do.
fn permission_modes(harness: Harness, catalog: &[ConfigOption]) -> Vec<Value> {
    let entry = |m: &Mode, name: &str, description: Option<&str>| {
        let mut v = json!({ "approvalMode": m.approval, "planMode": m.plan, "name": name });
        if let Some(d) = description {
            v["description"] = json!(d);
        }
        v
    };
    let ours = |m: &Mode| entry(m, m.name, Some(m.description));
    match find(catalog, "mode") {
        Some(option) if names_modes(harness) => {
            let offered = option.choices();
            modes(harness)
                .iter()
                .filter(|m| offered.iter().any(|c| c.value == m.id))
                .map(ours)
                .collect()
        }
        Some(option) => option
            .choices()
            .iter()
            .filter_map(|c| {
                let m = modes(harness).iter().find(|m| m.id == c.value)?;
                Some(entry(m, &c.name, c.description.as_deref()))
            })
            .collect(),
        None => modes(harness)
            .iter()
            .filter(|m| m.fallback)
            .map(ours)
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
/// In Claude Code and OpenCode plan mode is one of the permission modes, not
/// a switch on top of one, so naming an approval mode leaves plan mode unless
/// `planMode: true` is sent with it (plan wins). Turning plan mode off
/// without naming an approval mode returns to `default`, as leaving plan
/// mode does in Claude Code.
pub fn resolve(
    harness: Harness,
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
                None => match go_mode(harness, current_mode) {
                    Some((a, false)) => a,
                    _ => "default",
                },
            };
            let mode =
                mode_for(harness, approval, plan).ok_or_else(|| invalid_approval(approval))?;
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

    const C: Harness = Harness::ClaudeCode;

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
            let (approval, plan) = go_mode(C, mode).unwrap();
            assert_eq!(mode_for(C, approval, plan), Some(mode));
        }
        assert_eq!(go_mode(C, "dontAsk"), None);
        assert_eq!(mode_for(C, "sometimes", false), None);
    }

    #[test]
    fn resolving_changes() {
        let c = catalog();
        assert_eq!(
            resolve(C, &input(None, None, None), "default", &c).unwrap(),
            Change::default()
        );
        let change = resolve(
            C,
            &input(Some("opus"), Some("accept-edits"), None),
            "default",
            &c,
        )
        .unwrap();
        assert_eq!(change.model.as_deref(), Some("opus"));
        assert_eq!(change.mode.as_deref(), Some("acceptEdits"));
        // Plan on wins over the approval mode; plan off returns to default.
        assert_eq!(
            resolve(C, &input(None, None, Some(true)), "acceptEdits", &c)
                .unwrap()
                .mode
                .as_deref(),
            Some("plan")
        );
        assert_eq!(
            resolve(C, &input(None, None, Some(false)), "plan", &c)
                .unwrap()
                .mode
                .as_deref(),
            Some("default")
        );
        assert_eq!(
            resolve(C, &input(None, None, Some(false)), "acceptEdits", &c)
                .unwrap()
                .mode
                .as_deref(),
            Some("acceptEdits")
        );
        // An approval mode named while planning leaves plan mode, unless plan is kept on.
        assert_eq!(
            resolve(C, &input(None, Some("accept-edits"), None), "plan", &c)
                .unwrap()
                .mode
                .as_deref(),
            Some("acceptEdits")
        );
        assert_eq!(
            resolve(
                C,
                &input(None, Some("accept-edits"), Some(true)),
                "plan",
                &c
            )
            .unwrap()
            .mode
            .as_deref(),
            Some("plan")
        );
        // Errors: unknown names, and values this agent does not offer.
        assert_eq!(
            resolve(C, &input(None, Some("sometimes"), None), "default", &c)
                .unwrap_err()
                .code,
            "INVALID_APPROVAL_MODE"
        );
        assert_eq!(
            resolve(C, &input(Some("gpt"), None, None), "default", &c)
                .unwrap_err()
                .code,
            "MODEL_NOT_OFFERED"
        );
        assert_eq!(
            resolve(
                C,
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
            resolve(C, &input(Some("gpt"), Some("auto"), None), "", &[])
                .unwrap()
                .mode
                .as_deref(),
            Some("auto")
        );
    }

    #[test]
    fn views() {
        let c = catalog();
        let v = models_view(C, &c, "opus", "plan");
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

        let empty = models_view(C, &[], "", "");
        assert_eq!(empty["models"], json!([]));
        assert_eq!(empty["selected"], json!({}));
        assert_eq!(empty["permissionModes"].as_array().unwrap().len(), 4);
        assert_eq!(parse_stored(&to_stored(&c)), c);
        assert!(parse_stored("").is_empty());
        assert!(parse_stored("not json").is_empty());
    }

    const O: Harness = Harness::OpenCode;

    /// OpenCode's `mode` select: its own agents plus the ones the launch adds.
    fn opencode_catalog() -> Vec<ConfigOption> {
        parse_config_options(&json!({ "configOptions": [
            { "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "ao-default",
              "options": [
                { "value": "build", "name": "build" },
                { "value": "plan", "name": "plan" },
                { "value": "ao-default", "name": "ao-default" },
                { "value": "ao-accept-edits", "name": "ao-accept-edits" },
                { "value": "ao-auto", "name": "ao-auto" },
                { "value": "ao-bypass", "name": "ao-bypass" }
              ] },
            { "id": "model", "name": "Model", "category": "model", "type": "select",
              "currentValue": "anthropic/claude-sonnet",
              "options": [{ "value": "anthropic/claude-sonnet", "name": "Anthropic/Claude Sonnet" }] }
        ] }))
    }

    #[test]
    fn opencode_modes() {
        for mode in [
            "ao-default",
            "ao-accept-edits",
            "ao-auto",
            "ao-bypass",
            "plan",
        ] {
            let (approval, plan) = go_mode(O, mode).unwrap();
            assert_eq!(mode_for(O, approval, plan), Some(mode));
        }
        assert_eq!(go_mode(O, "build"), None);
        assert_eq!(go_mode(O, "acceptEdits"), None);

        let c = opencode_catalog();
        assert_eq!(
            resolve(
                O,
                &input(None, Some("bypass-permissions"), None),
                "ao-default",
                &c
            )
            .unwrap()
            .mode
            .as_deref(),
            Some("ao-bypass")
        );
        assert_eq!(
            resolve(O, &input(None, None, Some(false)), "plan", &c)
                .unwrap()
                .mode
                .as_deref(),
            Some("ao-default")
        );

        // The picker uses our names and order, without `build`.
        let v = models_view(O, &c, "", "ao-accept-edits");
        let names: Vec<_> = v["permissionModes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "Manual",
                "Accept Edits",
                "Auto",
                "Plan Mode",
                "Bypass Permissions"
            ]
        );
        assert_eq!(v["selected"], json!({ "approvalMode": "accept-edits" }));
        // Before OpenCode has reported: all five, auto included.
        assert_eq!(
            models_view(O, &[], "", "")["permissionModes"]
                .as_array()
                .unwrap()
                .len(),
            5
        );
    }
}
