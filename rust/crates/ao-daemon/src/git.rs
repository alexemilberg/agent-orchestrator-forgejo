//! Running `git` for read-only repository probes.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

/// A probe that takes longer than this is treated as failed.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs `git -C <dir> <args...>` and returns trimmed stdout on success.
/// `None` on a non-zero exit, a missing `git`, or a timeout.
pub async fn output(dir: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // Never wait on a credential or editor prompt.
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // The daemon has no console; without this every git call would flash one.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = tokio::time::timeout(PROBE_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
