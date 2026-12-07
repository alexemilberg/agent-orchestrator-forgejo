//! The daemon's JSON shapes the app reads (the Go API's names), and the
//! request paths it calls. Unknown fields are ignored and missing optional
//! ones default, so the app keeps working against a newer daemon.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Error body in the Go daemon's envelope shape.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ApiError {
    #[serde(deserialize_with = "nullable")]
    pub error: String,
    #[serde(deserialize_with = "nullable")]
    pub code: String,
    #[serde(deserialize_with = "nullable")]
    pub message: String,
    pub details: Option<serde_json::Map<String, Value>>,
}

impl ApiError {
    pub fn new(error: &str, code: &str, message: impl Into<String>) -> Self {
        Self {
            error: error.into(),
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    /// A string from `details`, such as `suggestedFix` or `existingProjectId`.
    pub fn detail(&self, key: &str) -> Option<&str> {
        self.details.as_ref()?.get(key)?.as_str()
    }
}

/// An answer from the daemon: the parsed body, or its error.
pub type ApiResult = Result<Value, (u16, ApiError)>;

/// Reads JSON `null` as the type's default, as the TypeScript app did with `?? []`.
fn nullable<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Parses an answer's body into `T`, or turns a shape mismatch into an error.
pub fn parse<T: serde::de::DeserializeOwned>(res: ApiResult) -> Result<T, (u16, ApiError)> {
    let body = res?;
    serde_json::from_value(body).map_err(|err| {
        (
            200,
            ApiError::new(
                "bad_response",
                "UNEXPECTED_SHAPE",
                format!("The daemon sent an answer this app does not understand: {err}"),
            ),
        )
    })
}

/// One change from `GET /api/v1/events` (the Go daemon's `cdc.Event`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChangeEvent {
    #[serde(deserialize_with = "nullable")]
    pub seq: u64,
    #[serde(deserialize_with = "nullable")]
    pub project_id: String,
    pub session_id: Option<String>,
    #[serde(rename = "type")]
    #[serde(deserialize_with = "nullable")]
    pub kind: String,
}

/// `GET /api/v1/daemon`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DaemonDetails {
    #[serde(deserialize_with = "nullable")]
    pub data_dir: String,
}

/// `ProjectSummary` from `GET /api/v1/projects`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectSummary {
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub path: String,
    #[serde(deserialize_with = "nullable")]
    pub session_prefix: String,
    #[serde(deserialize_with = "nullable")]
    pub folder_missing: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProjectList {
    #[serde(default)]
    #[serde(deserialize_with = "nullable")]
    pub projects: Vec<ProjectSummary>,
}

/// `Project` from `GET /api/v1/projects/{id}` and `POST /api/v1/projects`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Project {
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub path: String,
    #[serde(deserialize_with = "nullable")]
    pub repo: String,
    #[serde(deserialize_with = "nullable")]
    pub default_branch: String,
    #[serde(deserialize_with = "nullable")]
    pub folder_missing: bool,
    #[serde(deserialize_with = "nullable")]
    pub agent: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProjectEnvelope {
    #[serde(default)]
    pub project: Project,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct WorkspaceBase {
    #[serde(rename = "ref")]
    #[serde(deserialize_with = "nullable")]
    pub reference: String,
    #[serde(deserialize_with = "nullable")]
    pub sha: String,
}

/// Rust-only. `state` is `preparing`, `ready`, `removed` or `kept`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Workspace {
    #[serde(deserialize_with = "nullable")]
    pub kind: String,
    pub path: Option<String>,
    pub base: Option<WorkspaceBase>,
    #[serde(deserialize_with = "nullable")]
    pub state: String,
    pub note: Option<String>,
}

/// `ControllersSessionView`, the fields the app reads.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionView {
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    #[serde(deserialize_with = "nullable")]
    pub project_id: String,
    #[serde(deserialize_with = "nullable")]
    pub display_name: String,
    /// `working`, `needs_input`, `idle`, `exited` or `terminated`.
    #[serde(deserialize_with = "nullable")]
    pub status: String,
    #[serde(deserialize_with = "nullable")]
    pub display_status: String,
    #[serde(deserialize_with = "nullable")]
    pub is_terminated: bool,
    pub provision_error: Option<String>,
    pub branch: Option<String>,
    pub workspace_path: Option<String>,
    pub workspace: Option<Workspace>,
    #[serde(deserialize_with = "nullable")]
    pub created_at: String,
}

impl SessionView {
    /// A chat's name, or a stand-in until it has one.
    pub fn title(&self) -> String {
        let name = self.display_name.trim();
        if !name.is_empty() {
            return name.to_owned();
        }
        let tail = self.id.rsplit('-').next().unwrap_or("");
        format!("Chat {tail}").trim().to_owned()
    }

    /// The chat's worktree folder, when it has one.
    pub fn folder(&self) -> Option<&str> {
        self.workspace_path
            .as_deref()
            .or_else(|| self.workspace.as_ref()?.path.as_deref())
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SessionList {
    #[serde(default)]
    #[serde(deserialize_with = "nullable")]
    pub sessions: Vec<SessionView>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SessionEnvelope {
    #[serde(default)]
    pub session: SessionView,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Turn {
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    /// `queued`, `running`, `completed`, `interrupted`, `failed` or `cancelled`.
    #[serde(deserialize_with = "nullable")]
    pub state: String,
    #[serde(deserialize_with = "nullable")]
    pub requested_at: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub error_message: Option<String>,
    pub failure_code: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub anchor_sequence: f64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Message {
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    #[serde(deserialize_with = "nullable")]
    pub sequence: f64,
    #[serde(deserialize_with = "nullable")]
    pub revision: u64,
    /// `user` or `assistant`.
    #[serde(deserialize_with = "nullable")]
    pub role: String,
    #[serde(deserialize_with = "nullable")]
    pub text: String,
    #[serde(deserialize_with = "nullable")]
    pub streaming: bool,
    pub turn_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ApprovalOption {
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    /// `allow_once`, `allow_always`, `reject_once` or `reject_always`.
    #[serde(deserialize_with = "nullable")]
    pub kind: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PlanEntry {
    #[serde(deserialize_with = "nullable")]
    pub content: String,
    #[serde(deserialize_with = "nullable")]
    pub status: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ActivityDetail {
    pub text: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub options: Vec<ApprovalOption>,
    pub decision: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub entries: Vec<PlanEntry>,
    #[serde(deserialize_with = "nullable")]
    pub locations: Vec<Value>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Activity {
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    #[serde(deserialize_with = "nullable")]
    pub sequence: f64,
    #[serde(deserialize_with = "nullable")]
    pub revision: u64,
    /// `command`, `file_change`, `reasoning`, `plan`, `approval`, `mcp_tool`, `system`, ...
    #[serde(deserialize_with = "nullable")]
    pub activity_kind: String,
    /// `running`, `completed`, `failed`, `cancelled`, `pending` or `resolved`.
    #[serde(deserialize_with = "nullable")]
    pub status: String,
    #[serde(deserialize_with = "nullable")]
    pub summary: String,
    #[serde(deserialize_with = "nullable")]
    pub created_at: String,
    pub turn_id: Option<String>,
    pub request_id: Option<String>,
    pub detail: Option<ActivityDetail>,
}

impl Activity {
    pub fn options(&self) -> &[ApprovalOption] {
        self.detail.as_ref().map_or(&[], |d| &d.options)
    }

    /// The approval option that was chosen, if any.
    pub fn chosen(&self) -> Option<&ApprovalOption> {
        let decision = self.detail.as_ref()?.decision.as_deref()?;
        self.options().iter().find(|o| o.id == decision)
    }
}

/// `ConversationTurnSettingsPayload` (the parts this port uses).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase", default)]
pub struct TurnSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// `default`, `accept-edits`, `auto` or `bypass-permissions`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_mode: Option<bool>,
}

impl TurnSettings {
    /// `self` with every field `change` sets.
    pub fn merged(&self, change: &TurnSettings) -> TurnSettings {
        TurnSettings {
            model: change.model.clone().or_else(|| self.model.clone()),
            approval_mode: change
                .approval_mode
                .clone()
                .or_else(|| self.approval_mode.clone()),
            plan_mode: change.plan_mode.or(self.plan_mode),
        }
    }

    pub fn plan(&self) -> bool {
        self.plan_mode.unwrap_or(false)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Usage {
    #[serde(deserialize_with = "nullable")]
    pub context_used: f64,
    #[serde(deserialize_with = "nullable")]
    pub context_window: f64,
}

/// `ConversationSnapshotResponse`, the fields the app reads.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Conversation {
    /// `connecting`, `ready`, `busy`, `hibernated` or `stopped`.
    #[serde(deserialize_with = "nullable")]
    pub controller: String,
    #[serde(deserialize_with = "nullable")]
    pub turns: Vec<Turn>,
    #[serde(deserialize_with = "nullable")]
    pub messages: Vec<Message>,
    #[serde(deserialize_with = "nullable")]
    pub activities: Vec<Activity>,
    pub settings: Option<TurnSettings>,
    pub usage: Option<Usage>,
}

impl Conversation {
    pub fn pending_approval(&self) -> bool {
        self.activities
            .iter()
            .any(|a| a.activity_kind == "approval" && a.status == "pending")
    }

    pub fn running(&self) -> bool {
        self.turns.iter().any(|t| t.state == "running")
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatModel {
    #[serde(deserialize_with = "nullable")]
    pub id: String,
    #[serde(deserialize_with = "nullable")]
    pub display_name: String,
    pub description: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub default: bool,
}

/// One permission mode the agent offers, in the Go API's terms.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PermissionMode {
    #[serde(deserialize_with = "nullable")]
    pub approval_mode: String,
    #[serde(deserialize_with = "nullable")]
    pub plan_mode: bool,
    /// The agent's own name for it ("Manual", "Accept Edits", ...).
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    pub description: Option<String>,
}

/// `GET .../conversation/models` and `GET /api/v1/agents/{agent}/models`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Models {
    #[serde(deserialize_with = "nullable")]
    pub models: Vec<ChatModel>,
    #[serde(deserialize_with = "nullable")]
    pub permission_modes: Vec<PermissionMode>,
}

/// What a new chat starts with (the Go spawn request's names).
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StartSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_mode: Option<bool>,
}

/// Percent-encodes one path segment.
pub fn segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn project_path(id: &str) -> String {
    format!("/api/v1/projects/{}", segment(id))
}

pub fn session_path(id: &str) -> String {
    format!("/api/v1/sessions/{}", segment(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_path_segments() {
        assert_eq!(segment("app-1"), "app-1");
        assert_eq!(segment("a b/c"), "a%20b%2Fc");
        assert_eq!(project_path("x?y"), "/api/v1/projects/x%3Fy");
    }

    #[test]
    fn names_a_chat_until_it_has_a_name() {
        let mut s = SessionView {
            id: "app-12".into(),
            ..Default::default()
        };
        assert_eq!(s.title(), "Chat 12");
        s.display_name = "  Fix login ".into();
        assert_eq!(s.title(), "Fix login");
    }

    #[test]
    fn reads_snapshots_with_missing_fields() {
        let c: Conversation = serde_json::from_value(serde_json::json!({
            "controller": "busy",
            "turns": [{"id": "t", "state": "running", "anchorSequence": 2}],
            "activities": [{"id": "a", "activityKind": "approval", "status": "pending", "detail": {"options": [{"id": "ok", "name": "Allow", "kind": "allow_once"}]}}],
            "usage": null,
        }))
        .unwrap();
        assert!(c.running());
        assert!(c.pending_approval());
        assert_eq!(c.activities[0].options().len(), 1);
        assert!(c.usage.is_none());
    }

    #[test]
    fn reads_null_lists_and_strings_as_empty() {
        let c: Conversation = serde_json::from_value(serde_json::json!({
            "controller": "busy",
            "turns": null,
            "messages": [{"id": "m", "text": null, "turnId": null}],
            "activities": [{"id": "a", "summary": "Edit x", "detail": {"locations": null, "options": null, "entries": null}}],
        }))
        .unwrap();
        assert!(c.turns.is_empty());
        assert_eq!(c.messages[0].text, "");
        let detail = c.activities[0].detail.as_ref().unwrap();
        assert!(
            detail.locations.is_empty() && detail.options.is_empty() && detail.entries.is_empty()
        );
    }

    #[test]
    fn merges_settings_changes() {
        let base = TurnSettings {
            model: Some("opus".into()),
            approval_mode: Some("auto".into()),
            plan_mode: None,
        };
        let change = TurnSettings {
            plan_mode: Some(true),
            ..Default::default()
        };
        let merged = base.merged(&change);
        assert_eq!(merged.model.as_deref(), Some("opus"));
        assert!(merged.plan());
        assert_eq!(
            serde_json::to_value(&change).unwrap(),
            serde_json::json!({"planMode": true})
        );
    }
}
