//! The composer's agent, model and permission pickers, and the context ring.

use crate::api::{ChatModel, PermissionMode, StartSettings, TurnSettings, Usage};

/// Agents a chat can run. Only Claude Code runs in the Rust daemon so far.
pub struct Harness {
    pub id: &'static str,
    pub name: &'static str,
    pub available: bool,
}

pub const HARNESSES: [Harness; 3] = [
    Harness {
        id: "claude-code",
        name: "Claude Code",
        available: true,
    },
    Harness {
        id: "codex",
        name: "Codex",
        available: false,
    },
    Harness {
        id: "opencode",
        name: "OpenCode",
        available: false,
    },
];

pub fn harness_name(id: &str) -> &str {
    HARNESSES.iter().find(|h| h.id == id).map_or(id, |h| h.name)
}

/// The permission choices to show before the agent has reported its own.
pub fn fallback_permission_modes() -> Vec<PermissionMode> {
    let mode = |approval: &str, plan: bool, name: &str, description: &str| PermissionMode {
        approval_mode: approval.into(),
        plan_mode: plan,
        name: name.into(),
        description: Some(description.into()),
    };
    vec![
        mode("default", false, "Manual", "Asks before edits and commands"),
        mode(
            "accept-edits",
            false,
            "Accept Edits",
            "File edits apply without asking",
        ),
        mode("default", true, "Plan Mode", "Plans without making changes"),
        mode(
            "bypass-permissions",
            false,
            "Bypass Permissions",
            "Never asks before acting",
        ),
    ]
}

/// The agent's choices, or the fallback before it has reported its own.
pub fn permission_modes(offered: Option<&[PermissionMode]>) -> Vec<PermissionMode> {
    match offered {
        Some(modes) if !modes.is_empty() => modes.to_vec(),
        _ => fallback_permission_modes(),
    }
}

/// A permission choice's label, as the main app shows it: the agent's own
/// name, except its default ("Manual" in Claude Code), which says what it does.
pub fn permission_label(choice: &PermissionMode) -> String {
    if !choice.plan_mode && choice.approval_mode == "default" {
        return "Ask for approval".into();
    }
    let name = choice.name.trim();
    if name.is_empty() {
        choice.approval_mode.clone()
    } else {
        name.to_owned()
    }
}

/// The permission picker's rows: the approval modes. Plan mode is a switch of its own.
pub fn approval_choices(choices: &[PermissionMode]) -> Vec<PermissionMode> {
    choices.iter().filter(|c| !c.plan_mode).cloned().collect()
}

pub fn offers_plan(choices: &[PermissionMode]) -> bool {
    choices.iter().any(|c| c.plan_mode)
}

/// The approval mode `settings` selects (none is the agent's default).
pub fn selected_approval(settings: &TurnSettings) -> String {
    settings
        .approval_mode
        .clone()
        .unwrap_or_else(|| "default".into())
}

/// The settings change for picking an approval mode: it leaves plan mode.
pub fn approval_change(approval_mode: &str) -> TurnSettings {
    TurnSettings {
        model: None,
        approval_mode: Some(approval_mode.into()),
        plan_mode: Some(false),
    }
}

/// The settings change for switching plan mode.
pub fn plan_change(settings: &TurnSettings, on: bool) -> TurnSettings {
    TurnSettings {
        model: None,
        approval_mode: Some(selected_approval(settings)),
        plan_mode: Some(on),
    }
}

pub fn model_change(id: &str) -> TurnSettings {
    TurnSettings {
        model: Some(id.into()),
        ..Default::default()
    }
}

/// The model a default choice stands for, from its description ("Opus 5.5 ·
/// Best for everyday, complex tasks" → "Opus 5.5"), if it says.
pub fn default_resolves_to(model: &ChatModel) -> Option<String> {
    let lead = model.description.as_deref()?.split(" · ").next()?.trim();
    (!lead.is_empty()).then(|| lead.to_owned())
}

/// A model row's name: the default row reads "Default", the others their name.
pub fn model_row_label(model: &ChatModel) -> String {
    if model.default {
        "Default".into()
    } else {
        model.display_name.clone()
    }
}

/// The model picker's label: the model chosen, by name. The default shows
/// the model it stands for where the agent says.
pub fn model_label(models: &[ChatModel], selected: Option<&str>) -> String {
    let chosen = match selected {
        Some(id) => models.iter().find(|m| m.id == id),
        None => models.iter().find(|m| m.default),
    };
    match chosen {
        None => selected.unwrap_or("Default model").to_owned(),
        Some(m) if m.default => default_resolves_to(m).unwrap_or_else(|| m.display_name.clone()),
        Some(m) => m.display_name.clone(),
    }
}

/// What a new chat sends from the picker's settings (the spawn request's names).
pub fn start_settings(settings: &TurnSettings) -> StartSettings {
    StartSettings {
        model: settings.model.clone().filter(|m| !m.is_empty()),
        permission_mode: settings.approval_mode.clone().filter(|m| !m.is_empty()),
        plan_mode: settings.plan().then_some(true),
    }
}

/// Where the context ring changes colour: from 70% a large task may not
/// fit, from 90% the next turn is at risk.
pub const CONTEXT_WARN: f64 = 0.7;
pub const CONTEXT_CRITICAL: f64 = 0.9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Normal,
    Warn,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContextReading {
    /// 0..1, clamped: an agent reporting slightly over its window reads as full.
    pub fraction: f64,
    pub percent: u32,
    pub severity: Severity,
}

/// How full the context is; none when there is nothing to show yet.
pub fn context_reading(usage: Option<&Usage>) -> Option<ContextReading> {
    let usage = usage?;
    if usage.context_window <= 0.0 {
        return None;
    }
    let fraction = (usage.context_used / usage.context_window).clamp(0.0, 1.0);
    let severity = if fraction >= CONTEXT_CRITICAL {
        Severity::Critical
    } else if fraction >= CONTEXT_WARN {
        Severity::Warn
    } else {
        Severity::Normal
    };
    Some(ContextReading {
        fraction,
        percent: (fraction * 100.0).round() as u32,
        severity,
    })
}

/// A token count for a glance: 950, 12k, 1.2M.
pub fn format_tokens(n: f64) -> String {
    fn short(v: f64, unit: &str) -> String {
        if v < 10.0 {
            let rounded = (v * 10.0).round() / 10.0;
            if rounded.fract() == 0.0 {
                format!("{}{unit}", rounded as i64)
            } else {
                format!("{rounded:.1}{unit}")
            }
        } else {
            format!("{}{unit}", v.round() as i64)
        }
    }
    if n < 1000.0 {
        format!("{}", n.round().max(0.0) as i64)
    } else if n < 1_000_000.0 {
        short(n / 1000.0, "k")
    } else {
        short(n / 1_000_000.0, "M")
    }
}

/// 12345 → "12,345".
pub fn format_count(n: f64) -> String {
    let digits = (n.round().max(0.0) as u64).to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_only_claude_code_so_far() {
        let ids: Vec<_> = HARNESSES
            .iter()
            .filter(|h| h.available)
            .map(|h| h.id)
            .collect();
        assert_eq!(ids, ["claude-code"]);
    }

    #[test]
    fn names_permission_choices() {
        let labels: Vec<_> = fallback_permission_modes()
            .iter()
            .map(permission_label)
            .collect();
        assert_eq!(
            labels,
            [
                "Ask for approval",
                "Accept Edits",
                "Plan Mode",
                "Bypass Permissions"
            ]
        );
        let auto = PermissionMode {
            approval_mode: "auto".into(),
            ..Default::default()
        };
        assert_eq!(permission_label(&auto), "auto");
    }

    #[test]
    fn lists_approval_modes_and_plan_as_a_switch() {
        let all = fallback_permission_modes();
        let rows: Vec<_> = approval_choices(&all)
            .into_iter()
            .map(|c| c.approval_mode)
            .collect();
        assert_eq!(rows, ["default", "accept-edits", "bypass-permissions"]);
        assert!(offers_plan(&all));
        assert!(!offers_plan(&approval_choices(&all)));
    }

    #[test]
    fn switches_approval_and_plan() {
        assert_eq!(selected_approval(&TurnSettings::default()), "default");
        let s = TurnSettings {
            approval_mode: Some("accept-edits".into()),
            plan_mode: Some(true),
            ..Default::default()
        };
        assert_eq!(selected_approval(&s), "accept-edits");
        assert_eq!(
            approval_change("accept-edits"),
            TurnSettings {
                model: None,
                approval_mode: Some("accept-edits".into()),
                plan_mode: Some(false)
            }
        );
        assert_eq!(plan_change(&s, true).plan_mode, Some(true));
        assert_eq!(
            plan_change(&TurnSettings::default(), false)
                .approval_mode
                .as_deref(),
            Some("default")
        );
    }

    fn models() -> Vec<ChatModel> {
        vec![
            ChatModel {
                id: "default".into(),
                display_name: "Default (recommended)".into(),
                description: Some("Opus 5.5 · Best for everyday, complex tasks".into()),
                default: true,
            },
            ChatModel {
                id: "opus".into(),
                display_name: "Opus 5.5".into(),
                description: None,
                default: false,
            },
        ]
    }

    #[test]
    fn shows_the_model_the_default_stands_for() {
        let m = models();
        assert_eq!(default_resolves_to(&m[0]).as_deref(), Some("Opus 5.5"));
        assert_eq!(default_resolves_to(&m[1]), None);
        assert_eq!(model_label(&m, None), "Opus 5.5");
        assert_eq!(model_label(&m, Some("default")), "Opus 5.5");
        assert_eq!(model_label(&m, Some("opus")), "Opus 5.5");
        assert_eq!(model_label(&m, Some("sonnet[1m]")), "sonnet[1m]");
        let plain = [ChatModel {
            id: "default".into(),
            display_name: "Default".into(),
            description: None,
            default: true,
        }];
        assert_eq!(model_label(&plain, None), "Default");
        assert_eq!(model_label(&[], None), "Default model");
        let rows: Vec<_> = m.iter().map(model_row_label).collect();
        assert_eq!(rows, ["Default", "Opus 5.5"]);
    }

    #[test]
    fn starts_a_chat_with_the_spawn_request_names() {
        assert_eq!(
            start_settings(&TurnSettings::default()),
            StartSettings::default()
        );
        let s = TurnSettings {
            model: Some("opus".into()),
            approval_mode: Some("accept-edits".into()),
            plan_mode: Some(false),
        };
        assert_eq!(
            serde_json::to_value(start_settings(&s)).unwrap(),
            serde_json::json!({"model": "opus", "permissionMode": "accept-edits"})
        );
        let s = TurnSettings {
            approval_mode: Some("default".into()),
            plan_mode: Some(true),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(start_settings(&s)).unwrap(),
            serde_json::json!({"permissionMode": "default", "planMode": true})
        );
    }

    fn usage(used: f64, window: f64) -> Usage {
        Usage {
            context_used: used,
            context_window: window,
        }
    }

    #[test]
    fn reads_the_context_window() {
        assert_eq!(context_reading(None), None);
        assert_eq!(context_reading(Some(&usage(500.0, 0.0))), None);
        assert_eq!(
            context_reading(Some(&usage(52_000.0, 200_000.0))),
            Some(ContextReading {
                fraction: 0.26,
                percent: 26,
                severity: Severity::Normal
            })
        );
        assert_eq!(
            context_reading(Some(&usage(140_000.0, 200_000.0)))
                .unwrap()
                .severity,
            Severity::Warn
        );
        assert_eq!(
            context_reading(Some(&usage(180_000.0, 200_000.0)))
                .unwrap()
                .severity,
            Severity::Critical
        );
        assert_eq!(
            context_reading(Some(&usage(210_000.0, 200_000.0))),
            Some(ContextReading {
                fraction: 1.0,
                percent: 100,
                severity: Severity::Critical
            })
        );
    }

    #[test]
    fn formats_token_counts() {
        let out: Vec<_> = [
            0.0,
            950.0,
            1000.0,
            1250.0,
            12_400.0,
            200_000.0,
            1_000_000.0,
            1_250_000.0,
            12_000_000.0,
        ]
        .into_iter()
        .map(format_tokens)
        .collect();
        assert_eq!(
            out,
            ["0", "950", "1k", "1.3k", "12k", "200k", "1M", "1.3M", "12M"]
        );
        assert_eq!(format_count(1234567.0), "1,234,567");
        assert_eq!(format_count(950.0), "950");
    }
}
