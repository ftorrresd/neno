//! What a Recipe's Tab gives the Session it creates (ADR 0017): a starting
//! directory, commands, and the Recipe's and Tab's names. `session create`
//! and the bridge check them here before a worker starts; the worker's
//! command runner (`worker::runner`) types the commands.
//!
//! The commands go to the worker on its standard input, so they never show
//! in a process listing, and the worker keeps them only in memory until
//! they have been typed: they are never written to disk.

use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use neno_proto::{MAX_COMMANDS_LEN, MAX_RECIPE_NAME_LEN};

use crate::layout::{self, Layout};
use crate::record::RecipeRecord;
use crate::recover;
use crate::sessions::SessionSummary;

/// The longest starting directory accepted, in bytes (`PATH_MAX`).
const MAX_DIRECTORY_LEN: usize = 4096;

/// Why a Session can't be created with what it was given.
#[derive(Debug)]
pub struct InvalidStart(pub String);

impl fmt::Display for InvalidStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidStart {}

/// Checks commands for the runner. Each is typed as one line and then
/// Enter, so none may hold a line break, a tab (which completes) or any
/// other control character, and none may be blank.
pub fn check_commands(commands: &[String]) -> Result<(), InvalidStart> {
    let total: usize = commands.iter().map(String::len).sum();
    if total > MAX_COMMANDS_LEN {
        return Err(InvalidStart(format!(
            "the commands take {total} bytes; at most {MAX_COMMANDS_LEN} are allowed"
        )));
    }
    for (index, command) in commands.iter().enumerate() {
        if command.chars().any(char::is_control) {
            return Err(InvalidStart(format!(
                "command {} holds a line break, tab or other control character",
                index + 1
            )));
        }
        if command.trim().is_empty() {
            return Err(InvalidStart(format!("command {} is blank", index + 1)));
        }
    }
    Ok(())
}

/// Checks a Recipe's and Tab's names: both or neither (empty), each made
/// of ASCII letters, digits, `-` and `_`.
pub fn recipe_link(recipe: &str, tab: &str) -> Result<Option<RecipeRecord>, InvalidStart> {
    match (recipe.is_empty(), tab.is_empty()) {
        (true, true) => return Ok(None),
        (false, true) => {
            return Err(InvalidStart(
                "a Session created by a Recipe needs its Tab's name too".to_owned(),
            ));
        }
        (true, false) => {
            return Err(InvalidStart(
                "a Tab's name needs the name of its Recipe too".to_owned(),
            ));
        }
        (false, false) => {}
    }
    for (whose, name) in [("Recipe", recipe), ("Tab", tab)] {
        if name.len() > MAX_RECIPE_NAME_LEN {
            return Err(InvalidStart(format!(
                "a {whose}'s name may have at most {MAX_RECIPE_NAME_LEN} bytes"
            )));
        }
        if !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(InvalidStart(format!(
                "a {whose}'s name can use only ASCII letters, digits, `-` and `_`"
            )));
        }
    }
    Ok(Some(RecipeRecord {
        name: recipe.to_owned(),
        tab: tab.to_owned(),
    }))
}

/// Takes the lock for a Recipe's Tab on this machine: whoever holds it
/// looks for the Tab's Session and creates it if there is none, so two
/// Clients opening the Recipe at once create one Session. The lock files
/// live in `recipe-locks/` in the machine's state directory, named by a
/// hash of the two names (which may be too long for a file name).
pub fn lock(layout: &Layout, link: &RecipeRecord) -> io::Result<File> {
    use sha2::{Digest, Sha256};
    let dir = layout.machine_state_dir().join("recipe-locks");
    layout::ensure_private_dir(&dir)?;
    let mut hasher = Sha256::new();
    hasher.update(link.name.as_bytes());
    hasher.update([0]);
    hasher.update(link.tab.as_bytes());
    let name: String = hasher.finalize()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    recover::lock_file(
        &dir.join(format!("{name}.lock")),
        "another Client is still opening this Recipe's Tab",
    )
}

/// The Session a Recipe's Tab opened before, among `sessions`: the one
/// recording `link`, or of several (left by a race between Releases
/// without the lock, or by hand), the one attached most recently.
pub fn session_of(sessions: Vec<SessionSummary>, link: &RecipeRecord) -> Option<SessionSummary> {
    sessions
        .into_iter()
        .filter(|session| session.recipe.as_ref() == Some(link))
        .max_by_key(|session| {
            (
                session.attached_at.unwrap_or(session.created_at),
                session.created_at,
            )
        })
}

/// Checks a starting directory as written; empty means none.
pub fn starting_directory(bytes: &[u8]) -> Result<Option<PathBuf>, InvalidStart> {
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.len() > MAX_DIRECTORY_LEN {
        return Err(InvalidStart(format!(
            "a starting directory may have at most {MAX_DIRECTORY_LEN} bytes"
        )));
    }
    if bytes.contains(&0) {
        return Err(InvalidStart(
            "a starting directory can't contain a NUL byte".to_owned(),
        ));
    }
    Ok(Some(PathBuf::from(OsStr::from_bytes(bytes))))
}

/// Where a starting directory written as `directory` is, for a user whose
/// home directory is `home`: `~` is the home directory, and a relative path
/// starts in it.
pub fn resolve_directory(directory: &Path, home: &Path) -> PathBuf {
    let bytes = directory.as_os_str().as_bytes();
    if bytes == b"~" {
        return home.to_owned();
    }
    if let Some(rest) = bytes.strip_prefix(b"~/") {
        return home.join(OsStr::from_bytes(rest));
    }
    home.join(directory)
}

/// Whether a shell may be told it is in `directory` through `PWD`: only an
/// absolute path without `.` or `..` in it, which names the directory the
/// way the user wrote it (through any symbolic links).
pub fn names_itself(directory: &Path) -> bool {
    // Not `Path::components`, which drops the `.`s.
    directory.is_absolute()
        && directory
            .as_os_str()
            .as_bytes()
            .split(|&b| b == b'/')
            .all(|part| part != b"." && part != b"..")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tilde_is_the_home_directory_and_relative_paths_start_there() {
        let home = Path::new("/home/u");
        for (written, resolved) in [
            ("~", "/home/u"),
            ("~/src/api", "/home/u/src/api"),
            ("src/api", "/home/u/src/api"),
            ("/srv/app", "/srv/app"),
            ("~other/x", "/home/u/~other/x"),
        ] {
            assert_eq!(
                resolve_directory(Path::new(written), home),
                PathBuf::from(resolved),
                "{written}"
            );
        }
        assert!(names_itself(Path::new("/home/u/src")));
        assert!(!names_itself(Path::new("/home/u/../v")));
        assert!(!names_itself(Path::new("/home/./u")));
        assert!(!names_itself(Path::new("src")));
    }

    #[test]
    fn commands_are_single_lines_and_not_blank() {
        let ok = |commands: &[&str]| {
            check_commands(&commands.iter().map(|c| c.to_string()).collect::<Vec<_>>()).is_ok()
        };
        assert!(ok(&[]));
        assert!(ok(&["npm run dev", "tail -f log | grep 'é'"]));
        assert!(!ok(&["echo a\necho b"]));
        assert!(!ok(&["echo\ta"]));
        assert!(!ok(&["echo \x1b[31m"]));
        assert!(!ok(&["   "]));
        assert!(!ok(&[&"x".repeat(MAX_COMMANDS_LEN + 1)]));
    }

    #[test]
    fn a_recipe_link_needs_both_names() {
        assert!(recipe_link("", "").unwrap().is_none());
        assert_eq!(
            recipe_link("api", "dev-server_1").unwrap(),
            Some(RecipeRecord {
                name: "api".to_owned(),
                tab: "dev-server_1".to_owned()
            })
        );
        assert!(recipe_link("api", "").is_err());
        assert!(recipe_link("", "dev").is_err());
        assert!(recipe_link("my api", "dev").is_err());
        assert!(recipe_link("api", "dév").is_err());
    }
}
