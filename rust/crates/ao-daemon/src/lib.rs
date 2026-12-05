//! The Rust port of the Agent Orchestrator daemon.
//!
//! Phase 0: a loopback HTTP server with health probes, a token-guarded
//! `/api/v1`, a run file and single-instance locking. See `rust/README.md`
//! for the phase plan.

pub mod auth;
pub mod envelope;
pub mod paths;
pub mod router;
pub mod runfile;
pub mod server;

/// This build's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
