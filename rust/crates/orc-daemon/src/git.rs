//! Running `git`.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

/// A probe that takes longer than this is treated as failed.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs `git -C <dir> <args...>` and returns trimmed stdout on success.
/// `None` on a non-zero exit, a missing `git`, or a timeout.
pub async fn output(dir: &Path, args: &[&str]) -> Option<String> {
    run(dir, args, PROBE_TIMEOUT).await.ok()
}

/// Runs `git -C <dir> <args...>` within `timeout`. On failure the error is
/// git's own message (its stderr), or why git could not run.
pub async fn run<S: AsRef<OsStr>>(
    dir: &Path,
    args: &[S],
    timeout: Duration,
) -> Result<String, String> {
    let out = run_raw(dir, args, timeout).await?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// As [`run`], with stdout exactly as git wrote it.
pub async fn run_raw<S: AsRef<OsStr>>(
    dir: &Path,
    args: &[S],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Never wait on a credential or editor prompt.
        .env("GIT_TERMINAL_PROMPT", "0")
        // The repository's hooks run with git's environment.
        .env_remove(orc_acp::TOKEN_ENV)
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // The daemon has no console; without this every git call would flash one.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(err)) => return Err(format!("could not run git: {err}")),
        Err(_) => {
            return Err(format!(
                "git did not finish within {} seconds",
                timeout.as_secs()
            ));
        }
    };
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("git exited with {}", out.status)
        } else {
            stderr
        })
    }
}
