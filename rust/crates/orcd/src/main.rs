//! `orcd`: the Rust port's daemon and CLI.
//!
//! ```text
//! orcd serve [--port N] [--listen ADDR] [--allow-insecure-http] [--exit-on-stdin-close]
//!                                                  run the daemon
//! orcd status                                      is a daemon running?
//! orcd token create <name> | list | revoke <name>  device tokens for other computers
//! orcd version
//! orcd claude-acp                                  Claude Code as an ACP agent on stdio
//! orcd mcp                                         orc's tools for a chat's agent (MCP on stdio)
//! orcd move-home                                   move state from ~/.ao/rust to ~/.orc
//! ```
//!
//! Environment: `ORC_HOME` (state directory, default `~/.orc`),
//! `ORC_PORT` (default 3301), `ORC_LISTEN` (address to bind, default
//! 127.0.0.1), `ORC_ALLOW_INSECURE_HTTP` (allow a non-loopback address),
//! `ORC_TOKEN` (bearer token for `serve`; read from the environment so it
//! never shows up in a process listing), `RUST_LOG` (log filter, default
//! `info`).

use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use orc_daemon::device_tokens;
use orc_daemon::paths::Paths;
use orc_daemon::runfile;
use orc_daemon::server::{self, DEFAULT_PORT, ServeOptions};

mod mcp;
mod move_home;

/// Environment variable holding the token for `orcd serve`; the daemon keeps
/// it out of every process it starts.
use orc_daemon::auth::TOKEN_ENV;

/// `orcd status` exit code when no daemon is running.
const EXIT_NOT_RUNNING: u8 = 3;

#[derive(Parser)]
#[command(name = "orcd", version, about = "orc daemon and CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon in the foreground.
    Serve(ServeArgs),
    /// Report whether a daemon is running.
    Status,
    /// Device tokens: one per computer that reaches this daemon from
    /// elsewhere. Works whether the daemon is running or not.
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
    /// Print the version.
    Version,
    /// Serve Claude Code as an ACP agent on stdin and stdout (what the
    /// daemon runs for a Claude Code chat).
    ClaudeAcp,
    /// Serve orc's tools to a chat's agent as an MCP server on stdin and
    /// stdout (what the daemon has the agent start).
    Mcp,
    /// Move orc's state from `~/.ao/rust`, where earlier builds kept it, to
    /// `~/.orc`. Does nothing once moved; refuses while orc is running.
    MoveHome,
}

#[derive(Args)]
struct ServeArgs {
    /// Port to listen on; 0 picks a free one.
    #[arg(long, env = "ORC_PORT", default_value_t = DEFAULT_PORT)]
    port: u16,
    /// Address to listen on: an IP (`0.0.0.0`, `192.168.1.50`, `::`), or an
    /// IP and port (`0.0.0.0:3301`), whose port then wins over `--port`.
    /// Default 127.0.0.1. Any address other computers can reach also needs
    /// `--allow-insecure-http`.
    #[arg(long, env = "ORC_LISTEN", value_parser = parse_listen)]
    listen: Option<Listen>,
    /// Allow listening beyond this computer. The daemon speaks plain HTTP:
    /// use it on a trusted network, or behind a VPN or a TLS reverse proxy.
    #[arg(
        long,
        env = "ORC_ALLOW_INSECURE_HTTP",
        // `1`, `true`, `yes` or `on` from the environment (clap alone takes
        // only `true` or `false`).
        value_parser = clap::builder::BoolishValueParser::new()
    )]
    allow_insecure_http: bool,
    /// Stop when stdin closes. For a supervising app that spawns the
    /// daemon with a stdin pipe, so the daemon never outlives it.
    #[arg(long)]
    exit_on_stdin_close: bool,
}

/// `--listen`: an address, with or without a port.
#[derive(Debug, Clone, Copy)]
struct Listen {
    host: IpAddr,
    port: Option<u16>,
}

fn parse_listen(raw: &str) -> Result<Listen, String> {
    let raw = raw.trim();
    if let Ok(addr) = raw.parse::<SocketAddr>() {
        return Ok(Listen {
            host: addr.ip(),
            port: Some(addr.port()),
        });
    }
    // `[::]` without a port.
    let bare = raw
        .strip_prefix('[')
        .and_then(|r| r.strip_suffix(']'))
        .unwrap_or(raw);
    bare.parse::<IpAddr>()
        .map(|host| Listen { host, port: None })
        .map_err(|_| {
            format!("{raw:?} is not an IP address or IP:port (e.g. 0.0.0.0 or 0.0.0.0:3301)")
        })
}

#[derive(Subcommand)]
enum TokenCommand {
    /// Make a token for a computer and print it (once; it is not stored).
    Create {
        /// What to call the computer, e.g. "laptop".
        name: String,
    },
    /// List the device tokens.
    List,
    /// Revoke a computer's token; its next request is refused.
    Revoke {
        /// The name the token was created with (or its id).
        name: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Serve(args) => serve(args),
        Command::Status => status(),
        Command::Token { command } => token(command),
        Command::ClaudeAcp => claude_acp(),
        Command::Mcp => mcp::run(),
        Command::MoveHome => move_home(),
        Command::Version => {
            println!("orcd {}", orc_daemon::VERSION);
            Ok(ExitCode::SUCCESS)
        }
    };
    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("orc: {err:#}");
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

fn serve(args: ServeArgs) -> Result<ExitCode> {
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
        port: args.listen.and_then(|l| l.port).unwrap_or(args.port),
        host: args.listen.map(|l| l.host),
        allow_insecure_http: args.allow_insecure_http,
        token,
        agents: orc_daemon::agent::AgentSettings::from_env(),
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
                "host": info.host,
                "version": info.version,
            });
            let mut stdout = std::io::stdout().lock();
            let _ = writeln!(stdout, "{line}");
            let _ = stdout.flush();
        },
        server::shutdown_signal(args.exit_on_stdin_close),
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn token(command: TokenCommand) -> Result<ExitCode> {
    let paths = Paths::from_env()?;
    let store = server::open_store(&paths)?;
    let rt = runtime()?;
    match command {
        TokenCommand::Create { name } => {
            let (record, token) = rt.block_on(device_tokens::create(&store, &name))?;
            // The token alone on stdout, so it can be piped or captured; the
            // guidance goes to stderr.
            eprintln!(
                "Device token {:?} created. Copy it now; it is not shown again:",
                record.name
            );
            println!("{token}");
            eprintln!("Revoke it with: orcd token revoke {:?}", record.name);
        }
        TokenCommand::List => {
            let tokens = rt.block_on(device_tokens::list(&store))?;
            if tokens.is_empty() {
                println!("no device tokens; make one with `orcd token create <name>`");
            } else {
                let width = tokens
                    .iter()
                    .map(|t| t.name.chars().count())
                    .max()
                    .unwrap_or(0)
                    .max("NAME".len());
                println!("{:<width$}  {:<20}  LAST USED", "NAME", "CREATED");
                for t in tokens {
                    let last = t
                        .last_used_at
                        .map_or_else(|| "never".to_string(), format_time);
                    println!(
                        "{:<width$}  {:<20}  {last}",
                        t.name,
                        format_time(t.created_at)
                    );
                }
            }
        }
        TokenCommand::Revoke { name } => match rt.block_on(device_tokens::revoke(&store, &name))? {
            Some(record) => println!("revoked device token {:?}", record.name),
            None => {
                eprintln!("orc: no device token named {name:?}");
                return Ok(ExitCode::FAILURE);
            }
        },
    }
    Ok(ExitCode::SUCCESS)
}

fn format_time(at: chrono::DateTime<chrono::Utc>) -> String {
    at.format("%Y-%m-%d %H:%M UTC").to_string()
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
        .block_on(orc_claude::run_stdio())
        .context("serve ACP")?;
    Ok(ExitCode::SUCCESS)
}

fn move_home() -> Result<ExitCode> {
    let user_home = std::env::home_dir().context("cannot find the user's home directory")?;
    let from = move_home::earlier_root(&user_home);
    let to = orc_daemon::paths::default_home(&user_home);
    let projects = orc_claude::transcript::config_dir().map(|c| c.join("projects"));
    match move_home::move_home(&from, &to, projects.as_deref())? {
        None => println!("nothing to move"),
        Some(moved) => println!(
            "moved {} to {}: {} chats, {} worktrees, {} Claude Code transcript folders",
            from.display(),
            to.display(),
            moved.chats,
            moved.worktrees,
            moved.transcripts
        ),
    }
    Ok(ExitCode::SUCCESS)
}

fn status() -> Result<ExitCode> {
    let paths = Paths::from_env()?;
    let Some(info) = runfile::read(&paths.run_file)? else {
        println!("orcd is not running ({})", paths.home.display());
        return Ok(ExitCode::from(EXIT_NOT_RUNNING));
    };

    let health = runtime()?.block_on(async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .build()?;
        let url = format!("http://{}/healthz", info.local_addr());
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
            let listening = match info.host {
                Some(host) if !host.is_loopback() => {
                    format!(", listening on {}", SocketAddr::new(host, info.port))
                }
                _ => String::new(),
            };
            println!(
                "orcd {} is running: pid {}, http://{}{listening}, home {}",
                info.version,
                info.pid,
                info.local_addr(),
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
