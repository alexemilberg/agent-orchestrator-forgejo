//! The Rust port of the Agent Orchestrator daemon.
//!
//! A loopback HTTP server with health probes, a token-guarded
//! `/api/v1` (projects, the change stream), a run file and single-instance
//! locking, over SQLite (`ao-store`). See `rust/README.md`
//! for the phase plan.

pub mod auth;
pub mod envelope;
pub mod events;
mod git;
pub mod paths;
pub mod projects;
pub mod router;
pub mod runfile;
pub mod server;

/// This build's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
