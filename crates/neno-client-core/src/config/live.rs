//! The configuration in effect, reloaded when the file is saved.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{Config, Diagnostic, Invalid, Parsed};

/// Why the config file couldn't be used.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The file exists but couldn't be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The config file.
        path: PathBuf,
        /// What went wrong.
        #[source]
        source: io::Error,
    },
    /// The file has errors.
    #[error("{}, {invalid}", path.display())]
    Invalid {
        /// The config file.
        path: PathBuf,
        /// Every problem in it.
        invalid: Invalid,
    },
}

/// Reads and checks the config file at `path`. A missing file is the
/// default configuration.
pub fn load(path: &Path) -> Result<Parsed, ConfigError> {
    match read(path)? {
        None => Ok(Parsed::default()),
        Some(text) => parse(path, &text),
    }
}

fn read(path: &Path) -> Result<Option<String>, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ConfigError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

fn parse(path: &Path, text: &str) -> Result<Parsed, ConfigError> {
    Config::parse(text).map_err(|invalid| ConfigError::Invalid {
        path: path.to_owned(),
        invalid,
    })
}

/// The configuration in effect, and what went wrong with the file, if
/// anything. [`LiveConfig::reload`] it whenever the file may have changed
/// (a [`super::ConfigWatcher`] says when): a good file takes effect, a bad
/// one leaves the last good configuration in effect and is reported by
/// [`LiveConfig::problem`] until it is fixed.
#[derive(Debug)]
pub struct LiveConfig {
    path: PathBuf,
    config: Arc<Config>,
    warnings: Vec<Diagnostic>,
    problem: Option<ConfigError>,
    /// The text last read: `Some(None)` for no file, `None` if the last
    /// read failed.
    last_text: Option<Option<String>>,
}

/// What [`LiveConfig::reload`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reload {
    /// The file is as it was: nothing changed.
    Unchanged,
    /// The file changed and is good: its configuration is in effect now.
    Applied,
    /// The file changed but can't be used: the last good configuration
    /// stays in effect, and [`LiveConfig::problem`] says why.
    Rejected,
}

impl LiveConfig {
    /// Loads the config file at `path`. If it can't be used, the defaults
    /// are in effect and [`LiveConfig::problem`] says why.
    pub fn load(path: impl Into<PathBuf>) -> LiveConfig {
        let mut live = LiveConfig {
            path: path.into(),
            config: Arc::new(Config::default()),
            warnings: Vec::new(),
            problem: None,
            last_text: None,
        };
        live.reload();
        live
    }

    /// Reads the file again, and takes it into effect if it changed and is
    /// good.
    pub fn reload(&mut self) -> Reload {
        let text = match read(&self.path) {
            Ok(text) => text,
            Err(error) => {
                self.problem = Some(error);
                self.last_text = None;
                return Reload::Rejected;
            }
        };
        if self.last_text.as_ref() == Some(&text) {
            return Reload::Unchanged;
        }
        let parsed = match &text {
            None => Ok(Parsed::default()),
            Some(text) => parse(&self.path, text),
        };
        self.last_text = Some(text);
        match parsed {
            Ok(parsed) => {
                self.config = Arc::new(parsed.config);
                self.warnings = parsed.warnings;
                self.problem = None;
                Reload::Applied
            }
            Err(error) => {
                self.problem = Some(error);
                Reload::Rejected
            }
        }
    }

    /// The config file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The configuration in effect: the file's, the last good one, or the
    /// defaults.
    pub fn config(&self) -> &Arc<Config> {
        &self.config
    }

    /// Why the file as it is now can't be used, for the window to show.
    /// `None` when it is in effect.
    pub fn problem(&self) -> Option<&ConfigError> {
        self.problem.as_ref()
    }

    /// The warnings about the configuration in effect.
    pub fn warnings(&self) -> &[Diagnostic] {
        &self.warnings
    }
}
