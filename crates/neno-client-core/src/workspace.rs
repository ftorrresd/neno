//! The Workspace (ADR 0013): which Host windows (Connections) are open and
//! which Sessions their Tabs show, kept in a small state file that is
//! rewritten atomically, so that neno can restore it at launch.
//!
//! The file is JSON at `$XDG_STATE_HOME/neno/workspace.json`, written by
//! neno only. Fields it doesn't know are ignored, so a newer neno can add
//! some; a file of a newer `format` isn't read.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use neno_commands::RecentItems;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The state file's format.
const FORMAT: u64 = 1;
/// The state file's mode: private, like everything neno keeps.
const MODE: u32 = 0o600;

/// The saved set of open Connections and their Tabs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    /// The open Connections, one per Host (ADR 0003), in the order their
    /// windows were opened.
    pub connections: Vec<SavedConnection>,
    /// The items most recently run from the command palette, most recent
    /// first (at most 50).
    pub recent: RecentItems,
    /// The Recipes whose commands the user approved on this computer, one
    /// per Recipe: the content approved last (ADR 0017).
    pub recipe_approvals: Vec<RecipeApproval>,
}

/// An approval of a Recipe's commands: its name, and the hash of what it
/// runs where ([`crate::recipes::approval_hash`]). Any change to a Tab's
/// Host, where that Host connects, starting directory or commands changes
/// the hash, so it asks again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecipeApproval {
    /// The Recipe's name.
    pub recipe: String,
    /// The hash of the content approved.
    pub hash: String,
}

/// One Host's window.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedConnection {
    /// The Host's name: its config file entry, or an ssh_config alias.
    pub host: String,
    /// The Tabs, left to right.
    pub tabs: Vec<SavedTab>,
    /// Which Tab was showing, as an index into `tabs`.
    pub active_tab: usize,
}

/// One Tab.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTab {
    /// The ID of the Session it shows, on the Connection's Host.
    pub session: String,
}

/// Why the Workspace couldn't be loaded or saved. A Workspace that can't be
/// loaded is best replaced by an empty one.
#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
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

impl Workspace {
    /// Whether the user approved the Recipe `recipe` with this content
    /// (`hash`) on this computer.
    pub fn is_approved(&self, recipe: &str, hash: &str) -> bool {
        self.recipe_approvals
            .iter()
            .any(|approval| approval.recipe == recipe && approval.hash == hash)
    }

    /// Records that the user approved the Recipe `recipe` with this
    /// content (`hash`), replacing its earlier approval.
    pub fn approve(&mut self, recipe: &str, hash: &str) {
        self.recipe_approvals
            .retain(|approval| approval.recipe != recipe);
        self.recipe_approvals.push(RecipeApproval {
            recipe: recipe.to_owned(),
            hash: hash.to_owned(),
        });
    }

    /// The state file: `$XDG_STATE_HOME/neno/workspace.json`, or
    /// `~/.local/state/neno/workspace.json`. `None` without either
    /// variable.
    pub fn default_path() -> Option<PathBuf> {
        let state_home = match std::env::var_os("XDG_STATE_HOME") {
            Some(dir) if Path::new(&dir).is_absolute() => PathBuf::from(dir),
            _ => std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute())?
                .join(".local/state"),
        };
        Some(state_home.join("neno/workspace.json"))
    }

    /// Loads the Workspace saved at `path`. No file means an empty
    /// Workspace.
    pub fn load(path: &Path) -> Result<Workspace, WorkspaceError> {
        let text = match crate::atomic_file::read_capped(path, crate::atomic_file::MAX_STATE_LEN) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Workspace::default()),
            Err(source) => {
                return Err(WorkspaceError::Read {
                    path: path.to_owned(),
                    source,
                });
            }
        };
        let invalid = |reason: String| WorkspaceError::Invalid {
            path: path.to_owned(),
            reason,
        };
        let value: Value =
            serde_json::from_slice(&text).map_err(|error| invalid(error.to_string()))?;
        match value.get("format").and_then(Value::as_u64) {
            Some(FORMAT) => {}
            Some(format) => {
                return Err(WorkspaceError::Newer {
                    path: path.to_owned(),
                    format,
                });
            }
            None => return Err(invalid("no format number".into())),
        }
        serde_json::from_value(value).map_err(|error| invalid(error.to_string()))
    }

    /// Saves the Workspace at `path`, replacing the file atomically (mode
    /// 0600; its folder is created with mode 0700).
    pub fn save(&self, path: &Path) -> Result<(), WorkspaceError> {
        let mut value = serde_json::to_value(self).expect("a Workspace is JSON");
        if let Value::Object(object) = &mut value {
            object.insert("format".into(), FORMAT.into());
        }
        let mut text = serde_json::to_string_pretty(&value).expect("a Workspace is JSON");
        text.push('\n');
        crate::atomic_file::write(path, text.as_bytes(), MODE).map_err(|source| {
            WorkspaceError::Write {
                path: path.to_owned(),
                source,
            }
        })
    }
}
