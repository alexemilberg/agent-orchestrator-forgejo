//! Which files a bot may touch: its own folder, and for reading also the
//! files the user attached. Its file tools come by here before they run (see
//! `agent::Session::hooks`), whatever the user's own settings allow.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// The tools [`allows`] judges, as a hook matcher.
pub const FILE_TOOLS: &str = "Read|Write|Edit|Glob|Grep";

pub fn is_file_tool(tool: &str) -> bool {
    FILE_TOOLS.split('|').any(|t| t == tool)
}

/// Whether a file tool stays inside. `home` is the bot's folder, `files` the
/// attached ones. Any other tool is not a file tool, so not allowed here.
pub fn allows(tool: &str, input: &Value, home: &Path, files: Option<&Path>) -> bool {
    let text = |key: &str| input[key].as_str().filter(|p| !p.is_empty());
    let readable =
        |path: &str| within(path, home, home) || files.is_some_and(|dir| within(path, home, dir));
    match tool {
        "Write" | "Edit" => text("file_path").is_some_and(|p| within(p, home, home)),
        "Read" => text("file_path").is_some_and(readable),
        // Without a path they search the working folder, which is `home`. A
        // Glob pattern can name a place of its own.
        "Glob" => text("path").is_none_or(readable) && text("pattern").is_some_and(stays_below),
        "Grep" => text("path").is_none_or(readable),
        _ => false,
    }
}

/// Whether Claude Code opens `path` as it is written. It leaves out space
/// around a path (as JavaScript's `trim` does, so a byte order mark too) and
/// takes a `~` in front for the user's own folder: `~/.ssh` looks like a name
/// in the bot's folder, but is not opened there.
fn is_literal(path: &str) -> bool {
    let space = |c: char| c.is_whitespace() || c == '\u{feff}';
    !path.starts_with(space) && !path.ends_with(space) && !path.starts_with('~')
}

/// Whether a Glob pattern only looks below the folder it starts in.
fn stays_below(pattern: &str) -> bool {
    let rooted = pattern.starts_with(['/', '\\']) || pattern.as_bytes().get(1) == Some(&b':');
    !rooted && is_literal(pattern) && !pattern.contains("..")
}

/// Whether `path` (as the agent wrote it; relative to `home`) is `dir` or
/// below it, also once links are followed. It need not exist yet. The names
/// are compared first, so a path elsewhere (a network share, say) is not even
/// looked up.
fn within(path: &str, home: &Path, dir: &Path) -> bool {
    if !is_literal(path) {
        return false;
    }
    let path = home.join(path);
    if path.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    let Ok(real) = dir.canonicalize() else {
        return false;
    };
    // Claude Code can name the folder as the system resolves it.
    if !path.starts_with(dir) && !path.starts_with(&real) && !path.starts_with(plain(&real)) {
        return false;
    }
    // A new file has no real path yet: its nearest folder that exists does.
    let mut existing: &Path = &path;
    loop {
        if existing.symlink_metadata().is_ok() {
            // A link to nowhere exists but has no real path: refused.
            return existing.canonicalize().is_ok_and(|p| p.starts_with(&real));
        }
        match existing.parent() {
            Some(parent) => existing = parent,
            None => return false,
        }
    }
}

/// A Windows path without the `\\?\` that `canonicalize` puts in front.
fn plain(path: &Path) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_bot_keeps_to_its_folder() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("bot-1");
        let files = root.path().join("files");
        let other = root.path().join("bot-10");
        for dir in [&home, &files, &other] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("a.txt"), "a").unwrap();
        }
        let allowed = |tool: &str, input: Value| allows(tool, &input, &home, Some(&files));
        let at = |dir: &Path, name: &str| dir.join(name).display().to_string();

        for tool in ["Read", "Write", "Edit"] {
            assert!(
                allowed(tool, json!({ "file_path": at(&home, "a.txt") })),
                "{tool}"
            );
            assert!(allowed(tool, json!({ "file_path": "a.txt" })), "{tool}");
            for outside in [
                at(&other, "a.txt"),
                at(root.path(), "new.txt"),
                at(&home, "../bot-10/a.txt"),
                "../bot-10/a.txt".into(),
                "/etc/passwd".into(),
                String::new(),
            ] {
                assert!(
                    !allowed(tool, json!({ "file_path": outside })),
                    "{tool} {outside}"
                );
            }
            assert!(!allowed(tool, json!({})), "{tool} without a path");
        }
        // New files, also in folders that are not there yet.
        assert!(allowed(
            "Write",
            json!({ "file_path": at(&home, "notes/new/b.md") })
        ));
        // Attached files are for reading.
        assert!(allowed("Read", json!({ "file_path": at(&files, "a.txt") })));
        assert!(!allowed(
            "Write",
            json!({ "file_path": at(&files, "a.txt") })
        ));

        assert!(allowed("Glob", json!({ "pattern": "**/*.md" })));
        assert!(allowed(
            "Glob",
            json!({ "pattern": "*.md", "path": at(&files, "") })
        ));
        for pattern in [
            "../*",
            "/etc/*",
            " /etc/*",
            "\u{feff}/etc/*",
            "C:/Users/*",
            "~/*",
            " ~/*",
            "a/../../b",
        ] {
            assert!(!allowed("Glob", json!({ "pattern": pattern })), "{pattern}");
        }
        assert!(!allowed(
            "Glob",
            json!({ "pattern": "*", "path": at(&other, "") })
        ));
        assert!(allowed("Grep", json!({ "pattern": "../x" })));
        assert!(!allowed(
            "Grep",
            json!({ "pattern": "x", "path": at(&other, "") })
        ));
        // What Claude Code reads as another place than the name says.
        for place in [
            "~",
            "~/.ssh",
            "~\\.ssh",
            " ~/.ssh",
            "\u{feff}~/.ssh",
            "a.txt ",
        ] {
            for (tool, key) in [
                ("Read", "file_path"),
                ("Write", "file_path"),
                ("Edit", "file_path"),
                ("Glob", "path"),
                ("Grep", "path"),
            ] {
                let mut input = json!({ "pattern": "*" });
                input[key] = json!(place);
                assert!(!allowed(tool, input), "{tool} {place:?}");
            }
        }
        assert!(allowed("Read", json!({ "file_path": "notes/~a.md" })));
        assert!(!allowed("Bash", json!({ "command": "ls" })));
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_folder_are_refused() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("bot-1");
        std::fs::create_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(root.path(), home.join("out")).unwrap();
        std::os::unix::fs::symlink(root.path().join("nowhere"), home.join("gone")).unwrap();
        for path in ["out/new.txt", "gone"] {
            assert!(
                !allows("Write", &json!({ "file_path": path }), &home, None),
                "{path}"
            );
        }
    }
}
