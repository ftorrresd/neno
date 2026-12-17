//! The Client's configuration file (ADR 0013): Hosts and settings in one
//! hand-editable TOML file.
//!
//! [`Config::parse`] reads the file's text into a [`Config`], or reports
//! every problem it finds as a [`Diagnostic`] with a line number.

mod diagnostic;
mod edit;
mod file;
mod host;
mod live;
mod parse;
mod schema;
mod watch;

use std::fmt;
use std::path::{Path, PathBuf};

pub use diagnostic::{Diagnostic, Location, Severity};
pub use edit::{ConfigEdit, EditError, EditValue};
pub use host::Host;
pub use live::{ConfigError, LiveConfig, Reload, load};
pub use schema::schema;
pub use watch::ConfigWatcher;

use file::ConfigFile;
use parse::{Problems, Source};

/// The configuration: what the config file says, checked. The default is
/// what an empty or missing file means.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// The Hosts with an entry in the file, in file order.
    pub hosts: Vec<Host>,
}

/// A config file that can be used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    /// What it says.
    pub config: Config,
    /// Problems that don't stop it from being used.
    pub warnings: Vec<Diagnostic>,
}

/// A config file that can't be used. The last good configuration stays in
/// effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid {
    /// Every problem found, errors and warnings, in file order. At least
    /// one is an error.
    pub diagnostics: Vec<Diagnostic>,
}

impl Config {
    /// Reads a config file's text, checking everything that can be checked
    /// without looking anywhere else.
    pub fn parse(text: &str) -> Result<Parsed, Invalid> {
        let source = match Source::parse(text) {
            Ok(source) => source,
            Err(syntax) => {
                return Err(Invalid {
                    diagnostics: vec![syntax],
                });
            }
        };
        let mut problems = Problems::new(&source);
        let file: ConfigFile = source.deserialize(&mut problems);
        let config = Config {
            hosts: host::hosts(file.hosts, &source, &mut problems),
        };
        let failed = problems.error_count() > 0;
        let diagnostics = problems.into_sorted();
        if failed {
            Err(Invalid { diagnostics })
        } else {
            Ok(Parsed {
                config,
                warnings: diagnostics,
            })
        }
    }

    /// The Host with an entry named `name`.
    pub fn host(&self, name: &str) -> Option<&Host> {
        self.hosts.iter().find(|host| host.name == name)
    }
}

impl Invalid {
    /// The errors (not the warnings).
    pub fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter().filter(|problem| problem.is_error())
    }
}

/// The first error, and how many more there are.
impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut errors = self.errors();
        match errors.next() {
            Some(first) => write!(f, "{first}")?,
            None => f.write_str("invalid config file")?,
        }
        match errors.count() {
            0 => Ok(()),
            1 => f.write_str(" (and 1 more error)"),
            more => write!(f, " (and {more} more errors)"),
        }
    }
}

impl std::error::Error for Invalid {}

/// The config file: `$XDG_CONFIG_HOME/neno/config.toml`, or
/// `~/.config/neno/config.toml`. `None` without either variable.
pub fn default_path() -> Option<PathBuf> {
    let config_home = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) if Path::new(&dir).is_absolute() => PathBuf::from(dir),
        _ => std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())?
            .join(".config"),
    };
    Some(config_home.join("neno/config.toml"))
}
