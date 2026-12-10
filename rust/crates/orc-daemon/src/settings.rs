//! A chat's model and permission mode, and the agent's settings catalog.
//!
//! Agents over ACP advertise their settings as `configOptions`: usually a
//! `mode` select and a `model` select, among others. The daemon stores the
//! catalog per chat, the values the chat runs with, and answers in the Go
//! API's shapes: `ConversationTurnSettingsPayload` (`approvalMode`,
//! `planMode`, `model`) and `ConversationModelsResponse`, plus a Rust-only
//! `permissionModes` list for the picker.
//!
//! Go's approval modes map onto each agent's modes ([`modes`]). Where the
//! agent's `mode` select *is* its permission modes, the chat stores the
//! agent's ids:
//!
//! - Claude Code: `default`, `acceptEdits`, `auto`, `bypassPermissions`,
//!   and `plan` for plan mode. Its `dontAsk` has no Go name and is not offered.
//! - OpenCode: the agents the launch adds (`orc-default`, `orc-accept-edits`,
//!   `orc-auto`, `orc-bypass`, see `agent`) and its own `plan` agent. Its other
//!   agents (`build`, the user's) are not offered.
//!
//! Where it is not, the chat stores Go's names (`default`, `accept-edits`,
//! `auto`, `bypass-permissions`, and `plan`) and the daemon enforces them: by
//! how it launches the agent ([`Launch`], so changing between those restarts
//! it), by answering its permission requests ([`Answers`]), and by the agent
//! mode a chat mode selects:
//!
//! - Cursor: `--auto-review` for auto, `--force` for bypass; accept-edits is
//!   the daemon allowing edits. Its `mode` select (`agent`, `plan`, `ask`) is
//!   `plan` in plan mode and `agent` otherwise; `ask` is not offered.
//! - Grok: auto is `_meta.autoMode` on the session, bypass `--always-approve`.
//!   It has no accept-edits and no plan mode.

use orc_acp::{ConfigOption, parse_config_options};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent::Harness;
use crate::envelope::ApiError;

/// What a mode needs from the agent's launch. Chat modes that differ in this
/// cannot be switched on a running agent: it is restarted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    Plain,
    Auto,
    Bypass,
}

/// Which permission requests the daemon answers itself in a mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answers {
    /// None: the user decides.
    Ask,
    /// File edits (`edit`, `delete`, `move`), allowed once.
    Edits,
    /// Everything, allowed once.
    All,
    /// Everything, allowed always where offered (else once).
    AllAlways,
}

/// One of a chat's permission modes in Go terms.
struct Mode {
    /// What the chat stores.
    id: &'static str,
    approval: &'static str,
    plan: bool,
    name: &'static str,
    description: &'static str,
    /// Offered before the agent has reported its own list.
    fallback: bool,
    /// The agent's `mode` value it selects, where that differs from `id`.
    agent: Option<&'static str>,
    launch: Launch,
    answers: Answers,
}

const fn mode(
    id: &'static str,
    approval: &'static str,
    name: &'static str,
    description: &'static str,
) -> Mode {
    Mode {
        id,
        approval,
        plan: false,
        name,
        description,
        fallback: true,
        agent: None,
        launch: Launch::Plain,
        answers: Answers::Ask,
    }
}

impl Mode {
    const fn plan(mut self) -> Self {
        self.plan = true;
        self
    }
    const fn not_before_reported(mut self) -> Self {
        self.fallback = false;
        self
    }
    const fn agent(mut self, agent: &'static str) -> Self {
        self.agent = Some(agent);
        self
    }
    const fn launch(mut self, launch: Launch) -> Self {
        self.launch = launch;
        self
    }
    const fn answers(mut self, answers: Answers) -> Self {
        self.answers = answers;
        self
    }
}

const MANUAL: &str = "Asks before edits and commands";
const EDITS: &str = "File edits apply without asking";
const PLANS: &str = "Plans without making changes";
const NEVER_ASKS: &str = "Never asks before acting";

const CLAUDE_MODES: &[Mode] = &[
    mode("default", "default", "Manual", MANUAL),
    mode("acceptEdits", "accept-edits", "Accept Edits", EDITS),
    // Depends on the model and account: only once Claude Code offers it.
    mode(
        "auto",
        "auto",
        "Auto",
        "Approves what a classifier judges safe",
    )
    .not_before_reported(),
    mode("plan", "default", "Plan Mode", PLANS).plan(),
    mode(
        "bypassPermissions",
        "bypass-permissions",
        "Bypass Permissions",
        NEVER_ASKS,
    ),
];

const OPENCODE_MODES: &[Mode] = &[
    mode("orc-default", "default", "Manual", MANUAL),
    mode("orc-accept-edits", "accept-edits", "Accept Edits", EDITS).answers(Answers::Edits),
    mode(
        "orc-auto",
        "auto",
        "Auto",
        "Approves whatever is not denied",
    )
    .answers(Answers::All),
    mode("plan", "default", "Plan Mode", PLANS).plan(),
    mode(
        "orc-bypass",
        "bypass-permissions",
        "Bypass Permissions",
        NEVER_ASKS,
    ),
];

const CURSOR_MODES: &[Mode] = &[
    mode("default", "default", "Manual", MANUAL).agent("agent"),
    mode("accept-edits", "accept-edits", "Accept Edits", EDITS)
        .agent("agent")
        .answers(Answers::Edits),
    mode("auto", "auto", "Auto", "Cursor reviews what to approve")
        .agent("agent")
        .launch(Launch::Auto),
    mode("plan", "default", "Plan Mode", PLANS)
        .plan()
        .agent("plan"),
    mode(
        "bypass-permissions",
        "bypass-permissions",
        "Bypass Permissions",
        NEVER_ASKS,
    )
    .agent("agent")
    .launch(Launch::Bypass)
    .answers(Answers::AllAlways),
];

const GROK_MODES: &[Mode] = &[
    mode("default", "default", "Manual", MANUAL),
    mode(
        "auto",
        "auto",
        "Auto",
        "Grok reviews commands before running them",
    )
    .launch(Launch::Auto),
    mode(
        "bypass-permissions",
        "bypass-permissions",
        "Bypass Permissions",
        NEVER_ASKS,
    )
    .launch(Launch::Bypass),
];

/// The modes `harness` offers, in Go terms.
fn modes(harness: Harness) -> &'static [Mode] {
    match harness {
        Harness::ClaudeCode => CLAUDE_MODES,
        Harness::OpenCode => OPENCODE_MODES,
        Harness::Cursor => CURSOR_MODES,
        Harness::Grok => GROK_MODES,
    }
}

fn entry(harness: Harness, mode: &str) -> Option<&'static Mode> {
    modes(harness).iter().find(|m| m.id == mode)
}

/// Whether the chat's modes are the daemon's (Go's names) rather than the
/// agent's own `mode` values.
fn owns_modes(harness: Harness) -> bool {
    matches!(harness, Harness::Cursor | Harness::Grok)
}

/// Whether the picker shows our names rather than the agent's (OpenCode
/// names its modes after the agents, `orc-default` and so on).
fn names_modes(harness: Harness) -> bool {
    harness != Harness::ClaudeCode
}

/// The chat's `mode` for Go's (`approvalMode`, `planMode`), `None` when
/// the agent has no such mode.
pub fn mode_for(harness: Harness, approval: &str, plan: bool) -> Option<&'static str> {
    if plan {
        return modes(harness).iter().find(|m| m.plan).map(|m| m.id);
    }
    modes(harness)
        .iter()
        .find(|m| !m.plan && m.approval == approval)
        .map(|m| m.id)
}

/// Go's (`approvalMode`, `planMode`) for one of the chat's modes.
pub fn go_mode(harness: Harness, mode: &str) -> Option<(&'static str, bool)> {
    entry(harness, mode).map(|m| (m.approval, m.plan))
}

/// How the agent is launched in `mode` (an unknown mode as manual).
pub fn launch(harness: Harness, mode: &str) -> Launch {
    entry(harness, mode).map_or(Launch::Plain, |m| m.launch)
}

/// Which requests the daemon answers itself in `mode`.
pub fn answers(harness: Harness, mode: &str) -> Answers {
    entry(harness, mode).map_or(Answers::Ask, |m| m.answers)
}

/// The agent's `mode` value the chat's `mode` selects, if any.
pub fn agent_mode(harness: Harness, mode: &str) -> Option<&str> {
    if owns_modes(harness) {
        entry(harness, mode).and_then(|m| m.agent)
    } else {
        Some(mode)
    }
}

/// Whether `catalog` lets the chat use `mode`: it is one of the harness's
/// modes, and the agent offers the `mode` value it selects (anything is
/// accepted before the agent has reported, to be checked when it starts).
pub fn offers_mode(harness: Harness, catalog: &[ConfigOption], mode: &str) -> bool {
    if !owns_modes(harness) {
        return offers(catalog, "mode", mode);
    }
    entry(harness, mode).is_some_and(|m| m.agent.is_none_or(|a| offers(catalog, "mode", a)))
}

/// The chat's mode now that the agent's own `mode` value is `agent` (`chat`
/// is the mode it had). `None`: nothing to record.
///
/// For an agent whose modes are the chat's, that value. Otherwise the chat
/// keeps its mode while the agent is in the mode it selects; when the agent
/// moves on its own (Cursor leaving plan mode) the chat follows to the first
/// mode that selects the new one.
pub fn chat_mode(harness: Harness, chat: &str, agent: Option<&str>) -> Option<String> {
    if !owns_modes(harness) {
        return agent.map(str::to_string);
    }
    let chat = if entry(harness, chat).is_some() {
        chat
    } else {
        modes(harness)[0].id
    };
    let Some(agent) = agent else {
        return Some(chat.to_string());
    };
    match entry(harness, chat).and_then(|m| m.agent) {
        None => Some(chat.to_string()),
        Some(a) if a == agent => Some(chat.to_string()),
        Some(_) => Some(
            modes(harness)
                .iter()
                .find(|m| m.agent == Some(agent))
                .map_or(chat, |m| m.id)
                .to_string(),
        ),
    }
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
    if let Some(orc_acp::ConfigValue::Select { current, .. }) = catalog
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
    if owns_modes(harness) {
        return modes(harness)
            .iter()
            .filter(|m| offers_mode(harness, catalog, m.id))
            .map(ours)
            .collect();
    }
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
            if !matches!(
                approval,
                "default" | "accept-edits" | "auto" | "bypass-permissions"
            ) {
                return Err(invalid_approval(approval));
            }
            let what = if plan {
                "plan mode".to_string()
            } else {
                format!("the permission mode {approval:?}")
            };
            match mode_for(harness, approval, plan) {
                Some(mode) if offers_mode(harness, catalog, mode) => Some(mode.to_string()),
                _ => {
                    return Err(ApiError::bad_request(
                        "PERMISSION_MODE_NOT_OFFERED",
                        format!("This agent does not offer {what} right now."),
                    ));
                }
            }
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
            { "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "orc-default",
              "options": [
                { "value": "build", "name": "build" },
                { "value": "plan", "name": "plan" },
                { "value": "orc-default", "name": "orc-default" },
                { "value": "orc-accept-edits", "name": "orc-accept-edits" },
                { "value": "orc-auto", "name": "orc-auto" },
                { "value": "orc-bypass", "name": "orc-bypass" }
              ] },
            { "id": "model", "name": "Model", "category": "model", "type": "select",
              "currentValue": "anthropic/claude-sonnet",
              "options": [{ "value": "anthropic/claude-sonnet", "name": "Anthropic/Claude Sonnet" }] }
        ] }))
    }

    #[test]
    fn opencode_modes() {
        for mode in [
            "orc-default",
            "orc-accept-edits",
            "orc-auto",
            "orc-bypass",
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
                "orc-default",
                &c
            )
            .unwrap()
            .mode
            .as_deref(),
            Some("orc-bypass")
        );
        assert_eq!(
            resolve(O, &input(None, None, Some(false)), "plan", &c)
                .unwrap()
                .mode
                .as_deref(),
            Some("orc-default")
        );

        // The picker uses our names and order, without `build`.
        let v = models_view(O, &c, "", "orc-accept-edits");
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

    /// Cursor's `mode` select: agent modes, not permission modes.
    fn cursor_catalog(current: &str) -> Vec<ConfigOption> {
        parse_config_options(&json!({ "configOptions": [
            { "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": current,
              "options": [
                { "value": "agent", "name": "Agent" },
                { "value": "plan", "name": "Plan" },
                { "value": "ask", "name": "Ask" }
              ] },
            { "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "default[]",
              "options": [{ "value": "default[]", "name": "Auto" }] }
        ] }))
    }

    #[test]
    fn cursor_modes_are_ours() {
        let h = Harness::Cursor;
        let c = cursor_catalog("agent");
        let names: Vec<_> = models_view(h, &c, "", "auto")["permissionModes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap().to_string())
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
        assert_eq!(
            resolve(
                h,
                &input(None, Some("bypass-permissions"), None),
                "default",
                &c
            )
            .unwrap()
            .mode
            .as_deref(),
            Some("bypass-permissions")
        );
        assert_eq!(launch(h, "bypass-permissions"), Launch::Bypass);
        assert_eq!(launch(h, "auto"), Launch::Auto);
        assert_eq!(launch(h, "plan"), Launch::Plain);
        assert_eq!(answers(h, "accept-edits"), Answers::Edits);
        assert_eq!(answers(h, "bypass-permissions"), Answers::AllAlways);
        assert_eq!(agent_mode(h, "plan"), Some("plan"));
        assert_eq!(agent_mode(h, "auto"), Some("agent"));

        // The chat keeps its mode while Cursor is in the agent mode it
        // selects, and follows Cursor leaving plan mode on its own.
        assert_eq!(chat_mode(h, "auto", Some("agent")).as_deref(), Some("auto"));
        assert_eq!(
            chat_mode(h, "plan", Some("agent")).as_deref(),
            Some("default")
        );
        assert_eq!(chat_mode(h, "auto", Some("plan")).as_deref(), Some("plan"));
        assert_eq!(chat_mode(h, "auto", Some("ask")).as_deref(), Some("auto"));
        assert_eq!(chat_mode(h, "", None).as_deref(), Some("default"));
        // Claude Code's modes are its own.
        assert_eq!(
            chat_mode(C, "acceptEdits", Some("plan")).as_deref(),
            Some("plan")
        );
        assert_eq!(chat_mode(C, "plan", None), None);
    }

    #[test]
    fn grok_has_launch_modes_only() {
        let h = Harness::Grok;
        let c = parse_config_options(&json!({ "configOptions": [
            { "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "grok-4.7",
              "options": [{ "value": "grok-4.7", "name": "Grok 4.7" }] }
        ] }));
        let v = models_view(h, &c, "grok-4.7", "auto");
        assert_eq!(v["permissionModes"].as_array().unwrap().len(), 3);
        assert_eq!(
            v["selected"],
            json!({ "model": "grok-4.7", "approvalMode": "auto" })
        );
        for (approval, plan) in [(Some("accept-edits"), None), (None, Some(true))] {
            assert_eq!(
                resolve(h, &input(None, approval, plan), "default", &c)
                    .unwrap_err()
                    .code,
                "PERMISSION_MODE_NOT_OFFERED"
            );
        }
        assert_eq!(
            resolve(h, &input(None, Some("sometimes"), None), "default", &c)
                .unwrap_err()
                .code,
            "INVALID_APPROVAL_MODE"
        );
        assert_eq!(agent_mode(h, "bypass-permissions"), None);
        assert_eq!(launch(h, "auto"), Launch::Auto);
        assert_eq!(answers(h, "bypass-permissions"), Answers::Ask);
    }
}
