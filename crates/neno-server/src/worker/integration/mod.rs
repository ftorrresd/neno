//! Shell integration (ADR 0007): how a Session's shell is started so that
//! it reads the user's own start-up files and then reports to the worker
//! at each prompt, without any of the user's files being edited.
//!
//! Only bash has an integration so far. Its files live in the Session's
//! state directory (0700), under `shell/`:
//!
//! - `neno.bash`: the script bash reads through `ENV` (see the script for
//!   how it starts).

use std::ffi::OsString;
use std::io;
use std::path::Path;

use crate::layout::ensure_private_dir;
use crate::record::write_atomically;

/// The bash script, after its generated header.
const BASH_SCRIPT: &str = include_str!("neno.bash");

/// The directory, inside the Session's state directory, that holds the
/// integration's files.
const DIR: &str = "shell";

/// What the worker changes about how the shell starts.
#[derive(Debug)]
pub struct Injection {
    /// Arguments after `argv[0]`.
    pub args: Vec<OsString>,
    /// Variables added to the shell's environment.
    pub env: Vec<(String, OsString)>,
}

/// Prepares the integration for `shell` in a Session's state directory.
/// `None` if neno has no integration for that shell.
pub fn prepare(session_dir: &Path, shell: &Path) -> io::Result<Option<Injection>> {
    if shell.file_name().is_none_or(|name| name != "bash") {
        return Ok(None);
    }
    let dir = session_dir.join(DIR);
    ensure_private_dir(&dir)?;
    let script = dir.join("neno.bash");
    write_atomically(&dir, "neno.bash", BASH_SCRIPT.as_bytes())?;
    Ok(Some(Injection {
        args: vec!["--posix".into()],
        env: vec![("ENV".to_owned(), script.into_os_string())],
    }))
}
