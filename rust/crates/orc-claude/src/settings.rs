//! A session's settings catalog: its permission mode and model, offered as
//! ACP `configOptions` in the shape `claude-agent-acp` uses (a `mode` select
//! and a `model` select).
//!
//! The models are the ones Claude Code lists in its `initialize` answer; the
//! current one is what it actually runs (`get_context_usage` names the
//! resolved model), so a `model` in the user's settings shows correctly.

use serde_json::{Value, json};

pub const MODE_CONFIG_ID: &str = "mode";
pub const MODEL_CONFIG_ID: &str = "model";
pub const EFFORT_CONFIG_ID: &str = "effort";
pub const FAST_CONFIG_ID: &str = "fast";
const FAST_DESCRIPTION: &str = "Faster responses on supported models";

/// Why fast mode is off, in words, for the reasons a user can act on (as
/// `claude-agent-acp` explains them); other reasons are not shown.
pub fn fast_off_explanation(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "free" => "not available on the free plan",
        "extra_usage_disabled" => "requires extra usage to be enabled for this account",
        "model_not_allowed" => "not available for the selected model",
        "not_first_party" => "not available on this API provider",
        "disabled_by_env" => "disabled by environment configuration",
        "network_error" => "eligibility could not be verified (network error)",
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelInfo {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
    /// The model id it stands for (`default` and `opus` can both be Opus).
    pub resolved: Option<String>,
    pub supports_auto_mode: bool,
    /// Effort levels the model takes (empty: no effort option).
    pub effort_levels: Vec<String>,
    pub supports_fast: bool,
}

impl ModelInfo {
    fn from_wire(v: &Value) -> Option<Self> {
        let value = v["value"].as_str()?.to_string();
        Some(Self {
            name: v["displayName"].as_str().unwrap_or(&value).to_string(),
            description: v["description"].as_str().map(str::to_string),
            resolved: v["resolvedModel"].as_str().map(str::to_string),
            supports_auto_mode: v["supportsAutoMode"].as_bool() == Some(true),
            effort_levels: if v["supportsEffort"].as_bool() == Some(true) {
                v["supportedEffortLevels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            } else {
                vec![]
            },
            supports_fast: v["supportsFastMode"].as_bool() == Some(true),
            value,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub models: Vec<ModelInfo>,
    pub model: String,
    pub mode: String,
    /// `bypassPermissions` is offered (not when running as root, as Claude
    /// Code refuses it there).
    pub allow_bypass: bool,
    /// The effort level: `default` or one the model offers.
    pub effort: String,
    /// Fast mode is on.
    pub fast: bool,
    /// Why fast mode is off, when Claude Code said and it can be explained.
    pub fast_reason: Option<String>,
}

/// Whether bypassing permissions is allowed for this process.
pub fn allow_bypass() -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let root = std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0);
        !root || std::env::var_os("IS_SANDBOX").is_some()
    }
    #[cfg(not(unix))]
    {
        true
    }
}

impl Settings {
    /// From Claude Code's `initialize` answer (`models`, `current_permission_mode`).
    pub fn from_initialize(init: &Value, allow_bypass: bool) -> Self {
        let models: Vec<ModelInfo> = init["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(ModelInfo::from_wire)
            .collect();
        let model = models
            .first()
            .map(|m| m.value.clone())
            .unwrap_or_else(|| "default".into());
        let mode = init["current_permission_mode"]
            .as_str()
            .unwrap_or("default")
            .to_string();
        let mut settings = Self {
            models,
            model,
            mode,
            allow_bypass,
            effort: "default".into(),
            fast: init["fast_mode_state"].as_str().is_some_and(|s| s != "off"),
            fast_reason: None,
        };
        if let Ok(preferred) = std::env::var("ANTHROPIC_MODEL")
            && let Some(m) = settings.find_model(&preferred)
        {
            settings.model = m;
        }
        if !settings
            .modes()
            .iter()
            .any(|(id, _, _)| *id == settings.mode)
        {
            settings.mode = "default".into();
        }
        settings
    }

    /// The model offered for `wanted`: a value, or the resolved id of one.
    fn find_model(&self, wanted: &str) -> Option<String> {
        self.models
            .iter()
            .find(|m| m.value == wanted)
            .or_else(|| {
                self.models
                    .iter()
                    .find(|m| m.resolved.as_deref() == Some(wanted))
            })
            .map(|m| m.value.clone())
    }

    /// Records the model Claude Code runs (a resolved id such as
    /// `claude-opus-5-5`), keeping the current choice when it stands for it.
    pub fn note_live_model(&mut self, live: &str) {
        let current_resolves = self
            .models
            .iter()
            .any(|m| m.value == self.model && m.resolved.as_deref() == Some(live));
        if current_resolves || self.model == live {
            return;
        }
        if let Some(m) = self.find_model(live) {
            self.model = m;
        }
    }

    fn current_model(&self) -> Option<&ModelInfo> {
        self.models.iter().find(|m| m.value == self.model)
    }

    /// The permission modes offered with the current model: id, name, description.
    pub fn modes(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        let mut modes = Vec::new();
        if self.current_model().is_some_and(|m| m.supports_auto_mode) {
            modes.push((
                "auto",
                "Auto",
                "Use a model classifier to approve/deny permission prompts",
            ));
        }
        modes.extend([
            (
                "default",
                "Manual",
                "Standard behavior, prompts for dangerous operations",
            ),
            (
                "acceptEdits",
                "Accept Edits",
                "Auto-accept file edit operations",
            ),
            (
                "plan",
                "Plan Mode",
                "Planning mode, no actual tool execution",
            ),
            (
                "dontAsk",
                "Don't Ask",
                "Don't prompt for permissions, deny if not pre-approved",
            ),
        ]);
        if self.allow_bypass {
            modes.push((
                "bypassPermissions",
                "Bypass Permissions",
                "Bypass all permission checks",
            ));
        }
        modes
    }

    pub fn offers_mode(&self, mode: &str) -> bool {
        self.modes().iter().any(|(id, _, _)| *id == mode)
    }

    /// The catalog as ACP `configOptions`.
    pub fn config_options(&self) -> Value {
        let modes: Vec<Value> = self
            .modes()
            .into_iter()
            .map(|(id, name, description)| json!({ "value": id, "name": name, "description": description }))
            .collect();
        let models: Vec<Value> = self
            .models
            .iter()
            .map(|m| {
                // "Default" says which model it currently is.
                let description = if m.value == "default" {
                    m.resolved
                        .as_ref()
                        .and_then(|r| {
                            self.models
                                .iter()
                                .find(|o| o.value != "default" && o.resolved.as_ref() == Some(r))
                                .map(|o| o.name.clone())
                                .or_else(|| Some(r.clone()))
                        })
                        .or_else(|| m.description.clone())
                } else {
                    m.description.clone()
                };
                let mut choice = json!({ "value": m.value, "name": m.name });
                if let Some(d) = description {
                    choice["description"] = json!(d);
                }
                choice
            })
            .collect();
        let mut options = json!([
            {
                "id": MODE_CONFIG_ID, "name": "Mode", "description": "Session permission mode",
                "category": "mode", "type": "select", "currentValue": self.mode, "options": modes,
            },
            {
                "id": MODEL_CONFIG_ID, "name": "Model", "description": "AI model to use",
                "category": "model", "type": "select", "currentValue": self.model, "options": models,
            },
        ]);
        let options = options.as_array_mut().expect("array");
        let levels = self.effort_levels();
        if !levels.is_empty() {
            let mut choices = vec![json!({ "value": "default", "name": "Default" })];
            choices.extend(levels.iter().map(|level| {
                let name = level
                    .split(['_', '-'])
                    .map(|part| {
                        let mut chars = part.chars();
                        chars
                            .next()
                            .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                            .unwrap_or_default()
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                json!({ "value": level, "name": name })
            }));
            options.push(json!({
                "id": EFFORT_CONFIG_ID, "name": "Effort", "description": "Available effort levels for this model",
                "category": "thought_level", "type": "select", "currentValue": self.effort, "options": choices,
            }));
        }
        if self.current_model().is_some_and(|m| m.supports_fast) {
            let explanation = (!self.fast)
                .then(|| self.fast_reason.as_deref().and_then(fast_off_explanation))
                .flatten();
            let description = match explanation {
                Some(why) => format!("{FAST_DESCRIPTION} — {why}"),
                None => FAST_DESCRIPTION.to_string(),
            };
            options.push(json!({
                "id": FAST_CONFIG_ID, "name": "Fast mode", "description": description,
                "category": "model_config", "type": "select",
                "currentValue": if self.fast { "on" } else { "off" },
                "options": [{ "value": "on", "name": "On" }, { "value": "off", "name": "Off" }],
            }));
        }
        Value::Array(std::mem::take(options))
    }

    fn effort_levels(&self) -> &[String] {
        self.current_model()
            .map(|m| m.effort_levels.as_slice())
            .unwrap_or(&[])
    }

    /// Sets the effort level (`default` or one the model offers).
    pub fn set_effort(&mut self, effort: &str) -> Result<(), String> {
        if effort != "default" && !self.effort_levels().iter().any(|l| l == effort) {
            return Err(format!("Invalid value for config option effort: {effort}"));
        }
        self.effort = effort.to_string();
        Ok(())
    }

    /// Turns fast mode on or off (only where the model has it).
    pub fn set_fast(&mut self, on: bool) -> Result<(), String> {
        if !self.current_model().is_some_and(|m| m.supports_fast) {
            return Err("Fast mode is not available for this model".into());
        }
        self.fast = on;
        if on {
            self.fast_reason = None;
        }
        Ok(())
    }

    /// Takes Claude Code's report of fast mode (`fast_mode_state`, with the
    /// reason it is off). Returns whether the catalog changed; a model
    /// without fast mode, or a `cooldown`, changes nothing.
    pub fn note_fast_state(&mut self, state: &str, reason: Option<&str>) -> bool {
        if state == "cooldown" || !self.current_model().is_some_and(|m| m.supports_fast) {
            return false;
        }
        let on = state == "on";
        let reason = if on {
            None
        } else {
            reason
                .filter(|r| fast_off_explanation(r).is_some())
                .map(str::to_string)
        };
        if on == self.fast && reason == self.fast_reason {
            return false;
        }
        self.fast = on;
        self.fast_reason = reason;
        true
    }

    /// Switches model. A mode the new model does not offer falls back to
    /// `default`; returns whether it did.
    pub fn set_model(&mut self, model: &str) -> Result<bool, String> {
        if !self.models.iter().any(|m| m.value == model) {
            return Err(format!("Invalid value for config option model: {model}"));
        }
        self.model = model.to_string();
        if self.effort != "default" && !self.effort_levels().contains(&self.effort) {
            self.effort = "default".into();
        }
        if !self.offers_mode(&self.mode) {
            self.mode = "default".into();
            return Ok(true);
        }
        Ok(false)
    }

    pub fn set_mode(&mut self, mode: &str) -> Result<(), String> {
        if !self.offers_mode(mode) {
            return Err(format!("Invalid value for config option mode: {mode}"));
        }
        self.mode = mode.to_string();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init() -> Value {
        json!({
            "current_permission_mode": "acceptEdits",
            "models": [
                { "value": "default", "displayName": "Default (recommended)", "description": "Opus 5.5 · Best",
                  "resolvedModel": "claude-opus-5-5", "supportsAutoMode": true },
                { "value": "opus", "displayName": "Opus 5.5", "resolvedModel": "claude-opus-5-5", "supportsAutoMode": true },
                { "value": "sonnet", "displayName": "Sonnet 5.5", "resolvedModel": "claude-sonnet-5-5" },
            ],
        })
    }

    #[test]
    fn the_catalog_follows_the_adapter() {
        let s = Settings::from_initialize(&init(), true);
        assert_eq!(
            (s.model.as_str(), s.mode.as_str()),
            ("default", "acceptEdits")
        );
        let options = s.config_options();
        assert_eq!(options[0]["id"], "mode");
        assert_eq!(options[0]["category"], "mode");
        let modes: Vec<&str> = options[0]["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["value"].as_str().unwrap())
            .collect();
        assert_eq!(
            modes,
            [
                "auto",
                "default",
                "acceptEdits",
                "plan",
                "dontAsk",
                "bypassPermissions"
            ]
        );
        assert_eq!(options[1]["currentValue"], "default");
        assert_eq!(options[1]["options"][0]["description"], "Opus 5.5");
        assert!(!Settings::from_initialize(&init(), false).offers_mode("bypassPermissions"));
    }

    #[test]
    fn effort_and_fast_mode_follow_the_model() {
        let mut s = Settings::from_initialize(
            &json!({
                "fast_mode_state": "off",
                "models": [
                    { "value": "default", "displayName": "Default", "supportsEffort": true,
                      "supportedEffortLevels": ["low", "x_high"], "supportsFastMode": true },
                    { "value": "haiku", "displayName": "Haiku" },
                ],
            }),
            true,
        );
        let options = s.config_options();
        assert_eq!(options[2]["id"], "effort");
        assert_eq!(options[2]["category"], "thought_level");
        assert_eq!(options[2]["options"][2]["name"], "X High");
        assert_eq!(options[3]["id"], "fast");
        assert_eq!(options[3]["currentValue"], "off");
        assert!(s.set_effort("x_high").is_ok());
        assert!(s.set_effort("max").is_err());
        assert!(s.note_fast_state("off", Some("free")));
        assert!(
            s.config_options()[3]["description"]
                .as_str()
                .unwrap()
                .contains("free plan")
        );
        assert!(!s.note_fast_state("cooldown", None));
        assert!(!s.note_fast_state("off", Some("sdk_opt_in_required")) || s.fast_reason.is_none());
        s.set_fast(true).unwrap();
        assert_eq!(s.config_options()[3]["currentValue"], "on");
        s.set_model("haiku").unwrap();
        assert_eq!(s.effort, "default", "haiku has no effort levels");
        assert_eq!(s.config_options().as_array().unwrap().len(), 2);
        assert!(s.set_fast(true).is_err());
    }

    #[test]
    fn the_live_model_picks_the_choice() {
        let mut s = Settings::from_initialize(&init(), true);
        s.note_live_model("claude-opus-5-5");
        assert_eq!(s.model, "default", "default already stands for it");
        s.note_live_model("claude-sonnet-5-5");
        assert_eq!(s.model, "sonnet");
    }

    #[test]
    fn a_model_without_auto_mode_drops_it() {
        let mut s = Settings::from_initialize(&init(), true);
        s.set_mode("auto").unwrap();
        assert_eq!(s.set_model("sonnet"), Ok(true));
        assert_eq!(s.mode, "default");
        assert!(s.set_model("nope").is_err());
        assert!(s.set_mode("auto").is_err());
        assert!(s.set_mode("plan").is_ok());
    }
}
