//! The orc daemon.
//!
//! An HTTP server (loopback unless told otherwise) with health probes, a token-guarded
//! `/api/v1` (projects, chat sessions over ACP, the change stream), a run file and single-instance
//! locking, over SQLite (`orc-store`). See `rust/README.md`
//! for the phase plan.

pub mod accounts;
pub mod agent;
pub mod agent_tools;
pub mod attachments;
pub mod auth;
pub mod bot_memory;
pub mod bot_plugins;
pub mod bot_routines;
pub mod bots;
pub mod chat;
pub mod clone;
pub mod commands;
pub mod device_tokens;
pub mod diff_stats;
pub mod envelope;
pub mod events;
pub mod file_diff;
mod file_text;
pub mod forge;
pub mod fs_dirs;
mod git;
pub mod paths;
pub mod plugins;
pub mod projects;
pub mod pull_requests;
pub mod router;
pub mod runfile;
pub mod schedules;
pub mod sent;
pub mod server;
pub mod sessions;
pub mod settings;
pub mod workspace_git;
pub mod worktree;

/// This build's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
