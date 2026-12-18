//! Session IDs and the Session record: `session.json` in the Session's state
//! directory, the Session's metadata file. Only the Session's own worker
//! writes it, replacing it atomically; everyone else asks the worker to
//! change it (a rename, for example). Anyone may read it to find the worker
//! and its socket, or to list the Session.
//!
//! Later Releases add fields to the record; they never rename or remove one.
//! New fields are optional (`#[serde(default)]`), so a record written by an
//! older Release still reads, and an older Release reading a newer record
//! ignores what it doesn't know. [`SessionRecord::FORMAT`] changes only if a
//! record can no longer be read that way.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::identity::ProcessIdentity;

/// The record's file name inside the Session directory.
pub const RECORD_FILE: &str = "session.json";

/// The worker's standard error, inside the Session directory.
pub const LOG_FILE: &str = "worker.log";

/// A Session's ID: 16 lowercase hex digits, random. It names the Session's
/// directory and socket.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionId(String);

impl SessionId {
    /// A new random ID.
    pub fn generate() -> io::Result<SessionId> {
        let mut bytes = [0u8; 8];
        rustix::rand::getrandom(&mut bytes, rustix::rand::GetRandomFlags::empty())?;
        Ok(SessionId(
            bytes.iter().map(|b| format!("{b:02x}")).collect(),
        ))
    }

    /// Checks an ID given by a user or a peer. IDs name files, so only
    /// letters, digits, `-` and `_` are allowed.
    pub fn parse(id: &str) -> Result<SessionId, InvalidSessionId> {
        let valid = !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if valid {
            Ok(SessionId(id.to_owned()))
        } else {
            Err(InvalidSessionId(id.to_owned()))
        }
    }

    /// The ID as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A string that can't be a Session ID.
#[derive(Debug)]
pub struct InvalidSessionId(pub String);

impl fmt::Display for InvalidSessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} is not a Session ID", self.0)
    }
}

impl std::error::Error for InvalidSessionId {}

/// Checks a Session name given by a user or a peer. Surrounding whitespace
/// is removed; what is left must have at most
/// [`neno_proto::MAX_SESSION_NAME_LEN`] bytes and no control characters,
/// because names are shown in terminals and Tab titles. An empty name means
/// "no name": `Ok(None)`.
pub fn session_name(name: &str) -> Result<Option<String>, InvalidSessionName> {
    let name = name.trim();
    if name.len() > neno_proto::MAX_SESSION_NAME_LEN {
        return Err(InvalidSessionName(format!(
            "a Session name may have at most {} bytes, not {}",
            neno_proto::MAX_SESSION_NAME_LEN,
            name.len()
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(InvalidSessionName(
            "a Session name may not contain control characters".to_owned(),
        ));
    }
    Ok(Some(name.to_owned()).filter(|name| !name.is_empty()))
}

/// Why a string can't be a Session name.
#[derive(Debug)]
pub struct InvalidSessionName(pub String);

impl fmt::Display for InvalidSessionName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidSessionName {}

/// What `session.json` holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    /// The record format, [`SessionRecord::FORMAT`].
    pub format: u32,
    /// The Session's ID.
    pub session_id: String,
    /// The Release whose worker runs the Session.
    pub release_id: String,
    /// When the Session was created, in seconds since the Unix epoch.
    pub created_at: u64,
    /// Where the worker listens.
    pub socket: PathBuf,
    /// The worker process.
    pub worker: ProcessIdentity,
    /// The Session's shell.
    pub shell: ShellRecord,
    /// The Session's name, if it has one (see [`session_name`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The shell's working directory, as last seen by the worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// The last presentation facts an attacher in Control sent, which
    /// answer programs' queries while nothing is attached. Absent until one
    /// arrives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<PresentationRecord>,
    /// The generation the worker's events carry (see `worker::sync`). The
    /// saved screen's file names carry it too; this copy outlives them if
    /// they are damaged, so Recovery never starts a generation twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    /// How the worker keeps the Session's events and screen, so that a
    /// Recovered Session keeps the limits it was created with. Absent in
    /// records of Releases before Recovery came; the defaults apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<LimitsRecord>,
    /// The Recipe and Tab that created the Session, if one did (ADR 0017).
    /// It stays for the Session's life, Recovery included; the Tab's
    /// commands are never recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<RecipeRecord>,
    /// Set by a worker that SIGTERM stopped, leaving the Session
    /// Interrupted: a shutdown, or a policy that ends processes at logout
    /// when the Host keeps running (see `neno-server doctor`). Absent while
    /// a worker runs and after one dies without a word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<StopRecord>,
    /// When something last attached to the Session, in seconds since the
    /// Unix epoch. Opening a Recipe uses it to pick among Sessions of the
    /// same Tab. Absent until something attaches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_at: Option<u64>,
}

/// The Recipe and Tab that created a Session, in `session.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeRecord {
    /// The Recipe's name.
    pub name: String,
    /// The Tab's name within the Recipe.
    pub tab: String,
}

/// How a worker was stopped, in `session.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopRecord {
    /// The signal that stopped it, such as `SIGTERM`.
    pub signal: String,
    /// When, in seconds since the Unix epoch.
    pub at: u64,
}

/// A Session's limits in `session.json` (see `session create`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitsRecord {
    /// Bytes of recent events kept for catching up by replay.
    pub replay_buffer: u64,
    /// The most bytes the Session's saved state may take.
    pub storage_quota: u64,
    /// How often, at most, a changing screen is snapshotted, in
    /// milliseconds.
    pub snapshot_interval_ms: u64,
}

/// The shell a Session runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellRecord {
    /// The shell program.
    pub path: PathBuf,
    /// Its process ID.
    pub pid: u32,
}

/// Presentation facts as stored in `session.json` (ADR 0006). Colours are
/// `#rrggbb`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresentationRecord {
    /// The default background colour.
    pub background: String,
    /// The default text colour.
    pub foreground: String,
    /// The cursor colour.
    pub cursor: String,
    /// All 256 terminal colours.
    pub palette: Vec<String>,
    /// Cell width in pixels.
    pub cell_width: u32,
    /// Cell height in pixels.
    pub cell_height: u32,
    /// The Theme's light/dark value.
    pub appearance: AppearanceRecord,
}

/// A Theme's light/dark value in `session.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppearanceRecord {
    /// Dark text on a light background.
    Light,
    /// Light text on a dark background.
    Dark,
}

/// The largest `session.json` a reader takes in: what a worker writes is
/// a few KiB (names, paths and limits are bounded).
pub(crate) const MAX_RECORD_LEN: u64 = 1024 * 1024;

impl SessionRecord {
    /// The current record format.
    pub const FORMAT: u32 = 1;

    /// Reads the record from a Session directory.
    pub fn read(session_dir: &Path) -> io::Result<SessionRecord> {
        let bytes = crate::saved::read_capped(&session_dir.join(RECORD_FILE), MAX_RECORD_LEN)?;
        serde_json::from_slice(&bytes).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {error}", session_dir.join(RECORD_FILE).display()),
            )
        })
    }

    /// Replaces the record in a Session directory atomically.
    pub fn write(&self, session_dir: &Path) -> io::Result<()> {
        let mut json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        json.push(b'\n');
        write_atomically(session_dir, RECORD_FILE, &json)
    }
}

/// The time now, in seconds since the Unix epoch, as records keep it.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Replaces `dir/name` with `bytes`: write a 0600 temporary file, fsync it,
/// rename it over the old file, then fsync the directory.
pub fn write_atomically(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let temporary = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(bytes)?;
        disk_trace::record(dir, || format!("write .{name}.tmp"));
        file.sync_all()?;
        disk_trace::record(dir, || format!("sync .{name}.tmp"));
        fs::rename(&temporary, dir.join(name))?;
        disk_trace::record(dir, || format!("rename .{name}.tmp {name}"));
        File::open(dir)?.sync_all()?;
        disk_trace::record(dir, || "sync dir".to_owned());
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Test-only: the disk operations that saving does, in order, for each
/// directory, so that unit tests can check what is synced and when. Records
/// nothing outside unit tests.
#[cfg(test)]
pub(crate) mod disk_trace {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static OPS: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

    pub(crate) fn record(dir: &Path, op: impl FnOnce() -> String) {
        OPS.lock().unwrap().push((dir.to_owned(), op()));
    }

    /// The operations recorded in `dir` since the last call, oldest first.
    pub(crate) fn take(dir: &Path) -> Vec<String> {
        let mut ops = OPS.lock().unwrap();
        let (mine, others): (Vec<_>, Vec<_>) = ops.drain(..).partition(|(d, _)| d == dir);
        *ops = others;
        mine.into_iter().map(|(_, op)| op).collect()
    }
}

#[cfg(not(test))]
pub(crate) mod disk_trace {
    #[inline(always)]
    pub(crate) fn record(_dir: &std::path::Path, _op: impl FnOnce() -> String) {}
}
