//! Creating a Session: start a detached worker for it and wait until it is
//! ready to be attached.
//!
//! The worker is a fresh `neno-server worker` process (fork and exec through
//! `std::process::Command`, so this is safe from a multithreaded caller such
//! as the bridge). Its standard input is `/dev/null`, or a pipe carrying a
//! [`Handover`] (a new Session's commands, the Local Host's environment)
//! that it reads first; its standard error is the Session's `worker.log`,
//! and its standard output is a pipe on which it reports `ready` or
//! `error: <reason>` before pointing it at `/dev/null`. It detaches itself
//! (see [`crate::worker`]).
//!
//! The worker inherits only [`WORKER_ENV`] from its creator. A Local Host
//! Session's shell gets the environment of the Client that creates,
//! Recovers or Moves it as well (ADR 0019), through the handover: never on a
//! command line, in the worker's own environment or on disk.

use std::env;
use std::ffi::OsString;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use neno_proto::MAX_FRAME_LEN;
use neno_proto::environment::EnvVar;
use rustix::event::{PollFd, PollFlags, Timespec, poll};

use crate::layout::{Layout, ensure_private_dir};
use crate::record::{LOG_FILE, RecipeRecord, SessionId, SessionRecord};
use crate::worker::SavingOptions;

/// How long a worker may take to report that it is ready.
const READY_TIMEOUT: Duration = Duration::from_secs(10);

/// The only variables a worker inherits from whoever creates it. Everything
/// else, such as `SSH_AUTH_SOCK` or the Client's locale, stays behind. The
/// test-only boot ID and machine ID overrides go along, so a worker sees
/// the same machine as its creator; the worker gives its shell none of
/// these but the first four. So do the test-only prompt timeout of the
/// command runner and build identity.
const WORKER_ENV: [&str; 12] = [
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "XDG_RUNTIME_DIR",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    crate::identity::BOOT_ID_OVERRIDE,
    crate::layout::MACHINE_ID_OVERRIDE,
    crate::worker::PROMPT_TIMEOUT_OVERRIDE,
    crate::release::BUILD_OVERRIDE,
];

/// The new Session's size, name and limits, and what a Recipe's Tab gives
/// it (see [`crate::recipe`]).
#[derive(Clone, Debug)]
pub struct CreateOptions {
    /// Width in cells.
    pub cols: u16,
    /// Height in cells.
    pub rows: u16,
    /// Bytes of recent output the worker keeps for replay.
    pub replay_buffer: usize,
    /// The Session's name, if it has one.
    pub name: Option<String>,
    /// How the worker saves the Session's screen.
    pub saving: SavingOptions,
    /// Where the shell starts, as written; `None` for the home directory.
    pub directory: Option<PathBuf>,
    /// Commands the worker types into the shell. They reach it on its
    /// standard input, never its command line.
    pub commands: Vec<String>,
    /// The Recipe and Tab that create the Session.
    pub recipe: Option<RecipeRecord>,
    /// The Local Host's environment for the shell, checked (ADR 0019; see
    /// [`crate::worker::shell::LoginShell::adopt`]); empty for none. Like
    /// the commands, it reaches the worker on its standard input. Its
    /// `Debug` leaves the values out ([`EnvVar`]).
    pub environment: Vec<EnvVar>,
}

/// What a worker reads on its standard input before anything else, when
/// its creator has something for it: one Protobuf message, written and
/// closed by the creator, kept only in the worker's memory. Creator and
/// worker are always the same binary. Its `Debug` leaves the
/// environment's values out ([`EnvVar`]).
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Handover {
    /// Commands to type into a new Session's shell.
    #[prost(string, repeated, tag = "1")]
    pub commands: Vec<String>,
    /// The Local Host's environment for the shell.
    #[prost(message, repeated, tag = "2")]
    pub environment: Vec<EnvVar>,
}

impl Handover {
    /// The most bytes a handover takes: a frame's worth, more than the
    /// commands' and the environment's limits together.
    pub const MAX_LEN: u64 = MAX_FRAME_LEN as u64;
}

/// How a worker Recovers a Session ([`recover_worker`]).
#[derive(Debug, Default)]
pub struct RecoverOptions {
    /// The attacher's size; without one the Session keeps the size its
    /// screen was saved at.
    pub size: Option<(u16, u16)>,
    /// The Session is being Moved onto this Release ([`crate::moving`]).
    pub moved: bool,
    /// The Recovering Local Host's environment, checked (see
    /// [`CreateOptions::environment`]); nothing of the old one comes back.
    pub environment: Vec<EnvVar>,
}

/// Starts a worker for a new Session and returns the Session's ID once the
/// worker is ready to be attached.
pub fn create_session(layout: &Layout, options: CreateOptions) -> io::Result<SessionId> {
    ensure_private_dir(&layout.machine_cache_dir())?;
    ensure_private_dir(&layout.sessions_dir())?;
    let session = loop {
        let session = SessionId::generate()?;
        match DirBuilder::new()
            .mode(0o700)
            .create(layout.session_dir(&session))
        {
            Ok(()) => break session,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let session_dir = layout.session_dir(&session);
    let result = start_worker(&session, &session_dir.join(LOG_FILE), &options, None);
    if result.is_err() {
        let _ = fs::remove_dir_all(&session_dir);
    }
    result.map(|()| session)
}

/// Starts a fresh worker for an Interrupted Session in its existing
/// directory, which keeps its state whatever happens. Only
/// [`crate::recover`] and [`crate::moving`] call this, under the Session's
/// lock, with the Session's record. The Session keeps the limits it was
/// created with (the defaults if its record predates them).
pub fn recover_worker(
    layout: &Layout,
    session: &SessionId,
    record: &SessionRecord,
    recover: RecoverOptions,
) -> io::Result<()> {
    // 0 × 0: the saved size.
    let (cols, rows) = recover.size.unwrap_or((0, 0));
    let options = CreateOptions {
        cols,
        rows,
        replay_buffer: record
            .limits
            .map_or(crate::worker::DEFAULT_REPLAY_BUFFER, |limits| {
                usize::try_from(limits.replay_buffer).unwrap_or(usize::MAX)
            }),
        name: None,
        saving: record
            .limits
            .map_or_else(SavingOptions::default, |limits| SavingOptions {
                storage_quota: limits.storage_quota.min(crate::saved::MAX_FILE_LEN),
                snapshot_interval: Duration::from_millis(limits.snapshot_interval_ms),
            }),
        // Recovery never runs commands again (ADR 0017).
        directory: None,
        commands: Vec::new(),
        recipe: None,
        environment: recover.environment,
    };
    let log = layout.session_dir(session).join(LOG_FILE);
    start_worker(
        session,
        &log,
        &options,
        Some(Recovering {
            moved: recover.moved,
        }),
    )
}

/// How a worker Recovers a Session.
struct Recovering {
    /// It Moves the Session onto this Release.
    moved: bool,
}

fn start_worker(
    session: &SessionId,
    log: &std::path::Path,
    options: &CreateOptions,
    recovering: Option<Recovering>,
) -> io::Result<()> {
    let recover = recovering.is_some();
    let log = OpenOptions::new()
        .create_new(!recover)
        .create(recover)
        .append(true)
        .mode(0o600)
        .open(log)?;
    let mut command = Command::new(env::current_exe()?);
    command
        .arg("worker")
        .args(["--session", session.as_str()])
        .args(["--cols", &options.cols.to_string()])
        .args(["--rows", &options.rows.to_string()])
        .args(["--replay-buffer", &options.replay_buffer.to_string()])
        .args(["--storage-quota", &options.saving.storage_quota.to_string()])
        .args([
            "--snapshot-interval-ms",
            &options.saving.snapshot_interval.as_millis().to_string(),
        ]);
    if let Some(Recovering { moved }) = recovering {
        command.arg("--recover");
        if moved {
            command.arg("--moved");
        }
    }
    if let Some(name) = &options.name {
        // One argument, so a name starting with `-` isn't taken for an option.
        command.arg(format!("--name={name}"));
    }
    if let Some(directory) = &options.directory {
        let mut arg = OsString::from("--directory=");
        arg.push(directory);
        command.arg(arg);
    }
    if let Some(recipe) = &options.recipe {
        command
            .arg(format!("--recipe={}", recipe.name))
            .arg(format!("--tab={}", recipe.tab));
    }
    let handover = if options.commands.is_empty() && options.environment.is_empty() {
        None
    } else {
        command.arg("--handover-on-stdin");
        let handover = Handover {
            commands: options.commands.clone(),
            environment: options.environment.clone(),
        };
        Some(prost::Message::encode_to_vec(&handover))
    };
    command
        .env_clear()
        .envs(worker_env())
        .current_dir("/")
        .stdin(if handover.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(log);
    let mut child = command.spawn()?;
    // The worker reads them before anything else; a thread, so that a
    // worker that fails first can't block us.
    let handover = child.stdin.take().zip(handover).map(|(mut stdin, json)| {
        thread::spawn(move || {
            let _ = stdin.write_all(&json);
        })
    });
    let report = read_report(child.stdout.take().expect("piped stdout"));
    let ready = matches!(&report, Ok(line) if line == "ready");
    if !ready {
        let _ = child.kill();
    }
    if let Some(handover) = handover {
        let _ = handover.join();
    }
    match report {
        Ok(line) if line == "ready" => {
            reap_in_background(child);
            Ok(())
        }
        Ok(line) => {
            let _ = child.kill();
            let _ = child.wait();
            let reason = line.strip_prefix("error: ").unwrap_or(&line);
            Err(io::Error::other(if reason.is_empty() {
                "the Session's worker exited before it was ready".to_owned()
            } else {
                format!("the Session's worker failed: {reason}")
            }))
        }
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(error)
        }
    }
}

fn worker_env() -> Vec<(&'static str, OsString)> {
    WORKER_ENV
        .iter()
        .filter_map(|&name| env::var_os(name).map(|value| (name, value)))
        .collect()
}

/// Reads the worker's one-line report, or fails after [`READY_TIMEOUT`].
fn read_report(mut stdout: ChildStdout) -> io::Result<String> {
    let deadline = Instant::now() + READY_TIMEOUT;
    let mut report = Vec::new();
    let mut buf = [0u8; 256];
    while !report.contains(&b'\n') {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the Session's worker did not become ready",
            ));
        }
        let timeout = Timespec::try_from(left).expect("a short timeout fits");
        let mut fds = [PollFd::new(&stdout, PollFlags::IN)];
        if poll(&mut fds, Some(&timeout))? == 0 {
            continue;
        }
        match stdout.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => report.extend_from_slice(&buf[..n]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let line = report.split(|&b| b == b'\n').next().unwrap_or_default();
    Ok(String::from_utf8_lossy(line).trim().to_owned())
}

/// Waits for the worker in a thread, so a long-lived creator (the bridge)
/// never leaves a zombie. A short-lived one (`session create`) exits first,
/// and the worker is re-parented.
fn reap_in_background(mut child: Child) {
    thread::spawn(move || {
        let _ = child.wait();
    });
}
