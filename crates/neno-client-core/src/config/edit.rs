//! Changing the config file from code (the "Add host" form, the Theme
//! picker, key bindings), keeping the user's comments and formatting.

use std::io::{self, ErrorKind};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Table, TableLike};

use super::{CheckContext, Config, Diagnostic, Host, Invalid, Location, Severity};

/// Mode of a config file neno creates.
const NEW_FILE_MODE: u32 = 0o600;
/// The most symlinks followed to find the real config file.
const MAX_LINKS: usize = 40;

/// One change to the config file: open it, change values, save. Only what
/// is changed is rewritten; comments, blank lines, key order and quoting
/// stay as the user wrote them.
///
/// [`ConfigEdit::save`] refuses an edit that would make the file invalid,
/// and an edit of a file that was changed since it was opened (open it
/// again and redo the change). Saving replaces the file atomically, keeps
/// its permissions, and writes through a symlink to its target. The
/// [`super::ConfigWatcher`] then sees the save, like any other.
#[derive(Debug)]
pub struct ConfigEdit {
    path: PathBuf,
    /// The text as it was opened; `None` for no file.
    original: Option<String>,
    document: DocumentMut,
}

/// A value to write into the config file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditValue {
    /// A string.
    String(String),
    /// An integer.
    Integer(i64),
    /// `true` or `false`.
    Boolean(bool),
    /// An array of strings, such as a command's keys.
    Strings(Vec<String>),
}

/// Why an edit wasn't saved.
#[derive(Debug, thiserror::Error)]
pub enum EditError {
    /// The file exists but couldn't be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The config file.
        path: PathBuf,
        /// What went wrong.
        #[source]
        source: io::Error,
    },
    /// The file isn't TOML, so it can't be edited; or the edit would add
    /// errors to it.
    #[error("{}, {invalid}", path.display())]
    Invalid {
        /// The config file.
        path: PathBuf,
        /// The problems.
        invalid: Invalid,
    },
    /// The file was changed (by an editor, say) since it was opened for
    /// this edit. Nothing was written.
    #[error("{} was changed meanwhile; nothing was written", path.display())]
    Changed {
        /// The config file.
        path: PathBuf,
    },
    /// The file couldn't be written.
    #[error("cannot write {}: {source}", path.display())]
    Write {
        /// The config file.
        path: PathBuf,
        /// What went wrong.
        #[source]
        source: io::Error,
    },
}

impl ConfigEdit {
    /// Opens the config file at `path` for a change. A missing file is
    /// edited as an empty one, and created when saved.
    pub fn open(path: impl Into<PathBuf>) -> Result<ConfigEdit, EditError> {
        let path = path.into();
        let original = read(&path)?;
        let text = original.as_deref().unwrap_or_default();
        let document = text.parse::<DocumentMut>().map_err(|error| {
            let diagnostic = Diagnostic {
                severity: Severity::Error,
                location: error
                    .span()
                    .map(|span| Location::of_offset(text, span.start)),
                message: error.message().trim_end().to_owned(),
            };
            EditError::Invalid {
                path: path.clone(),
                invalid: Invalid {
                    diagnostics: vec![diagnostic],
                },
            }
        })?;
        Ok(ConfigEdit {
            path,
            original,
            document,
        })
    }

    /// The config file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes `host` as `[hosts.<name>]`: adds the entry, or changes the
    /// existing one. Settings the Host leaves unset are removed (and
    /// `clipboard-write` when it is on, the default); other keys in the
    /// entry stay, `theme` among them: the Host's Theme is set on its own,
    /// with [`ConfigEdit::set`] (`["hosts", name, "theme"]`).
    pub fn set_host(&mut self, host: &Host) {
        let path = ["hosts", host.name.as_str()];
        self.table(&path);
        let settings: [(&str, Option<EditValue>); 5] = [
            ("address", host.address.clone().map(EditValue::from)),
            ("user", host.user.clone().map(EditValue::from)),
            ("port", host.port.map(EditValue::from)),
            (
                "identity-file",
                host.identity_file
                    .as_ref()
                    .map(|file| EditValue::from(file.to_string_lossy().into_owned())),
            ),
            // Written only when it is off, the exception.
            (
                "clipboard-write",
                (!host.clipboard_write).then_some(EditValue::from(false)),
            ),
        ];
        for (key, value) in settings {
            let mut setting = path.to_vec();
            setting.push(key);
            match value {
                Some(value) => self.set(&setting, value),
                None => {
                    self.remove(&setting);
                }
            }
        }
    }

    /// Sets the key at `path`, such as `["theme"]` or `["hosts", "dev",
    /// "theme"]`, creating the tables on the way (`[hosts.dev]` for a Host
    /// that so far is only an ssh_config alias). A changed value keeps its
    /// trailing comment.
    pub fn set(&mut self, path: &[&str], value: impl Into<EditValue>) {
        let Some((key, tables)) = path.split_last() else {
            return;
        };
        let table = self.table(tables);
        let mut value = value.into().into_toml();
        match table.get_mut(key) {
            Some(Item::Value(old)) => {
                let decor = old.decor().clone();
                *old = value;
                *old.decor_mut() = decor;
            }
            Some(item) => *item = Item::Value(value),
            None => {
                value.decor_mut().clear();
                table.insert(key, Item::Value(value));
            }
        }
    }

    /// Removes the key or table at `path`, with the comments above it.
    /// Whether it was there.
    pub fn remove(&mut self, path: &[&str]) -> bool {
        let Some((key, tables)) = path.split_last() else {
            return false;
        };
        let mut table: &mut dyn TableLike = self.document.as_table_mut();
        for name in tables {
            match table.get_mut(name).and_then(Item::as_table_like_mut) {
                Some(inner) => table = inner,
                None => return false,
            }
        }
        table.remove(key).is_some()
    }

    /// The file's text as this edit would save it.
    pub fn text(&self) -> String {
        self.document.to_string()
    }

    /// Saves the change, unless it would add errors to the file or the
    /// file was changed since it was opened.
    pub fn save(self) -> Result<(), EditError> {
        if read(&self.path)? != self.original {
            return Err(EditError::Changed { path: self.path });
        }
        let text = self.text();
        let context = CheckContext::for_config_file(&self.path);
        if let Err(invalid) = Config::parse(&text, &context) {
            let before = self.original.as_deref();
            let errors_before = match before.map(|text| Config::parse(text, &context)) {
                Some(Err(before)) => before.errors().count(),
                _ => 0,
            };
            if invalid.errors().count() > errors_before {
                return Err(EditError::Invalid {
                    path: self.path,
                    invalid,
                });
            }
        }
        let target = real_path(&self.path).map_err(|source| EditError::Write {
            path: self.path.clone(),
            source,
        })?;
        let mode = match std::fs::metadata(&target) {
            Ok(metadata) => metadata.permissions().mode() & 0o7777,
            Err(_) => NEW_FILE_MODE,
        };
        crate::atomic_file::write(&target, text.as_bytes(), mode).map_err(|source| {
            EditError::Write {
                path: target,
                source,
            }
        })
    }

    /// The table at `path`, created if missing. Tables created above it
    /// are implicit (no `[hosts]` header of their own); a value in the way
    /// is replaced.
    fn table(&mut self, path: &[&str]) -> &mut dyn TableLike {
        let mut table: &mut dyn TableLike = self.document.as_table_mut();
        for (depth, name) in path.iter().enumerate() {
            let item = table.entry(name).or_insert(Item::None);
            if item.as_table_like().is_none() {
                let mut new = Table::new();
                new.set_implicit(depth + 1 < path.len());
                *item = Item::Table(new);
            }
            table = item.as_table_like_mut().expect("a table");
        }
        table
    }
}

impl EditValue {
    fn into_toml(self) -> toml_edit::Value {
        match self {
            EditValue::String(text) => text.into(),
            EditValue::Integer(number) => number.into(),
            EditValue::Boolean(value) => value.into(),
            EditValue::Strings(items) => toml_edit::Value::Array(items.into_iter().collect()),
        }
    }
}

impl From<&str> for EditValue {
    fn from(text: &str) -> EditValue {
        EditValue::String(text.to_owned())
    }
}

impl From<String> for EditValue {
    fn from(text: String) -> EditValue {
        EditValue::String(text)
    }
}

impl From<i64> for EditValue {
    fn from(number: i64) -> EditValue {
        EditValue::Integer(number)
    }
}

impl From<i32> for EditValue {
    fn from(number: i32) -> EditValue {
        EditValue::Integer(number.into())
    }
}

impl From<u16> for EditValue {
    fn from(number: u16) -> EditValue {
        EditValue::Integer(number.into())
    }
}

impl From<bool> for EditValue {
    fn from(value: bool) -> EditValue {
        EditValue::Boolean(value)
    }
}

impl From<Vec<String>> for EditValue {
    fn from(items: Vec<String>) -> EditValue {
        EditValue::Strings(items)
    }
}

impl From<&[&str]> for EditValue {
    fn from(items: &[&str]) -> EditValue {
        EditValue::Strings(items.iter().map(|item| (*item).to_owned()).collect())
    }
}

/// The file's text; `None` if there is no file.
fn read(path: &Path) -> Result<Option<String>, EditError> {
    match crate::atomic_file::read_text_capped(path, crate::atomic_file::MAX_CONFIG_LEN) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(EditError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

/// `path` with symlinks followed (also to a target that doesn't exist
/// yet), so that saving replaces the file, not the link.
fn real_path(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_owned();
    for _ in 0..MAX_LINKS {
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_symlink() => {
                let target = std::fs::read_link(&path)?;
                path = match path.parent() {
                    Some(dir) => dir.join(target),
                    None => target,
                };
            }
            _ => return Ok(path),
        }
    }
    Err(io::Error::new(ErrorKind::InvalidInput, "too many symlinks"))
}
