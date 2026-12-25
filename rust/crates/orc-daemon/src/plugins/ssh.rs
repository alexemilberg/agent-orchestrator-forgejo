//! The user's servers over SSH, through the `ssh` on the daemon's computer
//! and the keys and names (`~/.ssh/config`) the user has set up there. orc
//! keeps no key and no password.
//!
//! The bot looks at a server with commands that are fixed here. Any other
//! command is asked about every single time: "always" would hand over the
//! whole server ([`Plugin::asks_every_time`]).

use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};

use super::repos::{MAX_ANSWER, needed, word};
use super::{Answer, Described, Field, Kind, Plugin, Tool};
use crate::bots::cut;

pub struct SshPlugin;

const TIMEOUT: Duration = Duration::from_secs(120);
/// The most that is read of what a command writes.
const MAX_BYTES: u64 = 200_000;
const MAX_COMMAND: usize = 8_000;
const MAX_SERVERS: usize = 20;
const MAX_LINES: u64 = 500;

/// What a look at a server runs. It changes nothing, and leaves out what the
/// server does not have.
const STATUS: &str = "uname -srm; uptime; echo; df -h -x tmpfs -x devtmpfs -x overlay 2>/dev/null || df -h; \
    echo; free -h 2>/dev/null; echo; systemctl --failed --no-pager --plain 2>/dev/null; echo; \
    docker ps -a --format '{{.Names}}: {{.Status}} ({{.Image}})' 2>/dev/null; true";

const SERVER: (&str, &str, bool) = ("server", "The server, from list_servers.", true);

const RUN: &str = "run_command";

const TOOLS: &[Tool] = &[
    Tool {
        name: "list_servers",
        description: "The user's servers you can use.",
        args: &[],
        writes: false,
    },
    Tool {
        name: "server_status",
        description: "How a server is doing: load, disks, memory, failed services and containers.",
        args: &[SERVER],
        writes: false,
    },
    Tool {
        name: "read_log",
        description: "The latest lines of a service's or a container's log.",
        args: &[
            SERVER,
            ("service", "The systemd service, such as nginx.", false),
            ("container", "Or the Docker container's name.", false),
            (
                "lines",
                "How many lines, 500 at most; 100 if left out.",
                false,
            ),
        ],
        writes: false,
    },
    Tool {
        name: RUN,
        description: "Run a shell command on a server. The user is asked first, every time, and \
            sees the whole command: keep it short and clear, and say before why you need it. It \
            gets no input and has two minutes.",
        args: &[SERVER, ("command", "The command.", true)],
        writes: true,
    },
];

impl Plugin for SshPlugin {
    fn id(&self) -> &'static str {
        "ssh"
    }

    fn name(&self) -> &'static str {
        "Servers"
    }

    fn about(&self) -> &'static str {
        "Look after your servers over SSH: their status and logs. Asks before every other command it runs."
    }

    fn fields(&self) -> &'static [Field] {
        &[Field {
            id: "servers",
            label: "Servers",
            kind: Kind::Text,
            placeholder: "nas, admin@web.example.org",
            help: "Names from the SSH config of the daemon's computer, or user@host. It must get in with a key, and you must have connected once yourself.",
        }]
    }

    fn check(&self, settings: &Value) -> Result<Value, String> {
        let servers: Vec<&str> = word(settings, "servers")
            .split([',', ' ', '\n', '\t'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if servers.is_empty() {
            return Err("Name a server.".into());
        }
        if servers.len() > MAX_SERVERS {
            return Err(format!("Name {MAX_SERVERS} servers at most."));
        }
        if let Some(bad) = servers.iter().find(|s| !is_server(s)) {
            return Err(format!(
                "{bad:?} is not a server such as nas or admin@web.example.org."
            ));
        }
        Ok(json!({ "servers": servers.join(", ") }))
    }

    fn try_out<'a>(&'a self, settings: &'a Value) -> Answer<'a, Result<(), String>> {
        Box::pin(async move {
            let mut tries = tokio::task::JoinSet::new();
            for server in servers(settings) {
                tries.spawn(async move { run(&server, "exit 0").await });
            }
            while let Some(tried) = tries.join_next().await {
                tried.map_err(|e| e.to_string())??;
            }
            Ok(())
        })
    }

    fn tools(&self) -> &'static [Tool] {
        TOOLS
    }

    fn describe(&self, tool: &str, args: &Value) -> Option<Described> {
        (tool == RUN).then(|| Described {
            summary: format!("run a command on {}", word(args, "server").trim()),
            text: word(args, "command").trim().to_string(),
        })
    }

    fn asks_every_time(&self, tool: &str) -> bool {
        tool == RUN
    }

    fn problem(&self) -> Answer<'_, Option<String>> {
        Box::pin(async {
            let found = ssh(&["-V"]).output().await.is_ok();
            (!found).then(|| "The program ssh is missing on this computer.".to_string())
        })
    }

    fn call<'a>(
        &'a self,
        settings: &'a Value,
        tool: &'a str,
        args: &'a Value,
    ) -> Answer<'a, Result<String, String>> {
        Box::pin(async move {
            let all = servers(settings);
            if tool == "list_servers" {
                let lines: Vec<String> = all.iter().map(|s| format!("- {s}")).collect();
                return Ok(lines.join("\n"));
            }
            let command = command(tool, args)?;
            let server = needed(args, "server")?;
            if !all.contains(&server) {
                return Err(format!(
                    "The user has not given you {server:?}. You can use: {}.",
                    all.join(", ")
                ));
            }
            Ok(cut(&run(&server, &command).await?, MAX_ANSWER))
        })
    }
}

fn servers(settings: &Value) -> Vec<String> {
    let servers = word(settings, "servers").split(',').map(str::trim);
    servers
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// `host`, `user@host`, each with `:port` or not; nothing `ssh` could take for
/// one of its options.
fn is_server(text: &str) -> bool {
    let (rest, port) = match text.split_once(':') {
        Some((rest, port)) => (rest, port),
        None => (text, "22"),
    };
    let name = |t: &str| {
        t.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    port.parse::<u16>().is_ok() && rest.splitn(2, '@').all(name)
}

/// The shell command a tool runs.
fn command(tool: &str, args: &Value) -> Result<String, String> {
    match tool {
        "server_status" => Ok(STATUS.into()),
        "read_log" => {
            let given = &args["lines"];
            let lines = match given
                .as_u64()
                .or_else(|| given.as_str()?.trim().parse().ok())
            {
                Some(lines) => lines.clamp(1, MAX_LINES),
                None => 100,
            };
            let name = |key: &str| {
                let name = needed(args, key).ok()?;
                let fine = |b: u8| b.is_ascii_alphanumeric() || b"._-@:".contains(&b);
                let ok = name.bytes().all(fine) && !name.starts_with('-');
                Some(
                    ok.then_some(name)
                        .ok_or(format!("That is no {key}'s name.")),
                )
            };
            match (name("service"), name("container")) {
                (Some(service), None) => Ok(format!(
                    "journalctl -u '{}' -n {lines} --no-pager",
                    service?
                )),
                (None, Some(container)) => {
                    Ok(format!("docker logs --tail {lines} '{}' 2>&1", container?))
                }
                _ => Err("Name either a service or a container.".into()),
            }
        }
        RUN => {
            let command = needed(args, "command")?;
            if command.len() > MAX_COMMAND {
                return Err("That command is too long.".into());
            }
            // What the user reads has to be what runs.
            let hidden = |c: char| {
                (c.is_control() && c != '\n' && c != '\t')
                    || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
            };
            if command.contains(hidden) {
                return Err("The command has characters in it that cannot be seen.".into());
            }
            Ok(command)
        }
        _ => Err(format!("There is no tool {tool}.")),
    }
}

/// What `ssh` is told, for one command on a server: to ask nothing, to trust
/// no server the user has not met, and to lend it nothing of this computer.
fn arguments(server: &str, command: &str) -> Vec<String> {
    let (host, port) = match server.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (server, None),
    };
    let mut args: Vec<String> = Vec::new();
    for option in [
        "BatchMode=yes",
        "ConnectTimeout=15",
        "StrictHostKeyChecking=yes",
        "ForwardAgent=no",
        "ForwardX11=no",
        "ClearAllForwardings=yes",
        "RequestTTY=no",
    ] {
        args.extend(["-o".into(), option.into()]);
    }
    if let Some(port) = port {
        args.extend(["-p".into(), port.into()]);
    }
    args.extend(["--".into(), host.into(), command.into()]);
    args
}

fn ssh<S: AsRef<std::ffi::OsStr>>(args: &[S]) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("ssh");
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove(orc_acp::TOKEN_ENV)
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // As in `git`: no console window for each call.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// The start of what a pipe gives. Closed after that, so that a command that
/// never stops writing ends.
async fn start_of(pipe: Option<impl AsyncRead + Unpin>) -> String {
    let mut bytes = Vec::new();
    if let Some(pipe) = pipe {
        let _ = pipe.take(MAX_BYTES).read_to_end(&mut bytes).await;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

async fn run(server: &str, command: &str) -> Result<String, String> {
    finish(server, ssh(&arguments(server, command))).await
}

async fn finish(server: &str, mut cmd: tokio::process::Command) -> Result<String, String> {
    let mut child = cmd.spawn().map_err(|e| format!("Could not run ssh: {e}"))?;
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let work = async { tokio::join!(start_of(out), start_of(err), child.wait()) };
    let Ok((out, err, status)) = tokio::time::timeout(TIMEOUT, work).await else {
        return Err(format!(
            "It did not finish in two minutes. What it started may still run on {server}."
        ));
    };
    let code = status.map_err(|e| e.to_string())?.code();
    // 255 is ssh's own: it did not get as far as the command, or was cut off.
    if code == Some(255) {
        return Err(refused(server, err.trim()));
    }
    Ok(told(&out, &err, code))
}

fn told(out: &str, err: &str, code: Option<i32>) -> String {
    let mut parts = Vec::new();
    if !out.trim().is_empty() {
        parts.push(out.trim_end().to_string());
    }
    if !err.trim().is_empty() {
        parts.push(format!("Errors:\n{}", err.trim_end()));
    }
    match code {
        Some(0) if parts.is_empty() => parts.push("Done; it wrote nothing.".into()),
        Some(0) => {}
        Some(code) => parts.push(format!("It ended with code {code}.")),
        None => parts.push("It was stopped.".into()),
    }
    parts.join("\n\n")
}

/// Why `ssh` did not get in, for a bot and for the user.
fn refused(server: &str, err: &str) -> String {
    if err.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        return format!(
            "{server} is not the same server as before, or someone is in between. The user has to look into it."
        );
    }
    if err.contains("Host key verification failed") {
        let by_hand = match server.split_once(':') {
            Some((host, port)) => format!("ssh -p {port} {host}"),
            None => format!("ssh {server}"),
        };
        return format!(
            "{server} is not known on this computer yet. Connect once with `{by_hand}` in a terminal and check that it is the right one."
        );
    }
    if err.contains("Permission denied") {
        return format!(
            "{server} does not let this computer in without a password. Set up a key for it, and add the key to the SSH agent if it has a passphrase."
        );
    }
    format!("Could not reach {server}: {}", cut(err, 500))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_names_and_never_options() {
        let check = |text: &str| SshPlugin.check(&json!({ "servers": text }));
        assert_eq!(
            check("nas,admin@web.example.org:2222\n10.0.0.5").unwrap(),
            json!({ "servers": "nas, admin@web.example.org:2222, 10.0.0.5" })
        );
        for bad in [
            "",
            "-oProxyCommand=x",
            "a@-oX",
            "nas;ls",
            "a@b@c",
            "nas:x",
            "$(ls)",
            "@nas",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
        let args = arguments("kim@nas:2222", "ls -l");
        assert_eq!(
            args[args.len() - 5..],
            ["-p", "2222", "--", "kim@nas", "ls -l"]
        );
        assert!(args.contains(&"BatchMode=yes".to_string()));
    }

    #[tokio::test]
    async fn a_bot_keeps_to_its_servers() {
        let settings = json!({ "servers": "nas" });
        let args = json!({ "server": "web", "command": "ls" });
        let refused = SshPlugin.call(&settings, RUN, &args).await.unwrap_err();
        assert!(refused.contains("You can use: nas"), "{refused}");
    }

    #[test]
    fn only_fixed_commands_run_unasked() {
        let log = |args: Value| command("read_log", &args);
        assert_eq!(
            log(json!({ "service": "nginx", "lines": "9999" })).unwrap(),
            "journalctl -u 'nginx' -n 500 --no-pager"
        );
        assert_eq!(
            log(json!({ "container": "web-1" })).unwrap(),
            "docker logs --tail 100 'web-1' 2>&1"
        );
        for bad in [
            json!({}),
            json!({ "service": "a", "container": "b" }),
            json!({ "service": "a'; reboot; '" }),
            json!({ "container": "--help" }),
        ] {
            assert!(log(bad.clone()).is_err(), "{bad}");
        }
        let run = |text: &str| command(RUN, &json!({ "command": text }));
        assert_eq!(run("df -h\nuptime").unwrap(), "df -h\nuptime");
        assert!(run("ls \u{202e}x").is_err());
        assert!(run("ls\rreboot").is_err());
        for tool in TOOLS.iter().filter(|t| t.writes) {
            assert!(SshPlugin.asks_every_time(tool.name));
        }
    }

    #[test]
    fn an_answer_says_how_it_ended() {
        assert_eq!(told("a\n", "", Some(0)), "a");
        assert_eq!(told("", " ", Some(0)), "Done; it wrote nothing.");
        assert_eq!(
            told("a", "no such file", Some(2)),
            "a\n\nErrors:\nno such file\n\nIt ended with code 2."
        );
        let unknown = "Host key verification failed.";
        assert!(refused("nas", unknown).contains("`ssh nas`"));
        assert!(refused("kim@nas:2222", unknown).contains("`ssh -p 2222 kim@nas`"));
        assert!(refused("nas", "kim@nas: Permission denied (publickey).").contains("key"));
    }
}
