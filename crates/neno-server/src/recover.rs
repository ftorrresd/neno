//! Recovering an Interrupted Session: its shell is gone but its saved state
//! is there, and something attaches to it.
//!
//! Recovery only ever happens when something attaches (the bridge, or the
//! debug `session attach`), never on its own (ADR 0001), under a
//! per-Session lock: of several attaching at once, one starts a fresh
//! worker and the others find it running when they get the lock. `session
//! terminate` takes the same lock before it deletes an Interrupted
//! Session. The fresh worker keeps the Session's ID, name, creation time,
//! directory, limits and presentation facts, starts the next generation,
//! and brings back the saved screen and scrollback under a banner, the
//! Session's command history, and the last working directory (the home
//! directory if that is gone). See the worker's `recovery` module.
//!
//! Whichever bridge Recovers a Session, the Session runs on that bridge's
//! Release afterwards: Clients attach Interrupted Sessions through the
//! bridge of the newest Release installed, so a reboot brings Sessions onto
//! it (ADR 0009). A screen another Release saved is exported by that
//! Release's binary.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use rustix::fs::{FlockOperation, flock};

use neno_proto::environment::EnvVar;

use crate::create::{self, RecoverOptions};
use crate::layout::Layout;
use crate::record::{SessionId, SessionRecord};

/// The lock file inside the Session's directory.
pub const LOCK_FILE: &str = "recovery.lock";

/// How long to wait for another Recovery of the same Session: longer than a
/// worker may take to start.
const LOCK_WAIT: Duration = Duration::from_secs(30);

/// Recovers `session` unless its worker runs (someone else may just have
/// Recovered it). `size` is the attacher's, if it gave one; `environment`
/// the Local Host's, for the new shell (see [`create::CreateOptions`]).
pub fn recover_session(
    layout: &Layout,
    session: &SessionId,
    size: Option<(u16, u16)>,
    environment: Vec<EnvVar>,
) -> io::Result<()> {
    let dir = layout.session_dir(session);
    let _lock = match lock(&dir) {
        Ok(lock) => lock,
        // Terminated meanwhile: connecting says there is no such Session.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let record = match SessionRecord::read(&dir) {
        Ok(record) => record,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if record.worker.is_running() {
        return Ok(());
    }
    create::recover_worker(
        layout,
        session,
        &record,
        RecoverOptions {
            size,
            moved: false,
            environment,
        },
    )
}

/// Takes the Session's recovery lock, waiting up to [`LOCK_WAIT`]. Dropping
/// the file releases it; the lock goes away with the Session's directory.
/// Terminating an Interrupted Session takes it too, so its state is never
/// deleted under a worker that is starting.
pub fn lock(dir: &Path) -> io::Result<File> {
    lock_file(
        &dir.join(LOCK_FILE),
        "another Recovery of this Session did not finish",
    )
}

/// Takes an exclusive `flock` on `path` (created 0600 if missing), waiting
/// up to [`LOCK_WAIT`]; `busy` says why it timed out. Dropping the file
/// releases it.
pub fn lock_file(path: &Path, busy: &str) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(file),
            Err(rustix::io::Errno::WOULDBLOCK) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(rustix::io::Errno::WOULDBLOCK) => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, busy.to_owned()));
            }
            Err(error) => return Err(error.into()),
        }
    }
}
