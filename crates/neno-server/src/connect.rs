//! Finding a Session's worker and connecting to it, as the debug attach
//! command (and later the bridge) does. There is no daemon to ask (ADR 0001):
//! the Session record says where the worker listens and who it is.
//!
//! - No record: there is no such Session on this machine.
//! - The recorded worker is not running (checked by boot ID and PID start
//!   time, so a reused PID or a reboot can't fool it): any socket file left
//!   behind is stale and is deleted.
//! - The worker runs but its socket file is gone or refuses connections (for
//!   example, logind deleted `XDG_RUNTIME_DIR` when the user's last login
//!   ended): send it SIGUSR1, which makes it bind again, and retry.

use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};

use crate::layout::Layout;
use crate::record::{SessionId, SessionRecord};

/// How long to wait for a worker to re-create its socket.
const REBIND_TIMEOUT: Duration = Duration::from_secs(3);

/// Why a Session's worker can't be reached.
#[derive(Debug)]
pub enum ConnectError {
    /// This machine has no Session with that ID.
    NoSuchSession(SessionId),
    /// The Session's worker is not running.
    NotRunning(SessionId),
    /// Something else failed.
    Io(io::Error),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnectError::NoSuchSession(id) => {
                write!(f, "there is no Session {id} on this machine")
            }
            ConnectError::NotRunning(id) => write!(f, "the worker of Session {id} is not running"),
            ConnectError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ConnectError {}

impl From<io::Error> for ConnectError {
    fn from(error: io::Error) -> ConnectError {
        ConnectError::Io(error)
    }
}

/// Connects to the worker of `session`.
pub fn connect(layout: &Layout, session: &SessionId) -> Result<UnixStream, ConnectError> {
    connect_in(&layout.session_dir(session), session)
}

/// Connects to the worker of `session`, whose state directory is `dir`.
pub fn connect_in(dir: &Path, session: &SessionId) -> Result<UnixStream, ConnectError> {
    let dir = dir.to_owned();
    let record = read_record(&dir, session)?;
    if !record.worker.is_running() {
        remove_if_socket(&record.socket);
        return Err(ConnectError::NotRunning(session.clone()));
    }
    if let Some(stream) = try_connect(&record.socket)? {
        return Ok(stream);
    }
    // The worker runs, but its socket is gone. Ask it to bind again.
    let pid = Pid::from_raw(record.worker.pid as i32)
        .ok_or_else(|| io::Error::other("the Session record holds PID 0"))?;
    kill_process(pid, Signal::USR1).map_err(io::Error::from)?;
    let deadline = Instant::now() + REBIND_TIMEOUT;
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
        // The worker may have moved to a fallback path.
        let record = read_record(&dir, session)?;
        if !record.worker.is_running() {
            return Err(ConnectError::NotRunning(session.clone()));
        }
        if let Some(stream) = try_connect(&record.socket)? {
            return Ok(stream);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        format!("the worker of Session {session} did not re-create its socket"),
    )
    .into())
}

fn read_record(dir: &Path, session: &SessionId) -> Result<SessionRecord, ConnectError> {
    match SessionRecord::read(dir) {
        Ok(record) => Ok(record),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(ConnectError::NoSuchSession(session.clone()))
        }
        Err(error) => Err(error.into()),
    }
}

/// Connects, checking that the worker belongs to this user. `Ok(None)`
/// means nobody listens there; a refusing socket file is deleted.
fn try_connect(path: &Path) -> io::Result<Option<UnixStream>> {
    match UnixStream::connect(path) {
        Ok(stream) => {
            let cred = rustix::net::sockopt::socket_peercred(&stream)?;
            if cred.uid != rustix::process::getuid() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("{} belongs to another user", path.display()),
                ));
            }
            Ok(Some(stream))
        }
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
            remove_if_socket(path);
            Ok(None)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn remove_if_socket(path: &Path) {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket()) {
        let _ = fs::remove_file(path);
    }
}
