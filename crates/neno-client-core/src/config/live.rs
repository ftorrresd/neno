//! The configuration in effect, reloaded when the file is saved.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use neno_theme::{ThemeCatalogue, ThemeFileFailure};

use super::themes::{UserThemes, themes_folder};
use super::{CheckContext, Config, Diagnostic, Invalid, Parsed};
use crate::ssh::SshConfig;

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

/// Reads and checks the config file at `path`, with what `context` knows
/// from outside it. A missing file is the default configuration.
pub fn load(path: &Path, context: &CheckContext) -> Result<Parsed, ConfigError> {
    match read(path)? {
        None => Ok(Parsed::default()),
        Some(text) => parse(path, &text, context),
    }
}

fn read(path: &Path) -> Result<Option<String>, ConfigError> {
    match crate::atomic_file::read_text_capped(path, crate::atomic_file::MAX_CONFIG_LEN) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ConfigError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

fn parse(path: &Path, text: &str, context: &CheckContext) -> Result<Parsed, ConfigError> {
    Config::parse(text, context).map_err(|invalid| ConfigError::Invalid {
        path: path.to_owned(),
        invalid,
    })
}

/// The configuration in effect, and what went wrong with the file, if
/// anything. [`LiveConfig::reload`] it whenever the file may have changed
/// (a [`super::ConfigWatcher`] says when): a good file takes effect, a bad
/// one leaves the last good configuration in effect and is reported by
/// [`LiveConfig::problem`] until it is fixed.
///
/// Each reload also reads the aliases of ~/.ssh/config afresh, which
/// Recipes can name ([`CheckContext`]): a reload after an alias was added
/// there applies a file that named it too early.
///
/// It also holds the Themes of the themes folder next to the file
/// ([`LiveConfig::themes`]), read again on each reload: a Theme file that
/// can't be used keeps its last good Theme and is reported by
/// [`LiveConfig::theme_problems`].
#[derive(Debug)]
pub struct LiveConfig {
    path: PathBuf,
    /// Where the aliases come from; `None`: no ssh_config.
    ssh: Option<SshConfig>,
    config: Arc<Config>,
    warnings: Vec<Diagnostic>,
    problem: Option<ConfigError>,
    themes: UserThemes,
    /// The text last read (`None` for no file) and what was known from
    /// outside it; `None` if the last read failed.
    last_read: Option<(Option<String>, CheckContext)>,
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
    /// Loads the config file at `path`, checked against the ~/.ssh/config
    /// of the account running neno. If it can't be used, the defaults are
    /// in effect and [`LiveConfig::problem`] says why.
    pub fn load(path: impl Into<PathBuf>) -> LiveConfig {
        LiveConfig::load_with_ssh_config(path, SshConfig::for_current_user())
    }

    /// Like [`LiveConfig::load`], with the ssh_config whose aliases Recipes
    /// can name (`None`: none).
    pub fn load_with_ssh_config(path: impl Into<PathBuf>, ssh: Option<SshConfig>) -> LiveConfig {
        let path = path.into();
        let mut live = LiveConfig {
            themes: UserThemes::read(themes_folder(&path)),
            path,
            ssh,
            config: Arc::new(Config::default()),
            warnings: Vec::new(),
            problem: None,
            last_read: None,
        };
        live.reload();
        live
    }

    /// Reads the file and the themes folder again, and takes the file into
    /// effect if it, or the ssh_config aliases and Themes it can name,
    /// changed and it is good. A change of the Themes alone is `Applied`
    /// (`Rejected` while the file can't be used).
    pub fn reload(&mut self) -> Reload {
        let themes = self.themes.reread();
        let themes_changed = themes != self.themes;
        self.themes = themes;
        let text = match read(&self.path) {
            Ok(text) => text,
            Err(error) => {
                self.problem = Some(error);
                self.last_read = None;
                return Reload::Rejected;
            }
        };
        let context = self
            .ssh
            .as_ref()
            .map(CheckContext::from_ssh_config)
            .unwrap_or_default();
        let context = CheckContext {
            user_themes: self.themes.names(),
            ..context
        };
        let read = (text, context);
        if self.last_read.as_ref() == Some(&read) {
            return match (themes_changed, &self.problem) {
                (false, _) => Reload::Unchanged,
                (true, None) => Reload::Applied,
                (true, Some(_)) => Reload::Rejected,
            };
        }
        let parsed = match &read.0 {
            None => Ok(Parsed::default()),
            Some(text) => parse(&self.path, text, &read.1),
        };
        self.last_read = Some(read);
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

    /// The ssh_config the Recipes' aliases come from (`None`: none).
    pub fn ssh_config(&self) -> Option<&SshConfig> {
        self.ssh.as_ref()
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

    /// Every Theme by name: the bundled ones, replaced by those of the
    /// themes folder, where a broken file keeps its last good Theme.
    pub fn themes(&self) -> &ThemeCatalogue {
        self.themes.catalogue()
    }

    /// The themes folder as last read.
    pub fn user_themes(&self) -> &UserThemes {
        &self.themes
    }

    /// The Theme files that can't be used, each with its errors, for the
    /// window to show.
    pub fn theme_problems(&self) -> &[ThemeFileFailure] {
        self.themes.problems()
    }

    /// The warnings about the good Theme files, each with its path.
    pub fn theme_warnings(&self) -> &[(PathBuf, neno_theme::Diagnostic)] {
        self.themes.warnings()
    }
}
