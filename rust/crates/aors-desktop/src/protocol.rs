//! Pure helpers for supervising `aors`: no processes, no sockets, so they are
//! unit-tested directly.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadyLine {
    pub pid: u32,
    pub port: u16,
    pub version: String,
}

/// Parses the `{"event":"ready",...}` line `aors serve` prints on stdout.
pub fn parse_ready_line(line: &str) -> Option<ReadyLine> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let object = value.as_object()?;
    if object.get("event")?.as_str()? != "ready" {
        return None;
    }
    let pid = u32::try_from(object.get("pid")?.as_u64()?).ok()?;
    let port = object.get("port")?.as_u64()?;
    if port == 0 || port > 65535 {
        return None;
    }
    let version = object
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_owned();
    Some(ReadyLine {
        pid,
        port: port as u16,
        version,
    })
}

pub fn daemon_binary_name() -> &'static str {
    if cfg!(windows) { "aors.exe" } else { "aors" }
}

/// Where to find `aors`: `AORS_BIN` when set (and then only there), else
/// beside this app's own executable, which is where `cargo build` and a
/// packaged app both put it.
pub fn resolve_daemon_binary(
    explicit: Option<&str>,
    app_exe: Option<&Path>,
    exists: impl Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    if let Some(explicit) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        let path = PathBuf::from(explicit);
        return if exists(&path) {
            Ok(path)
        } else {
            Err(format!(
                "AORS_BIN points at {explicit}, which does not exist"
            ))
        };
    }
    let Some(dir) = app_exe.and_then(Path::parent) else {
        return Err("The app could not tell where it is installed. Set AORS_BIN.".into());
    };
    let candidate = dir.join(daemon_binary_name());
    if exists(&candidate) {
        Ok(candidate)
    } else {
        Err(format!(
            "No aors build found beside the app ({}). Run `cargo build` in rust/, or set AORS_BIN.",
            candidate.display()
        ))
    }
}

/// The daemon home for this app. Debug builds get their own home under the
/// same root, so a development run never collides with a daemon started by
/// hand on the default `~/.ao/rust`. `AORS_HOME` overrides both.
pub fn resolve_daemon_home(explicit: Option<&str>, home_dir: &Path, release: bool) -> PathBuf {
    if let Some(explicit) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(explicit);
    }
    let root = home_dir.join(".ao").join("rust");
    if release { root } else { root.join("dev") }
}

/// Keeps the last `max` lines of a stream, for showing why a daemon failed.
#[derive(Debug)]
pub struct LineTail {
    lines: VecDeque<String>,
    partial: String,
    max: usize,
}

impl LineTail {
    pub fn new(max: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            partial: String::new(),
            max,
        }
    }

    pub fn push(&mut self, chunk: &str) {
        self.partial.push_str(chunk);
        while let Some(newline) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=newline).collect();
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                continue;
            }
            self.lines.push_back(line.to_owned());
            if self.lines.len() > self.max {
                self.lines.pop_front();
            }
        }
    }

    pub fn text(&self) -> String {
        let mut all: Vec<&str> = self.lines.iter().map(String::as_str).collect();
        if !self.partial.is_empty() {
            all.push(&self.partial);
        }
        let skip = all.len().saturating_sub(self.max);
        all[skip..].join("\n")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SseFrame {
    pub id: Option<String>,
    pub event: Option<String>,
    pub data: String,
}

/// Incremental Server-Sent Events parser (the subset the daemon sends):
/// `id`, `event` and `data` fields, `:` comments, frames ended by a blank
/// line, LF or CRLF line endings, chunks split anywhere (even inside a
/// UTF-8 sequence).
#[derive(Debug, Default)]
pub struct SseParser {
    buffer: Vec<u8>,
    frame: SseFrame,
    has_data: bool,
}

impl SseParser {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseFrame> {
        self.buffer.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(newline) = self.buffer.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.buffer.drain(..=newline).collect();
            let mut line = String::from_utf8_lossy(&raw[..raw.len() - 1]).into_owned();
            if line.ends_with('\r') {
                line.pop();
            }
            if line.is_empty() {
                if self.has_data || self.frame.event.is_some() || self.frame.id.is_some() {
                    out.push(std::mem::take(&mut self.frame));
                }
                self.frame = SseFrame::default();
                self.has_data = false;
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            let (field, value) = match line.find(':') {
                Some(colon) => {
                    let value = &line[colon + 1..];
                    (&line[..colon], value.strip_prefix(' ').unwrap_or(value))
                }
                None => (line.as_str(), ""),
            };
            match field {
                "data" => {
                    if self.has_data {
                        self.frame.data.push('\n');
                    }
                    self.frame.data.push_str(value);
                    self.has_data = true;
                }
                "event" => self.frame.event = Some(value.to_owned()),
                "id" => self.frame.id = Some(value.to_owned()),
                _ => {}
            }
        }
        out
    }
}

/// Reconnect delay: 0.5 s, doubling, capped at 5 s.
pub fn reconnect_delay(attempt: u32) -> Duration {
    let ms = 500u64.saturating_mul(1u64 << attempt.min(16));
    Duration::from_millis(ms.min(5_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_ready_event() {
        assert_eq!(
            parse_ready_line(
                "{\"event\":\"ready\",\"pid\":12,\"port\":4321,\"version\":\"0.1.0\"}\n"
            ),
            Some(ReadyLine {
                pid: 12,
                port: 4321,
                version: "0.1.0".into()
            })
        );
    }

    #[test]
    fn ignores_other_lines() {
        assert_eq!(parse_ready_line("not json"), None);
        assert_eq!(parse_ready_line("{\"event\":\"log\"}"), None);
        assert_eq!(parse_ready_line("null"), None);
        assert_eq!(
            parse_ready_line("{\"event\":\"ready\",\"pid\":\"12\",\"port\":4321}"),
            None
        );
    }

    #[test]
    fn rejects_impossible_ports() {
        assert_eq!(
            parse_ready_line("{\"event\":\"ready\",\"pid\":1,\"port\":0}"),
            None
        );
        assert_eq!(
            parse_ready_line("{\"event\":\"ready\",\"pid\":1,\"port\":70000}"),
            None
        );
    }

    #[test]
    fn prefers_aors_bin_and_reports_it_missing() {
        let exe = Path::new("/app/aors-desktop");
        assert_eq!(
            resolve_daemon_binary(Some("/x/aors"), Some(exe), |_| true),
            Ok(PathBuf::from("/x/aors"))
        );
        assert!(resolve_daemon_binary(Some("/x/aors"), Some(exe), |_| false).is_err());
    }

    #[test]
    fn finds_the_daemon_beside_the_app() {
        let exe = Path::new("/rust/target/debug/aors-desktop");
        let expected = Path::new("/rust/target/debug").join(daemon_binary_name());
        assert_eq!(
            resolve_daemon_binary(None, Some(exe), |p| p == expected),
            Ok(expected.clone())
        );
        let err = resolve_daemon_binary(Some("  "), Some(exe), |_| false).unwrap_err();
        assert!(err.contains("cargo build"), "{err}");
    }

    #[test]
    fn keeps_the_daemon_home_under_ao_rust() {
        let home = Path::new("/home/me");
        assert_eq!(
            resolve_daemon_home(None, home, true),
            home.join(".ao").join("rust")
        );
        assert_eq!(
            resolve_daemon_home(None, home, false),
            home.join(".ao").join("rust").join("dev")
        );
        assert_eq!(
            resolve_daemon_home(Some("/elsewhere"), home, true),
            PathBuf::from("/elsewhere")
        );
    }

    #[test]
    fn keeps_the_last_lines_across_chunks() {
        let mut tail = LineTail::new(2);
        tail.push("one\ntw");
        tail.push("o\r\nthree\nfou");
        assert_eq!(tail.text(), "three\nfou");
        let mut tail = LineTail::new(5);
        tail.push("\n\na\n\n");
        assert_eq!(tail.text(), "a");
    }

    #[test]
    fn parses_frames_split_across_chunks() {
        let mut p = SseParser::default();
        assert_eq!(p.push(b"id: 1\nevent: project_cre"), vec![]);
        assert_eq!(p.push(b"ated\ndata: {\"seq\":1}\n"), vec![]);
        assert_eq!(
            p.push(b"\n"),
            vec![SseFrame {
                id: Some("1".into()),
                event: Some("project_created".into()),
                data: "{\"seq\":1}".into()
            }]
        );
    }

    #[test]
    fn handles_crlf_comments_multiline_data_and_utf8_splits() {
        let mut p = SseParser::default();
        let frames = p.push(b": hello\r\ndata: a\r\ndata: b\r\n\r\nevent: heartbeat\n\n");
        assert_eq!(
            frames,
            vec![
                SseFrame {
                    id: None,
                    event: None,
                    data: "a\nb".into()
                },
                SseFrame {
                    id: None,
                    event: Some("heartbeat".into()),
                    data: String::new()
                },
            ]
        );
        let text = "data: å\n\n".as_bytes();
        let (head, rest) = text.split_at(7);
        assert_eq!(p.push(head), vec![]);
        assert_eq!(p.push(rest)[0].data, "å");
        assert_eq!(SseParser::default().push(b"\n\n\n"), vec![]);
    }

    #[test]
    fn backs_off_and_caps() {
        assert_eq!(reconnect_delay(0), Duration::from_millis(500));
        assert_eq!(reconnect_delay(1), Duration::from_millis(1000));
        assert_eq!(reconnect_delay(3), Duration::from_millis(4000));
        assert_eq!(reconnect_delay(10), Duration::from_millis(5000));
        assert_eq!(reconnect_delay(u32::MAX), Duration::from_millis(5000));
    }
}
