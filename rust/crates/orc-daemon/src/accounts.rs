//! The computer's own Claude Code login and its usage limits:
//! `GET /api/v1/agents/accounts`.
//!
//! Read like the Go daemon's `agentaccount` adapter: the daemon starts the
//! user's `claude` in stream-json mode and sends it Claude Code's own
//! `get_usage` control request. The CLI reads the limits with its own login;
//! the daemon never sees a token, and the request costs none.
//!
//! The answer uses the Go `AgentAccountsResponse` shape with one account,
//! `device-claude`. A reading is kept for a minute, and callers that arrive
//! while one is being taken wait for it instead of starting another CLI.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, TimeZone, Utc};
use process_wrap::tokio::{CommandWrap, KillOnDrop};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use crate::agent::AgentSettings;

/// The computer's own Claude Code login, as the Go daemon names it.
pub const DEVICE_CLAUDE: &str = "device-claude";

/// How long a reading answers without asking Claude Code again.
const FRESH_FOR: Duration = Duration::from_secs(60);
/// `?refresh=true` still reuses a reading this new, so a busy caller cannot
/// start one CLI after another.
const REFRESH_FLOOR: Duration = Duration::from_secs(10);
/// How long Claude Code may take to answer.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

const REQUEST_ID: &str = "orcd-usage";

/// Told while Claude Code's stored login waits for its own renewal.
const RENEWAL_PENDING: &str =
    "Claude Code renews its login the next time it runs; limits update after that.";

/// One account, in the Go `AgentAccountResponse` shape.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: &'static str,
    pub provider: &'static str,
    pub device: bool,
    pub kind: &'static str,
    pub default: bool,
    pub signed_in: bool,
    pub logged_in: bool,
    /// Claude's plan (`pro`, `max`, ...), when signed in.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub plan: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<Limits>,
    /// Why the limits are missing or old.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub problem: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem_kind: Option<&'static str>,
}

impl Account {
    fn device() -> Self {
        Self {
            id: DEVICE_CLAUDE,
            provider: "claude",
            device: true,
            kind: "subscription",
            default: true,
            signed_in: false,
            logged_in: false,
            plan: String::new(),
            limits: None,
            problem: String::new(),
            problem_kind: None,
        }
    }

    fn with_problem(mut self, problem: impl Into<String>, kind: &'static str) -> Self {
        self.problem = problem.into();
        self.problem_kind = Some(kind);
        self
    }
}

/// `AgentAccountLimits`.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub windows: Vec<Window>,
    pub fetched_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_usage: Option<ExtraUsage>,
}

/// `AgentAccountLimitWindow`: one rolling limit.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    /// `five_hour`, `seven_day`, `seven_day_opus`, `seven_day_sonnet` or `model:<name>`.
    pub id: String,
    pub label: String,
    /// 0–100.
    pub used_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,
    pub duration_minutes: u32,
}

/// `AgentAccountExtraUsage`: paid usage beyond the plan, in its currency.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtraUsage {
    pub enabled: bool,
    pub used_credits: Option<f64>,
    pub monthly_limit: Option<f64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub currency: String,
}

/// The parts of Claude Code's `get_usage` answer the daemon reads.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct WireUsage {
    #[serde(default)]
    subscription_type: Option<String>,
    #[serde(default)]
    rate_limits_available: bool,
    #[serde(default)]
    rate_limits: Option<WireLimits>,
}

#[derive(Debug, Default, Deserialize)]
struct WireLimits {
    #[serde(default)]
    five_hour: Option<WireWindow>,
    #[serde(default)]
    seven_day: Option<WireWindow>,
    #[serde(default)]
    seven_day_opus: Option<WireWindow>,
    #[serde(default)]
    seven_day_sonnet: Option<WireWindow>,
    #[serde(default)]
    model_scoped: Option<Vec<WireScoped>>,
    #[serde(default)]
    spend: Option<WireSpend>,
}

#[derive(Debug, Default, Deserialize)]
struct WireWindow {
    #[serde(default)]
    utilization: Option<f64>,
    #[serde(default)]
    resets_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireScoped {
    display_name: String,
    #[serde(flatten)]
    window: WireWindow,
}

#[derive(Debug, Deserialize)]
struct WireSpend {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    used: Option<WireMoney>,
    #[serde(default)]
    limit: Option<WireMoney>,
}

#[derive(Debug, Deserialize)]
struct WireMoney {
    amount_minor: f64,
    #[serde(default)]
    currency: String,
    #[serde(default)]
    exponent: i32,
}

impl WireMoney {
    fn major(&self) -> f64 {
        self.amount_minor / 10f64.powi(self.exponent)
    }
}

/// The account a `get_usage` answer describes. A signed-out Claude Code
/// answers with no plan and no limits.
pub(crate) fn account_from_usage(usage: WireUsage, now: DateTime<Utc>) -> Account {
    let mut account = Account::device();
    let plan = usage.subscription_type.unwrap_or_default();
    if plan.trim().is_empty() {
        return account.with_problem(
            "Claude Code is not signed in to a Claude plan.",
            "other_login",
        );
    }
    account.signed_in = true;
    account.logged_in = true;
    account.plan = plan;
    let Some(r) = usage.rate_limits else {
        if usage.rate_limits_available {
            return account.with_problem(
                "Claude Code could not fetch its usage limits.",
                "unavailable",
            );
        }
        account.limits = Some(Limits {
            windows: Vec::new(),
            fetched_at: now,
            extra_usage: None,
        });
        return account;
    };

    let mut windows = Vec::new();
    let mut add = |id: String, label: String, w: Option<&WireWindow>| {
        let Some(used) = w.and_then(|w| w.utilization).filter(|u| u.is_finite()) else {
            return;
        };
        windows.push(Window {
            duration_minutes: if id == "five_hour" {
                5 * 60
            } else {
                7 * 24 * 60
            },
            id,
            label,
            used_percent: used.clamp(0.0, 100.0),
            resets_at: w
                .and_then(|w| w.resets_at.as_deref())
                .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                .map(|at| at.with_timezone(&Utc)),
        });
    };
    add(
        "five_hour".into(),
        "Session (5h)".into(),
        r.five_hour.as_ref(),
    );
    add("seven_day".into(), "Weekly".into(), r.seven_day.as_ref());
    add(
        "seven_day_opus".into(),
        "Weekly · Opus".into(),
        r.seven_day_opus.as_ref(),
    );
    add(
        "seven_day_sonnet".into(),
        "Weekly · Sonnet".into(),
        r.seven_day_sonnet.as_ref(),
    );
    for scoped in r.model_scoped.iter().flatten() {
        add(
            format!("model:{}", scoped.display_name),
            format!("Weekly · {}", scoped.display_name),
            Some(&scoped.window),
        );
    }
    let extra_usage = r.spend.map(|s| ExtraUsage {
        enabled: s.enabled,
        used_credits: s.used.as_ref().map(WireMoney::major),
        monthly_limit: s.limit.as_ref().map(WireMoney::major),
        currency: s.used.map(|m| m.currency).unwrap_or_default(),
    });
    account.limits = Some(Limits {
        windows,
        fetched_at: now,
        extra_usage,
    });
    account
}

/// Claude Code's config folder: `CLAUDE_CONFIG_DIR`, else `~/.claude`.
fn claude_config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(std::env::home_dir()?.join(".claude")))
}

/// Whether the login Claude Code stored in `config_dir` has an expired access
/// token that its refresh token can still renew.
///
/// Any Claude Code process that finds it so renews it, and the refresh token
/// is single-use: a probe racing a chat's own renewal can sign the user out
/// everywhere. The Go daemon leaves such a login to the next session, and so
/// does this one. macOS keeps the login in the keychain, which is not read
/// here, so there the check finds nothing.
pub(crate) fn renewal_pending(config_dir: &Path, now: DateTime<Utc>) -> bool {
    let Ok(data) = std::fs::read(config_dir.join(".credentials.json")) else {
        return false;
    };
    let Ok(doc) = serde_json::from_slice::<Value>(&data) else {
        return false;
    };
    let millis = |v: &Value, key: &str| {
        v[key]
            .as_f64()
            .filter(|ms| *ms > 0.0)
            .and_then(|ms| Utc.timestamp_millis_opt(ms as i64).single())
    };
    let text = |v: &Value, key: &str| v[key].as_str().is_some_and(|s| !s.trim().is_empty());
    // Claude Code has written both a nested and a flat shape.
    [&doc["claudeAiOauth"], &doc]
        .into_iter()
        .find(|o| text(o, "accessToken"))
        .is_some_and(|o| {
            let expired = millis(o, "expiresAt").is_some_and(|at| now >= at);
            let refresh_live = millis(o, "refreshTokenExpiresAt").is_none_or(|at| now < at);
            expired && text(o, "refreshToken") && refresh_live
        })
}

/// Asks the Claude Code at `claude` for its usage limits.
async fn probe(claude: &Path, config_dir: Option<&Path>) -> Result<WireUsage, String> {
    let mut cmd = CommandWrap::with_new(claude, |cmd| {
        cmd.args([
            "--output-format",
            "stream-json",
            "--verbose",
            "--input-format",
            "stream-json",
        ])
        // A throwaway folder keeps a project's own Claude settings out of it.
        .current_dir(std::env::temp_dir())
        .env_remove(orc_acp::TOKEN_ENV)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        if let Some(dir) = config_dir {
            cmd.env("CLAUDE_CONFIG_DIR", dir);
        }
    });
    // Whatever the CLI starts ends with it, as for chat agents.
    #[cfg(windows)]
    {
        use process_wrap::tokio::{CreationFlags, JobObject};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.wrap(CreationFlags(CREATE_NO_WINDOW)).wrap(JobObject);
    }
    #[cfg(unix)]
    cmd.wrap(process_wrap::tokio::ProcessGroup::leader());
    cmd.wrap(KillOnDrop);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start Claude Code: {e}"))?;
    let mut stdin = child.stdin().take().expect("piped stdin");
    let stdout = child.stdout().take().expect("piped stdout");

    let answer = async {
        let request = json!({
            "type": "control_request",
            "request_id": REQUEST_ID,
            "request": { "subtype": "get_usage", "skip_behaviors": true },
        });
        stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|e| format!("Could not ask Claude Code for its limits: {e}"))?;
        // Stdin stays open: Claude Code exits once it closes, maybe before answering.
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let response = &msg["response"];
            if msg["type"] != "control_response" || response["request_id"] != REQUEST_ID {
                continue;
            }
            if response["subtype"] != "success" {
                let error = response["error"].as_str().unwrap_or("").trim();
                return Err(format!("Claude Code could not read its limits: {error}"));
            }
            return serde_json::from_value::<WireUsage>(response["response"].clone())
                .map_err(|e| format!("Claude Code's limits were unreadable: {e}"));
        }
        Err("Claude Code ended without reporting its limits.".to_string())
    };
    let result = tokio::time::timeout(PROBE_TIMEOUT, answer)
        .await
        .unwrap_or_else(|_| Err("Claude Code took too long to report its limits.".to_string()));
    drop(stdin);
    let _ = Box::into_pin(child.kill()).await;
    result
}

/// Reads the device account's limits, at most once a minute.
pub struct Accounts {
    agents: AgentSettings,
    /// The last reading and when it was taken. Held while a probe runs, so
    /// callers meanwhile wait for its result.
    last: Mutex<Option<(Instant, Account)>>,
}

impl Accounts {
    pub fn new(agents: AgentSettings) -> Arc<Self> {
        Arc::new(Self {
            agents,
            last: Mutex::new(None),
        })
    }

    /// Every account: today only `device-claude`. `refresh` asks Claude Code
    /// again unless the last reading is only seconds old.
    pub async fn list(&self, refresh: bool) -> Vec<Account> {
        let mut last = self.last.lock().await;
        if let Some((at, account)) = last.as_ref() {
            let age = at.elapsed();
            if age < REFRESH_FLOOR || (!refresh && age < FRESH_FOR) {
                return vec![account.clone()];
            }
        }
        let previous = last.take().map(|(_, account)| account);
        let account = self.read(previous).await;
        *last = Some((Instant::now(), account.clone()));
        vec![account]
    }

    async fn read(&self, previous: Option<Account>) -> Account {
        let claude = match self.agents.claude_executable() {
            Ok(path) => path,
            Err(message) => return Account::device().with_problem(message, "cli_missing"),
        };
        // An old reading beats none: it is kept, with why it is not newer.
        let last_good = previous.filter(|prev| prev.signed_in);
        let explicit_dir = self.agents.claude_config_dir.as_deref();
        let config_dir = explicit_dir
            .map(Path::to_path_buf)
            .or_else(claude_config_dir);
        if config_dir
            .as_deref()
            .is_some_and(|dir| renewal_pending(dir, Utc::now()))
        {
            // A renewable login is still a login.
            let account = last_good.unwrap_or_else(|| Account {
                signed_in: true,
                logged_in: true,
                ..Account::device()
            });
            return account.with_problem(RENEWAL_PENDING, "unavailable");
        }
        match probe(&claude, explicit_dir).await {
            Ok(usage) => account_from_usage(usage, Utc::now()),
            Err(message) => {
                tracing::warn!(%message, "reading Claude Code's limits failed");
                last_good
                    .unwrap_or_else(Account::device)
                    .with_problem(message, "unavailable")
            }
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    refresh: Option<bool>,
}

/// `GET /api/v1/agents/accounts[?refresh=true]`.
pub async fn list_handler(
    State(accounts): State<Arc<Accounts>>,
    Query(query): Query<ListQuery>,
) -> Json<Value> {
    let list = accounts.list(query.refresh.unwrap_or(false)).await;
    Json(json!({ "accounts": list }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(v: Value) -> WireUsage {
        serde_json::from_value(v).unwrap()
    }

    fn now() -> DateTime<Utc> {
        "2026-12-08T13:24:19Z".parse().unwrap()
    }

    #[test]
    fn a_plan_reports_its_session_and_weekly_windows() {
        // Trimmed from a real Claude Code 2.1 answer.
        let a = account_from_usage(
            usage(json!({
                "subscription_type": "pro",
                "rate_limits_available": true,
                "rate_limits": {
                    "five_hour": { "utilization": 17, "utilization_precise": 16.9, "resets_at": "2026-12-08T18:10:00.752408+00:00" },
                    "seven_day": { "utilization": 62, "resets_at": "2026-12-09T23:00:00.752432+00:00" },
                    "seven_day_opus": null,
                    "seven_day_sonnet": null,
                    "model_scoped": [],
                    "spend": { "used": { "amount_minor": 250, "currency": "USD", "exponent": 2 }, "limit": null, "enabled": false },
                },
            })),
            now(),
        );
        assert!(a.signed_in && a.logged_in);
        assert_eq!(a.plan, "pro");
        assert!(a.problem.is_empty());
        let limits = a.limits.unwrap();
        let ids: Vec<_> = limits.windows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, ["five_hour", "seven_day"]);
        let session = &limits.windows[0];
        assert_eq!(session.label, "Session (5h)");
        assert_eq!(session.used_percent, 17.0);
        assert_eq!(session.duration_minutes, 300);
        assert_eq!(
            session.resets_at.unwrap().to_rfc3339(),
            "2026-12-08T18:10:00.752408+00:00"
        );
        assert_eq!(limits.windows[1].duration_minutes, 7 * 24 * 60);
        let extra = limits.extra_usage.unwrap();
        assert!(!extra.enabled);
        assert_eq!(extra.used_credits, Some(2.5));
        assert_eq!(extra.monthly_limit, None);
        assert_eq!(extra.currency, "USD");
    }

    #[test]
    fn model_windows_follow_and_odd_values_are_clamped_or_skipped() {
        let a = account_from_usage(
            usage(json!({
                "subscription_type": "max",
                "rate_limits_available": true,
                "rate_limits": {
                    "five_hour": { "utilization": 140 },
                    "seven_day": { "utilization": null },
                    "seven_day_opus": { "utilization": -3 },
                    "model_scoped": [{ "display_name": "Fable", "utilization": 40, "resets_at": "nope" }],
                },
            })),
            now(),
        );
        let w = a.limits.unwrap().windows;
        let got: Vec<_> = w
            .iter()
            .map(|w| (w.id.as_str(), w.label.as_str(), w.used_percent))
            .collect();
        assert_eq!(
            got,
            [
                ("five_hour", "Session (5h)", 100.0),
                ("seven_day_opus", "Weekly · Opus", 0.0),
                ("model:Fable", "Weekly · Fable", 40.0),
            ]
        );
        assert_eq!(w[2].resets_at, None);
    }

    #[test]
    fn a_signed_out_claude_has_no_limits() {
        // What Claude Code answers with an empty config folder.
        let a = account_from_usage(
            usage(
                json!({ "subscription_type": null, "rate_limits_available": false, "rate_limits": null }),
            ),
            now(),
        );
        assert!(!a.signed_in);
        assert!(a.limits.is_none());
        assert_eq!(a.problem_kind, Some("other_login"));
    }

    #[test]
    fn limits_it_could_not_fetch_are_a_problem() {
        let a = account_from_usage(
            usage(
                json!({ "subscription_type": "pro", "rate_limits_available": true, "rate_limits": null }),
            ),
            now(),
        );
        assert!(a.signed_in);
        assert!(a.limits.is_none());
        assert_eq!(a.problem_kind, Some("unavailable"));
    }

    #[test]
    fn the_json_matches_the_go_shape() {
        let a = account_from_usage(
            usage(json!({
                "subscription_type": "pro",
                "rate_limits": { "five_hour": { "utilization": 5, "resets_at": "2026-12-08T18:10:00Z" } },
            })),
            now(),
        );
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            json!({
                "id": "device-claude",
                "provider": "claude",
                "device": true,
                "kind": "subscription",
                "default": true,
                "signedIn": true,
                "loggedIn": true,
                "plan": "pro",
                "limits": {
                    "windows": [{
                        "id": "five_hour",
                        "label": "Session (5h)",
                        "usedPercent": 5.0,
                        "resetsAt": "2026-12-08T18:10:00Z",
                        "durationMinutes": 300,
                    }],
                    "fetchedAt": "2026-12-08T13:24:19Z",
                },
            })
        );
    }

    #[test]
    fn an_expired_login_with_a_live_refresh_token_waits_for_claude_code() {
        let dir = tempfile::tempdir().unwrap();
        let write =
            |v: Value| std::fs::write(dir.path().join(".credentials.json"), v.to_string()).unwrap();
        let ms = |s: &str| s.parse::<DateTime<Utc>>().unwrap().timestamp_millis();
        let past = ms("2026-12-08T10:00:00Z");
        let future = ms("2026-12-08T20:00:00Z");

        assert!(!renewal_pending(dir.path(), now()), "no file");
        write(
            json!({ "claudeAiOauth": { "accessToken": "a", "refreshToken": "r", "expiresAt": past } }),
        );
        assert!(renewal_pending(dir.path(), now()));
        write(
            json!({ "claudeAiOauth": { "accessToken": "a", "refreshToken": "r", "expiresAt": future } }),
        );
        assert!(!renewal_pending(dir.path(), now()), "still valid");
        write(json!({ "claudeAiOauth": { "accessToken": "a", "expiresAt": past } }));
        assert!(!renewal_pending(dir.path(), now()), "nothing to renew with");
        write(
            json!({ "claudeAiOauth": { "accessToken": "a", "refreshToken": "r", "expiresAt": past, "refreshTokenExpiresAt": past } }),
        );
        assert!(
            !renewal_pending(dir.path(), now()),
            "the refresh token is dead too"
        );
        write(json!({ "accessToken": "a", "refreshToken": "r", "expiresAt": past }));
        assert!(renewal_pending(dir.path(), now()), "the flat shape");
    }
}
