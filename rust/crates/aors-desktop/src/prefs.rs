//! Layout choices kept across restarts, in `desktop.json` beside the
//! daemon's state (under `~/.ao/rust`, never the OS's app-data folder).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const INSPECTOR_MIN_WIDTH: f32 = 240.0;
pub const INSPECTOR_MAX_WIDTH: f32 = 520.0;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    /// Whether the project sidebar shows (Ctrl+B).
    pub sidebar_open: bool,
    /// Projects whose chats show in the sidebar.
    pub expanded_projects: Vec<String>,
    /// Whether the chat's Details rail shows, and how wide.
    pub inspector_open: bool,
    pub inspector_width: f32,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            sidebar_open: true,
            expanded_projects: Vec::new(),
            inspector_open: true,
            inspector_width: 300.0,
        }
    }
}

impl Prefs {
    pub fn path(home: &Path) -> PathBuf {
        home.join("desktop.json")
    }

    /// Reads the file; a missing or broken one gives the defaults.
    pub fn load(path: &Path) -> Prefs {
        let mut prefs: Prefs = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        prefs.inspector_width = clamp_width(prefs.inspector_width);
        prefs
    }

    /// Writes the file (through a temporary one, so a crash never leaves half a file).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)
    }

    pub fn is_expanded(&self, id: &str) -> bool {
        self.expanded_projects.iter().any(|p| p == id)
    }

    /// Returns whether anything changed.
    pub fn expand(&mut self, id: &str) -> bool {
        if self.is_expanded(id) {
            return false;
        }
        self.expanded_projects.push(id.to_owned());
        true
    }

    pub fn toggle(&mut self, id: &str) {
        if !self.is_expanded(id) {
            self.expanded_projects.push(id.to_owned());
        } else {
            self.expanded_projects.retain(|p| p != id);
        }
    }

    /// Forgets projects that are no longer registered. Returns whether anything changed.
    pub fn keep_only(&mut self, ids: &[&str]) -> bool {
        let before = self.expanded_projects.len();
        self.expanded_projects.retain(|p| ids.contains(&p.as_str()));
        before != self.expanded_projects.len()
    }
}

pub fn clamp_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(INSPECTOR_MIN_WIDTH, INSPECTOR_MAX_WIDTH)
    } else {
        Prefs::default().inspector_width
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = Prefs::path(dir.path());
        assert_eq!(Prefs::load(&path), Prefs::default());
        let mut prefs = Prefs {
            sidebar_open: false,
            inspector_width: 9000.0,
            ..Default::default()
        };
        prefs.toggle("app");
        prefs.save(&path).unwrap();
        let loaded = Prefs::load(&path);
        assert!(!loaded.sidebar_open);
        assert!(loaded.is_expanded("app"));
        assert_eq!(loaded.inspector_width, INSPECTOR_MAX_WIDTH);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Prefs::load(&path), Prefs::default());
    }

    #[test]
    fn expands_toggles_and_forgets_projects() {
        let mut prefs = Prefs::default();
        assert!(prefs.expand("a"));
        assert!(!prefs.expand("a"));
        prefs.toggle("b");
        prefs.toggle("a");
        assert_eq!(prefs.expanded_projects, ["b"]);
        assert!(prefs.keep_only(&["c"]));
        assert!(prefs.expanded_projects.is_empty());
        assert!(!prefs.keep_only(&[]));
    }
}
