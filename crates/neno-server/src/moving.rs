//! Moving a Session onto this Release (ADR 0009): its programs are ended,
//! and it is Recovered on this Release.
//!
//! Each Session runs on the Release that started it, until the user Moves
//! it onto a newer one, knowing that this ends the programs running in it
//! (the Client asks first). A Move is a shutdown and a Recovery in one,
//! under the Session's recovery lock ([`crate::recover::lock`]), so no other
//! Recovery or Terminate can start in between:
//!
//! 1. Stop the Session's worker with SIGTERM, as a shutdown does: every
//!    Release's worker then syncs what it saved, removes its socket and
//!    exits, leaving the Session Interrupted with its state. Attached
//!    Clients see the connection close, as after a shutdown.
//! 2. End the programs left in it: hang them up, as a closing terminal
//!    does, and kill what is still there after a grace period, as
//!    Terminate does.
//! 3. Recover it on this Release. The new worker can't read another
//!    Release's saved files, so it has that Release's own binary export
//!    the screen as plain terminal output (see the worker's `recovery`
//!    module). Its banner says the Session was Moved.
//!
//! An Interrupted Session has no worker or programs left: it is just
//! Recovered here.

use std::io;
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};

use crate::create;
use crate::layout::Layout;
use crate::record::{SessionId, SessionRecord};
use crate::recover;
use crate::release::ReleaseIdentity;
use crate::worker::programs;

/// How long a worker may take to stop after SIGTERM before it is killed.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// How often to look again while waiting for processes to exit.
const POLL: Duration = Duration::from_millis(20);

/// Why a Session can't be Moved.
#[derive(Debug)]
pub enum MoveError {
    /// There is no such Session on this machine.
    NoSuchSession(SessionId),
    /// The Session runs on this Release already, or on a newer one.
    NotOlder {
        /// The Session.
        session: SessionId,
        /// Its Release.
        release: String,
        /// This Release.
        own: &'static str,
    },
    /// Stopping or Recovering it failed.
    Io {
        /// The Session.
        session: SessionId,
        /// What failed.
        error: io::Error,
    },
}

impl std::fmt::Display for MoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MoveError::NoSuchSession(session) => {
                write!(f, "there is no Session {session} on this machine")
            }
            MoveError::NotOlder {
                session,
                release,
                own,
            } => write!(
                f,
                "Session {session} runs on neno-server {release}, which is not older than \
                 {own}: there is nothing to Move it onto"
            ),
            MoveError::Io { session, error } => write!(f, "cannot Move Session {session}: {error}"),
        }
    }
}

impl std::error::Error for MoveError {}

/// Moves `session` onto this Release (see the module docs). Returns once
/// it runs here.
pub fn move_session(layout: &Layout, session: &SessionId) -> Result<(), MoveError> {
    let dir = layout.session_dir(session);
    let failed = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => MoveError::NoSuchSession(session.clone()),
        _ => MoveError::Io {
            session: session.clone(),
            error,
        },
    };
    let _lock = recover::lock(&dir).map_err(failed)?;
    let record = SessionRecord::read(&dir).map_err(failed)?;
    let own = ReleaseIdentity::current().release_id;
    if neno_proto::release::compare(&record.release_id, own).is_ge() {
        return Err(MoveError::NotOlder {
            session: session.clone(),
            release: record.release_id,
            own,
        });
    }
    if record.worker.is_running() {
        stop_worker(&record).map_err(failed)?;
        end_programs(record.shell.pid);
    }
    create::recover_worker(layout, session, &record, None, true).map_err(failed)
}

/// Stops the Session's worker the way a shutdown does, and waits until it
/// has exited; kills it if it doesn't stop in time.
fn stop_worker(record: &SessionRecord) -> io::Result<()> {
    let worker = &record.worker;
    let pid = Pid::from_raw(worker.pid as i32)
        .ok_or_else(|| io::Error::other("the Session's record names no worker"))?;
    for (signal, wait) in [(Signal::TERM, STOP_TIMEOUT), (Signal::KILL, STOP_TIMEOUT)] {
        // It exited by itself meanwhile: the PID may be someone else's now.
        if !worker.is_running() {
            return Ok(());
        }
        kill_process(pid, signal)?;
        let deadline = Instant::now() + wait;
        while worker.is_running() && Instant::now() < deadline {
            thread::sleep(POLL);
        }
    }
    if worker.is_running() {
        return Err(io::Error::other("its worker does not stop"));
    }
    Ok(())
}

/// Ends every program in the session led by `shell`, as Terminate does: a
/// hang-up, the rest hung up once the shell is gone, then SIGKILL for what
/// is still there after the grace period.
fn end_programs(shell: u32) {
    programs::hang_up(shell);
    let deadline = Instant::now() + programs::GRACE;
    while Instant::now() < deadline && programs::programs(shell).contains(&shell) {
        thread::sleep(POLL);
    }
    programs::hang_up_the_rest(shell);
    while Instant::now() < deadline && !programs::programs(shell).is_empty() {
        thread::sleep(POLL);
    }
    let give_up = Instant::now() + programs::GRACE;
    while Instant::now() < give_up && !programs::programs(shell).is_empty() {
        programs::signal_programs(shell, Signal::KILL);
        thread::sleep(POLL);
    }
}
