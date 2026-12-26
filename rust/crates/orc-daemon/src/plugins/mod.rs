//! What bots can use besides the web and their files. A [`Plugin`] is a set
//! of tools the daemon runs, given to one bot (and its tasks) by the user:
//!
//! - `GET /api/v1/bots/{id}/plugins`: every plugin, and whether the bot has it
//! - `PUT/DELETE /api/v1/bots/{id}/plugins/{plugin}`
//!
//! Each plugin a bot has is a tool server of its agents', named by the
//! plugin's id, so Claude Code calls its tools `mcp__<plugin>__<tool>`
//! ([`crate::agent_tools`] answers them). A tool that only reads runs at once;
//! one that changes something asks the user first ([`Tool::writes`]), who is
//! shown what it is about to do in words ([`describe`]).
//!
//! To add one, implement the trait and list it in [`all`]; storage, the API
//! and the desktop need no change.

pub mod calendar;
pub mod email;
pub mod forgejo;
pub mod github;
mod ical;
mod repos;
pub mod ssh;
mod web;

use std::future::Future;
use std::pin::Pin;

use serde_json::{Value, json};

use crate::bots::tool;

pub type Answer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What kind of text a [`Field`] is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    /// Where the plugin's secrets go. Changing it needs them again, so that a
    /// secret given for one server never reaches another.
    Address,
    /// A token or password: stored, but never told to the app again.
    Secret,
}

/// Something the user fills in when giving a bot the plugin: a text in the
/// plugin's settings under `id`.
pub struct Field {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub placeholder: &'static str,
    pub help: &'static str,
}

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    /// Each a text: its name, what it is, and whether it must be there.
    pub args: &'static [(&'static str, &'static str, bool)],
    /// Changes something outside orc, so the user is asked first.
    pub writes: bool,
}

/// What a tool is about to do, for the user to judge.
pub struct Described {
    /// Follows "Ada asks to:", such as `open an issue in acme/app: Crash`.
    pub summary: String,
    /// The text it would send, in full.
    pub text: String,
}

pub trait Plugin: Send + Sync {
    /// Names its tool server too: lowercase letters only.
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// What a bot can do with it, in a few words.
    fn about(&self) -> &'static str;
    fn fields(&self) -> &'static [Field];
    /// The user's settings as they are to be stored, or what is wrong with them.
    fn check(&self, settings: &Value) -> Result<Value, String>;
    /// Tries checked settings before they are stored: what is wrong with them.
    fn try_out<'a>(&'a self, _settings: &'a Value) -> Answer<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn tools(&self) -> &'static [Tool];
    fn describe(&self, tool: &str, args: &Value) -> Option<Described>;
    /// Whether a tool that writes is one the user cannot allow for good: they
    /// have to see each call.
    fn asks_every_time(&self, _tool: &str) -> bool {
        false
    }
    /// Why it cannot work on this computer now, and what to do about it.
    fn problem(&self) -> Answer<'_, Option<String>>;
    /// Runs one of [`Self::tools`]: what the agent reads, or what went wrong.
    fn call<'a>(
        &'a self,
        settings: &'a Value,
        tool: &'a str,
        args: &'a Value,
    ) -> Answer<'a, Result<String, String>>;
}

/// Every plugin there is.
pub fn all() -> &'static [&'static dyn Plugin] {
    &[
        &github::GitHubPlugin,
        &forgejo::ForgejoPlugin,
        &calendar::CalendarPlugin,
        &calendar::CalendarLinkPlugin,
        &email::EmailPlugin,
        &ssh::SshPlugin,
    ]
}

pub fn find(id: &str) -> Option<&'static dyn Plugin> {
    all().iter().copied().find(|p| p.id() == id)
}

/// The plugin and its tool that Claude Code calls `mcp__<plugin>__<tool>`.
fn split(name: &str) -> Option<(&'static dyn Plugin, &str)> {
    let (plugin, tool) = name.strip_prefix("mcp__")?.split_once("__")?;
    Some((find(plugin)?, tool))
}

/// The site in `WebFetch(domain:example.org)`: a page a bot with plugins wants
/// to open, as the driver names it (`orc_claude::web`).
fn site(name: &str) -> Option<&str> {
    name.strip_prefix("WebFetch(domain:")?.strip_suffix(')')
}

/// What a call of `name` is about to do, in words.
pub fn describe(name: &str, args: &Value) -> Option<Described> {
    if let Some(site) = site(name) {
        return Some(Described {
            summary: format!("open a web page on {site}"),
            // In full: what is in it reaches the site.
            text: text(args, "url").into(),
        });
    }
    let (plugin, tool) = split(name)?;
    plugin.describe(tool, args)
}

/// Whether `name` is a tool that can never be allowed for good.
pub fn asks_every_time(name: &str) -> bool {
    split(name).is_some_and(|(plugin, tool)| plugin.asks_every_time(tool))
}

/// `GitHub: read issue`, for a step that called `name`.
pub fn label(name: &str) -> Option<String> {
    let (plugin, tool) = split(name)?;
    Some(format!("{}: {}", plugin.name(), tool.replace('_', " ")))
}

/// The start of every one of the plugin's tools' names.
pub fn prefix(plugin: &str) -> String {
    format!("mcp__{plugin}__")
}

/// The names of those of the plugins' tools that only read.
pub fn reading_tools<'a>(plugins: impl Iterator<Item = &'a String>) -> Vec<String> {
    plugins
        .filter_map(|id| find(id))
        .flat_map(|plugin| {
            let reads = plugin.tools().iter().filter(|t| !t.writes);
            reads.map(|t| format!("{}{}", prefix(plugin.id()), t.name))
        })
        .collect()
}

/// A plugin's tools, as MCP lists them.
pub fn listed(plugin: &dyn Plugin) -> Vec<Value> {
    plugin
        .tools()
        .iter()
        .map(|t| {
            let mut listed = tool(t.name, t.description, t.args);
            listed["annotations"] = json!({ "readOnlyHint": !t.writes });
            listed
        })
        .collect()
}

fn text<'a>(settings: &'a Value, id: &str) -> &'a str {
    settings[id].as_str().unwrap_or("").trim()
}

/// Whether two settings are for different accounts or servers.
pub fn moved(plugin: &dyn Plugin, before: &Value, after: &Value) -> bool {
    let mut places = plugin.fields().iter().filter(|f| f.kind == Kind::Address);
    places.any(|f| text(before, f.id) != text(after, f.id))
}

/// What the user filled in, with the secrets `stored` before where they left
/// them empty (the app never has them to send back).
pub fn with_secrets(
    plugin: &dyn Plugin,
    mut given: Value,
    stored: Option<&Value>,
) -> Result<Value, String> {
    let Some(stored) = stored else {
        return Ok(given);
    };
    let moved = moved(plugin, stored, &given);
    for field in plugin.fields().iter().filter(|f| f.kind == Kind::Secret) {
        if !text(&given, field.id).is_empty() || text(stored, field.id).is_empty() {
            continue;
        }
        if moved {
            return Err(format!(
                "{}: fill it in again, as it was for another address.",
                field.label
            ));
        }
        if given.is_object() {
            given[field.id] = stored[field.id].clone();
        }
    }
    Ok(given)
}

/// A plugin as the app shows it; `settings` are the bot's, if it has it.
pub fn view(plugin: &dyn Plugin, settings: Option<&Value>, problem: Option<String>) -> Value {
    let fields: Vec<Value> = plugin
        .fields()
        .iter()
        .map(|f| {
            json!({
                "id": f.id, "label": f.label, "placeholder": f.placeholder, "help": f.help,
                "secret": f.kind == Kind::Secret,
            })
        })
        .collect();
    let mut view = json!({
        "id": plugin.id(),
        "name": plugin.name(),
        "about": plugin.about(),
        "fields": fields,
        "added": settings.is_some(),
    });
    if let Some(settings) = settings {
        let mut settings = settings.clone();
        for field in plugin.fields().iter().filter(|f| f.kind == Kind::Secret) {
            if let Some(shown) = settings.as_object_mut() {
                shown.remove(field.id);
            }
        }
        view["settings"] = settings;
    }
    if let Some(problem) = problem {
        view["problem"] = json!(problem);
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_stays_in_the_daemon() {
        let plugin = &forgejo::ForgejoPlugin;
        let stored = json!({ "server": "https://a.org", "token": "s3cret", "repos": "" });
        let shown = view(plugin, Some(&stored), None);
        assert_eq!(shown["settings"]["server"], "https://a.org");
        assert!(!shown.to_string().contains("s3cret"));

        let given =
            |server: &str, token: &str| json!({ "server": server, "token": token, "repos": "a/b" });
        let kept = with_secrets(plugin, given("https://a.org", ""), Some(&stored)).unwrap();
        assert_eq!(kept["token"], "s3cret");
        assert_eq!(kept["repos"], "a/b");
        let new = with_secrets(plugin, given("https://b.org", "new"), Some(&stored)).unwrap();
        assert_eq!(new["token"], "new");
        assert!(with_secrets(plugin, given("https://b.org", ""), Some(&stored)).is_err());
        assert!(with_secrets(plugin, Value::Null, Some(&stored)).is_err());
    }

    #[test]
    fn another_account_is_another_place() {
        let mail = |address: &str, name: &str| json!({ "address": address, "name": name });
        let plugin = &email::EmailPlugin;
        let kim = mail("kim@a.org", "Kim");
        assert!(!moved(plugin, &kim, &mail("kim@a.org ", "Kim Doe")));
        assert!(moved(plugin, &kim, &mail("work@a.org", "Kim")));
    }

    #[test]
    fn a_page_is_shown_with_its_whole_address() {
        let url = "https://a.org/?d=secret";
        let page = describe("WebFetch(domain:a.org)", &json!({ "url": url })).unwrap();
        assert_eq!(page.summary, "open a web page on a.org");
        assert_eq!(page.text, url);
    }

    #[test]
    fn names_and_tools_fit_together() {
        for plugin in all() {
            let id = plugin.id();
            assert!(
                id.bytes().all(|b| b.is_ascii_lowercase()) && id != "orc",
                "{id}"
            );
            for tool in plugin.tools() {
                let name = format!("{}{}", prefix(id), tool.name);
                assert_eq!(split(&name).unwrap().1, tool.name);
                assert_eq!(
                    plugin.describe(tool.name, &json!({})).is_some(),
                    tool.writes,
                    "{name}: exactly what asks can be put in words"
                );
            }
        }
        assert_eq!(
            label("mcp__github__read_issue").as_deref(),
            Some("GitHub: read issue")
        );
        assert!(label("mcp__orc__remember").is_none());
    }
}
