//! `aors`: the Rust port's daemon and CLI.
//!
//! ```text
//! aors serve [--port N] [--exit-on-stdin-close]   run the daemon
//! aors status                                      is a daemon running?
//! aors version
//! aors claude-acp                                  Claude Code as an ACP agent on stdio
//! ```
//!
//! Environment: `AORS_HOME` (state directory, default `~/.ao/rust`),
//! `AORS_PORT` (default 3301), `AORS_TOKEN` (bearer token for `serve`; read
//! from the environment so it never shows up in a process listing),
//! `RUST_LOG` (log filter, default `info`).

use std::io::Write;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use ao_daemon::paths::Paths;
use ao_daemon::runfile;
use ao_daemon::server::{self, DEFAULT_PORT, ServeOptions};
use clap::{Parser, Subcommand};

/// Environment variable holding the token for `aors serve`.
const TOKEN_ENV: &str = "AORS_TOKEN";

/// `aors status` exit code when no daemon is running.
const EXIT_NOT_RUNNING: u8 = 3;

#[derive(Parser)]
#[command(name = "aors", version, about = "Agent Orchestrator, Rust port")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon in the foreground.
    Serve {
        /// Port on 127.0.0.1; 0 picks a free one.
        #[arg(long, env = "AORS_PORT", default_value_t = DEFAULT_PORT)]
        port: u16,
        /// Stop when stdin closes. For a supervising app that spawns the
        /// daemon with a stdin pipe, so the daemon never outlives it.
        #[arg(long)]
        exit_on_stdin_close: bool,
    },
    /// Report whether a daemon is running.
    Status,
    /// Print the version.
    Version,
    /// Serve Claude Code as an ACP agent on stdin and stdout (what the
    /// daemon runs for a Claude Code chat).
    ClaudeAcp,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Serve {
            port,
            exit_on_stdin_close,
        } => serve(port, exit_on_stdin_close),
        Command::Status => status(),
        Command::ClaudeAcp => claude_acp(),
        Command::Version => {
            println!("aors {}", ao_daemon::VERSION);
            Ok(ExitCode::SUCCESS)
        }
    };
    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("aors: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("start async runtime")
}

fn serve(port: u16, exit_on_stdin_close: bool) -> Result<ExitCode> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        // No colour codes when a supervisor captures stderr into a log.
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let paths = Paths::from_env()?;
    let token = std::env::var(TOKEN_ENV).ok().filter(|t| !t.is_empty());
    let opts = ServeOptions {
        port,
        token,
        agents: ao_daemon::agent::AgentSettings::from_env(),
    };

    runtime()?.block_on(server::serve(
        &paths,
        opts,
        |info| {
            // One machine-readable line on stdout, for a supervisor waiting on
            // the port. Logs go to stderr. The token is never printed.
            let line = serde_json::json!({
                "event": "ready",
                "pid": info.pid,
                "port": info.port,
                "version": info.version,
            });
            let mut stdout = std::io::stdout().lock();
            let _ = writeln!(stdout, "{line}");
            let _ = stdout.flush();
        },
        server::shutdown_signal(exit_on_stdin_close),
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn claude_acp() -> Result<ExitCode> {
    // stdout carries the protocol; logs go to stderr, where the daemon keeps
    // the last lines for its error messages.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();
    runtime()?
        .block_on(ao_claude::run_stdio())
        .context("serve ACP")?;
    Ok(ExitCode::SUCCESS)
}

fn status() -> Result<ExitCode> {
    let paths = Paths::from_env()?;
    let Some(info) = runfile::read(&paths.run_file)? else {
        println!("aors is not running ({})", paths.home.display());
        return Ok(ExitCode::from(EXIT_NOT_RUNNING));
    };

    let health = runtime()?.block_on(async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .build()?;
        let url = format!("http://127.0.0.1:{}/healthz", info.port);
        let body: serde_json::Value = client
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        anyhow::Ok(body)
    });

    match health {
        Ok(body) if body["pid"] == info.pid => {
            println!(
                "aors {} is running: pid {}, http://127.0.0.1:{}, home {}",
                info.version,
                info.pid,
                info.port,
                paths.home.display()
            );
            Ok(ExitCode::SUCCESS)
        }
        Ok(_) => {
            println!(
                "a stale run file names pid {} on port {}, but another process answers there",
                info.pid, info.port
            );
            Ok(ExitCode::from(EXIT_NOT_RUNNING))
        }
        Err(err) => {
            println!(
                "a stale run file names pid {} on port {}, but the daemon does not answer: {err:#}",
                info.pid, info.port
            );
            Ok(ExitCode::from(EXIT_NOT_RUNNING))
        }
    }
}
