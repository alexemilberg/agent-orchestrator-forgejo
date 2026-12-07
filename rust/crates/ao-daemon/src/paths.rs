//! Where the Rust daemon keeps its state.
//!
//! Everything lives under one home directory, `~/.ao/rust` by default, so the
//! Rust port never touches the Go daemon's `~/.ao/data` or `~/.ao/running.json`.
//! `AORS_HOME` moves the whole tree (tests, a dev desktop app, a second
//! checkout). The variable deliberately does not reuse `AO_DATA_DIR`: a shell
//! that has it set for the Go daemon must not point the Rust daemon at the same
//! database.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// Environment variable that overrides the daemon home directory.
pub const HOME_ENV: &str = "AORS_HOME";

/// Resolved locations of the daemon's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// Root of all Rust-daemon state.
    pub home: PathBuf,
    /// Durable data: the SQLite database and anything stored beside it.
    pub data_dir: PathBuf,
    /// The PID + port + token handshake file of the running daemon.
    pub run_file: PathBuf,
    /// Log files.
    pub log_dir: PathBuf,
}

impl Paths {
    /// Builds the layout under an explicit home directory.
    pub fn under(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        Self {
            data_dir: home.join("data"),
            run_file: home.join("running.json"),
            log_dir: home.join("logs"),
            home,
        }
    }

    /// Resolves the layout from the process environment.
    pub fn from_env() -> Result<Self> {
        Self::resolve(
            |key| std::env::var_os(key).map(PathBuf::from),
            std::env::home_dir(),
        )
    }

    /// Resolves the layout from an environment lookup and the user's home
    /// directory. Split out from [`Paths::from_env`] so tests need not touch
    /// the real environment.
    pub fn resolve(
        env: impl Fn(&str) -> Option<PathBuf>,
        user_home: Option<PathBuf>,
    ) -> Result<Self> {
        if let Some(home) = env(HOME_ENV).filter(|p| !p.as_os_str().is_empty()) {
            if !home.is_absolute() {
                bail!(
                    "{HOME_ENV} must be an absolute path, got {}",
                    home.display()
                );
            }
            return Ok(Self::under(home));
        }
        let user_home =
            user_home.context("cannot find the user's home directory; set AORS_HOME")?;
        Ok(Self::under(default_home(&user_home)))
    }

    /// Creates the directories the daemon writes into.
    pub fn create_dirs(&self) -> Result<()> {
        for dir in [&self.home, &self.data_dir, &self.log_dir] {
            std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        }
        Ok(())
    }
}

/// `~/.ao/rust`: inside the AO home, beside the Go daemon's state.
pub fn default_home(user_home: &Path) -> PathBuf {
    user_home.join(".ao").join("rust")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs(p: &str) -> PathBuf {
        // An absolute path on every platform the tests run on.
        std::env::temp_dir().join(p)
    }

    #[test]
    fn defaults_under_ao_rust() {
        let user = abs("user");
        let paths = Paths::resolve(|_| None, Some(user.clone())).unwrap();
        assert_eq!(paths.home, user.join(".ao").join("rust"));
        assert_eq!(paths.data_dir, paths.home.join("data"));
        assert_eq!(paths.run_file, paths.home.join("running.json"));
        assert_eq!(paths.log_dir, paths.home.join("logs"));
    }

    #[test]
    fn env_override_wins() {
        let custom = abs("custom-home");
        let lookup = |key: &str| (key == HOME_ENV).then(|| custom.clone());
        let paths = Paths::resolve(lookup, Some(abs("user"))).unwrap();
        assert_eq!(paths.home, custom);
    }

    #[test]
    fn empty_override_falls_back_to_default() {
        let user = abs("user");
        let paths = Paths::resolve(|_| Some(PathBuf::new()), Some(user.clone())).unwrap();
        assert_eq!(paths.home, default_home(&user));
    }

    #[test]
    fn relative_override_is_rejected() {
        let err = Paths::resolve(|_| Some(PathBuf::from("relative/home")), None).unwrap_err();
        assert!(err.to_string().contains("absolute"), "{err}");
    }

    #[test]
    fn missing_home_is_an_error() {
        assert!(Paths::resolve(|_| None, None).is_err());
    }
}
