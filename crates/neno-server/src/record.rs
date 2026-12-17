//! Session IDs and the Session record: `session.json` in the Session's state
//! directory. Only the Session's own worker writes it, replacing it
//! atomically. Anyone may read it to find the worker and its socket.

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
    /// The last presentation facts an attacher in Control sent, which
    /// answer programs' queries while nothing is attached. Absent until one
    /// arrives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<PresentationRecord>,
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

impl SessionRecord {
    /// The current record format.
    pub const FORMAT: u32 = 1;

    /// Reads the record from a Session directory.
    pub fn read(session_dir: &Path) -> io::Result<SessionRecord> {
        let bytes = fs::read(session_dir.join(RECORD_FILE))?;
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
        file.sync_all()?;
        fs::rename(&temporary, dir.join(name))?;
        File::open(dir)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
