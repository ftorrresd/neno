//! The user's answers to Update questions, per Host: a small JSON state
//! file at `$XDG_STATE_HOME/neno/updates.json`, written by neno only and
//! replaced atomically. Fields it doesn't know are ignored, so a newer neno
//! can add some; a file of a newer `format` isn't read.

use std::collections::BTreeMap;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The state file's format.
const FORMAT: u64 = 1;
/// The state file's mode: private, like everything neno keeps.
const MODE: u32 = 0o600;

/// What the user answered about Updating each Host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateAnswers {
    /// By Host name (its config file entry, or an ssh_config alias).
    hosts: BTreeMap<String, HostAnswer>,
}

/// What the user answered about Updating one Host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostAnswer {
    /// The Client release whose Update the user declined: that Client
    /// doesn't ask again; the next Client release does.
    pub declined: Option<String>,
    /// "Don't ask again for this Host": no Client release asks again.
    pub never_ask: bool,
}

/// Why the answers couldn't be loaded or saved. Answers that can't be
/// loaded are best replaced by none: the user is asked again.
#[derive(Debug, thiserror::Error)]
pub enum AnswersError {
    /// The state file exists but couldn't be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The state file.
        path: PathBuf,
        /// What went wrong.
        #[source]
        source: io::Error,
    },
    /// The state file is damaged.
    #[error("{} is damaged: {reason}", path.display())]
    Invalid {
        /// The state file.
        path: PathBuf,
        /// What's wrong with it.
        reason: String,
    },
    /// The state file was written by a newer neno, in a format this one
    /// doesn't know.
    #[error("{} was written by a newer neno (format {format})", path.display())]
    Newer {
        /// The state file.
        path: PathBuf,
        /// Its format.
        format: u64,
    },
    /// The state file couldn't be written.
    #[error("cannot write {}: {source}", path.display())]
    Write {
        /// The state file.
        path: PathBuf,
        /// What went wrong.
        #[source]
        source: io::Error,
    },
}

impl UpdateAnswers {
    /// The state file: `$XDG_STATE_HOME/neno/updates.json`, or
    /// `~/.local/state/neno/updates.json`. `None` without either variable.
    pub fn default_path() -> Option<PathBuf> {
        let state_home = match std::env::var_os("XDG_STATE_HOME") {
            Some(dir) if Path::new(&dir).is_absolute() => PathBuf::from(dir),
            _ => std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute())?
                .join(".local/state"),
        };
        Some(state_home.join("neno/updates.json"))
    }

    /// Loads the answers saved at `path`. No file means no answers.
    pub fn load(path: &Path) -> Result<UpdateAnswers, AnswersError> {
        let text = match crate::atomic_file::read_capped(path, crate::atomic_file::MAX_STATE_LEN) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(UpdateAnswers::default());
            }
            Err(source) => {
                return Err(AnswersError::Read {
                    path: path.to_owned(),
                    source,
                });
            }
        };
        let invalid = |reason: String| AnswersError::Invalid {
            path: path.to_owned(),
            reason,
        };
        let value: Value = serde_json::from_slice(&text).map_err(|e| invalid(e.to_string()))?;
        match value.get("format").and_then(Value::as_u64) {
            Some(FORMAT) => {}
            Some(format) => {
                return Err(AnswersError::Newer {
                    path: path.to_owned(),
                    format,
                });
            }
            None => return Err(invalid("no format number".into())),
        }
        serde_json::from_value(value).map_err(|e| invalid(e.to_string()))
    }

    /// Saves the answers at `path`, replacing the file atomically (mode
    /// 0600; its folder is created with mode 0700).
    pub fn save(&self, path: &Path) -> Result<(), AnswersError> {
        let mut value = serde_json::to_value(self).expect("answers are JSON");
        if let Value::Object(object) = &mut value {
            object.insert("format".into(), FORMAT.into());
        }
        let mut text = serde_json::to_string_pretty(&value).expect("answers are JSON");
        text.push('\n');
        crate::atomic_file::write(path, text.as_bytes(), MODE).map_err(|source| {
            AnswersError::Write {
                path: path.to_owned(),
                source,
            }
        })
    }

    /// What the user answered about `host`.
    pub fn get(&self, host: &str) -> Option<&HostAnswer> {
        self.hosts.get(host)
    }

    /// Records that the user declined to Update `host` to `client_release`,
    /// and whether they said not to ask again for it.
    pub fn decline(&mut self, host: &str, client_release: &str, never_ask: bool) {
        let answer = self.hosts.entry(host.to_owned()).or_default();
        answer.declined = Some(client_release.to_owned());
        answer.never_ask |= never_ask;
    }

    /// Forgets the answers about `host` (it was Updated).
    pub fn forget(&mut self, host: &str) {
        self.hosts.remove(host);
    }

    /// Loads the file at `path`, changes the answers, and saves them, with
    /// no other change to the file in this process in between.
    pub(crate) fn update(
        path: &Path,
        change: impl FnOnce(&mut UpdateAnswers),
    ) -> Result<(), AnswersError> {
        static FILE: Mutex<()> = Mutex::new(());
        let _file = FILE.lock().unwrap_or_else(|e| e.into_inner());
        // Damaged answers are replaced; the user is asked again.
        let mut answers = match UpdateAnswers::load(path) {
            Err(AnswersError::Invalid { .. }) => UpdateAnswers::default(),
            other => other?,
        };
        change(&mut answers);
        answers.save(path)
    }
}
