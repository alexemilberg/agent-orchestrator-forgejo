//! Which plugins ([`crate::plugins`]) a bot has.
//!
//! Its agents get their tool servers when they start ([`crate::sessions`]
//! keeps the list for that), so a change starts the bot's agent again, between
//! turns. Its tasks go on with what they had, but every call looks here first:
//! a plugin taken away works no more.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use chrono::Utc;
use orc_store::bots as store;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::bots::{Bots, event, internal};
use crate::envelope::ApiError;
use crate::plugins::{self, Plugin};

#[derive(Debug, Deserialize)]
pub struct PluginInput {
    #[serde(default)]
    pub settings: Value,
}

fn find(id: &str) -> Result<&'static dyn Plugin, ApiError> {
    plugins::find(id).ok_or_else(|| ApiError::not_found("PLUGIN_NOT_FOUND", "Unknown plugin"))
}

/// Takes back what was always allowed of a plugin.
fn revoke_all(c: &Connection, bot: &str, plugin: &str) -> anyhow::Result<()> {
    for (tool, _) in store::grants(c, bot)? {
        if tool.starts_with(&plugins::prefix(plugin)) {
            store::revoke(c, bot, &tool)?;
        }
    }
    Ok(())
}

impl Bots {
    /// Tells the sessions which plugins every bot has. Call before any agent starts.
    pub async fn load_plugins(&self) -> anyhow::Result<()> {
        let mut all = std::collections::HashMap::<String, Vec<String>>::new();
        for bot in self.store.read(store::with_plugins_ever).await? {
            all.insert(bot, Vec::new());
        }
        for (bot, plugin, _) in self.store.read(store::all_plugins).await? {
            all.entry(bot).or_default().push(plugin);
        }
        self.sessions.set_bot_plugins(all);
        Ok(())
    }

    async fn plugin_settings(&self, bot: &str, plugin: &str) -> Result<Option<Value>, ApiError> {
        let (bot, plugin) = (bot.to_string(), plugin.to_string());
        let text = self
            .store
            .read(move |c| store::plugin(c, &bot, &plugin))
            .await
            .map_err(internal)?;
        Ok(text.map(|t| serde_json::from_str(&t).unwrap_or_default()))
    }

    pub async fn plugins(&self, bot: &str) -> Result<Vec<Value>, ApiError> {
        self.load(bot).await?;
        let mut views = Vec::new();
        for plugin in plugins::all() {
            let settings = self.plugin_settings(bot, plugin.id()).await?;
            views.push(plugins::view(
                *plugin,
                settings.as_ref(),
                plugin.problem().await,
            ));
        }
        Ok(views)
    }

    /// Gives the bot a plugin, or changes the settings of one it has. What was
    /// always allowed on one account or server is asked again on another.
    pub async fn add_plugin(&self, bot: &str, id: &str, settings: &Value) -> Result<(), ApiError> {
        self.load(bot).await?;
        let plugin = find(id)?;
        let wrong = |message| ApiError::bad_request("PLUGIN_SETTINGS_INVALID", message);
        let stored = self.plugin_settings(bot, plugin.id()).await?;
        let settings =
            plugins::with_secrets(plugin, settings.clone(), stored.as_ref()).map_err(wrong)?;
        let settings = plugin.check(&settings).map_err(wrong)?;
        plugin.try_out(&settings).await.map_err(wrong)?;
        let sid = bot.to_string();
        self.store
            .write(move |c| {
                let before = store::plugin(c, &sid, plugin.id())?;
                let before = before.and_then(|text| serde_json::from_str::<Value>(&text).ok());
                if before.is_some_and(|before| plugins::moved(plugin, &before, &settings)) {
                    revoke_all(c, &sid, plugin.id())?;
                }
                store::put_plugin(c, &sid, plugin.id(), &settings.to_string(), Utc::now())?;
                Ok(((), vec![event("bot_updated", &sid)]))
            })
            .await
            .map_err(internal)?;
        self.plugins_changed(bot).await
    }

    /// Takes a plugin from the bot, with what was always allowed of it.
    pub async fn remove_plugin(&self, bot: &str, id: &str) -> Result<(), ApiError> {
        self.load(bot).await?;
        let (sid, plugin) = (bot.to_string(), find(id)?.id());
        self.store
            .write(move |c| {
                store::delete_plugin(c, &sid, plugin)?;
                revoke_all(c, &sid, plugin)?;
                Ok(((), vec![event("bot_updated", &sid)]))
            })
            .await
            .map_err(internal)?;
        self.plugins_changed(bot).await
    }

    async fn plugins_changed(&self, bot: &str) -> Result<(), ApiError> {
        self.load_plugins().await.map_err(internal)?;
        self.sessions.relaunch(bot).await
    }

    /// Runs a plugin's tool for a session of a bot's: its own chat or a task.
    /// The driver has asked the user already where it must.
    pub async fn call_plugin(
        &self,
        session: &str,
        plugin: &dyn Plugin,
        tool: &str,
        args: &Value,
    ) -> Result<String, String> {
        let sid = session.to_string();
        let bot = self
            .store
            .read(move |c| store::owner(c, &sid))
            .await
            .map_err(|e| internal(e).message)?
            .ok_or("There is no such bot.")?;
        let settings = self
            .plugin_settings(&bot, plugin.id())
            .await
            .map_err(|e| e.message)?
            .ok_or_else(|| format!("The user has taken {} away from you.", plugin.name()))?;
        plugin.call(&settings, tool, args).await
    }
}

// ── HTTP handlers ───────────────────────────────────────────────────────────

pub async fn list_handler(
    State(s): State<Arc<Bots>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "plugins": s.plugins(&id).await? })))
}

pub async fn put_handler(
    State(s): State<Arc<Bots>>,
    UrlPath((id, plugin)): UrlPath<(String, String)>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let input: PluginInput =
        serde_json::from_slice(&body).map_err(|e| ApiError::invalid_json(&e))?;
    s.add_plugin(&id, &plugin, &input.settings).await?;
    Ok(Json(json!({ "ok": true, "plugin": plugin })))
}

pub async fn delete_handler(
    State(s): State<Arc<Bots>>,
    UrlPath((id, plugin)): UrlPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    s.remove_plugin(&id, &plugin).await?;
    Ok(Json(json!({ "ok": true, "plugin": plugin })))
}
