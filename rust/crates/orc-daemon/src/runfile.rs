//! The run file: how clients find a running daemon.
//!
//! Same idea and field names as the Go daemon's `running.json` (`pid`, `port`,
//! `startedAt`), plus the bearer token. The Go daemon trusts loopback; the
//! Rust daemon requires a token on every API request, so a local client (the
//! `orcd` CLI) reads it from here. The file lives in the user's own home
//! directory and is written owner-only on Unix.

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunInfo {
    pub pid: u32,
    pub port: u16,
    /// The address the daemon bound. Missing (a run file from before it could
    /// bind anything else) means 127.0.0.1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<IpAddr>,
    pub started_at: DateTime<Utc>,
    pub version: String,
    pub token: String,
}

impl RunInfo {
    /// Where a client on this computer reaches the daemon: its bound address,
    /// or loopback when it bound every address.
    pub fn local_addr(&self) -> SocketAddr {
        let host = match self.host {
            None => IpAddr::V4(Ipv4Addr::LOCALHOST),
            Some(IpAddr::V4(ip)) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            Some(IpAddr::V6(ip)) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
            Some(ip) => ip,
        };
        SocketAddr::new(host, self.port)
    }
}

/// Writes the run file atomically: a temp file in the same directory, then a
/// rename over the old file, so a reader never sees a half-written file.
pub fn write(path: &Path, info: &RunInfo) -> Result<()> {
    let dir = path.parent().context("run file has no parent directory")?;
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;

    let mut data = serde_json::to_vec_pretty(info).context("encode run file")?;
    data.push(b'\n');

    let tmp = dir.join(format!(".running-{}.json.tmp", std::process::id()));
    {
        let mut file = open_private(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        file.write_all(&data).context("write run file")?;
        file.sync_all().context("flush run file")?;
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("replace {}", path.display()));
    }
    Ok(())
}

/// Reads the run file. A missing file means no daemon: `Ok(None)`.
pub fn read(path: &Path) -> Result<Option<RunInfo>> {
    match std::fs::read(path) {
        Ok(data) => {
            let info = serde_json::from_slice(&data)
                .with_context(|| format!("parse {}", path.display()))?;
            Ok(Some(info))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("read {}", path.display())),
    }
}

/// Removes the run file only if it still names `pid`, so a daemon shutting
/// down never deletes the file of a newer daemon that replaced it.
pub fn remove_if_owned(path: &Path, pid: u32) -> Result<()> {
    match read(path) {
        Ok(Some(info)) if info.pid == pid => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err).with_context(|| format!("remove {}", path.display())),
        },
        Ok(_) => Ok(()),
        // An unreadable file is not ours to judge; leave it.
        Err(_) => Ok(()),
    }
}

#[cfg(unix)]
fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    // The home directory's ACL already limits access to the user.
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(pid: u32) -> RunInfo {
        RunInfo {
            pid,
            port: 4242,
            host: None,
            started_at: DateTime::parse_from_rfc3339("2026-12-05T10:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            version: "0.1.0".into(),
            token: "secret".into(),
        }
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("running.json");
        write(&path, &sample(7)).unwrap();
        assert_eq!(read(&path).unwrap(), Some(sample(7)));
    }

    #[test]
    fn uses_go_compatible_field_names() {
        let json = serde_json::to_value(sample(7)).unwrap();
        for key in ["pid", "port", "startedAt", "version", "token"] {
            assert!(json.get(key).is_some(), "missing {key} in {json}");
        }
    }

    #[test]
    fn local_addr_follows_the_bound_host() {
        let mut info = sample(7);
        assert_eq!(info.local_addr().to_string(), "127.0.0.1:4242");
        info.host = Some("0.0.0.0".parse().unwrap());
        assert_eq!(info.local_addr().to_string(), "127.0.0.1:4242");
        info.host = Some("::".parse().unwrap());
        assert_eq!(info.local_addr().to_string(), "[::1]:4242");
        info.host = Some("192.168.1.50".parse().unwrap());
        assert_eq!(info.local_addr().to_string(), "192.168.1.50:4242");
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["host"], "192.168.1.50");
    }

    #[test]
    fn a_run_file_without_host_reads_as_loopback() {
        let raw = r#"{"pid":1,"port":3301,"startedAt":"2026-12-05T10:00:00Z","version":"0.1.0","token":"t"}"#;
        let info: RunInfo = serde_json::from_str(raw).unwrap();
        assert_eq!(info.host, None);
        assert_eq!(info.local_addr().to_string(), "127.0.0.1:3301");
    }

    #[test]
    fn missing_file_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(&dir.path().join("running.json")).unwrap(), None);
    }

    #[test]
    fn overwrite_replaces_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("running.json");
        write(&path, &sample(1)).unwrap();
        write(&path, &sample(2)).unwrap();
        assert_eq!(read(&path).unwrap().unwrap().pid, 2);
    }

    #[test]
    fn remove_if_owned_keeps_another_daemons_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("running.json");
        write(&path, &sample(2)).unwrap();
        remove_if_owned(&path, 1).unwrap();
        assert!(path.exists());
        remove_if_owned(&path, 2).unwrap();
        assert!(!path.exists());
        // Removing again is not an error.
        remove_if_owned(&path, 2).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("running.json");
        write(&path, &sample(1)).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
