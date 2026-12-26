//! An Agent Client Protocol (ACP) agent for Claude Code, built on Claude
//! Code's own headless protocol (`claude -p --input-format stream-json
//! --output-format stream-json`) and the stdio control messages the official
//! Agent SDKs use. It stands in for the Node `claude-agent-acp` adapter, so
//! orc needs no Node runtime to chat with Claude Code.
//!
//! Run it with `orcd claude-acp`: ACP on stdin and stdout, Claude Code's
//! stderr passed through on stderr. Claude Code is `CLAUDE_CODE_EXECUTABLE`,
//! else `claude` on `PATH`, else `~/.local/bin/claude`; its login is the
//! user's own.
//!
//! - [`cli`]: one Claude Code process and its control protocol;
//! - [`convert`] and [`tools`]: its messages as ACP `session/update`s, in the
//!   shapes `claude-agent-acp` sends;
//! - [`agent`]: the ACP side (`initialize`, `session/new`, `session/resume`,
//!   `session/prompt`, `session/cancel`, `session/request_permission`).

pub mod agent;
pub mod background;
pub mod cli;
pub mod convert;
pub mod fence;
pub mod settings;
pub mod tools;
pub mod transcript;
pub mod web;

pub use agent::{Config, run};

/// Serves ACP on this process's stdin and stdout.
pub async fn run_stdio() -> std::io::Result<()> {
    run(tokio::io::stdin(), tokio::io::stdout(), Config::from_env()).await
}
