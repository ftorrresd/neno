//! Listing, naming and terminating Sessions from the command line:
//! `neno-server session list`, `session rename` and `session terminate`.
//!
//! There is no daemon to ask (ADR 0001). A listing reads every Session
//! record on this machine, and asks each running worker over its socket for
//! what only the worker knows: how many connections are attached, and where
//! the shell is now. A record whose worker is not running is listed as
//! Interrupted; its saved state is kept. Listing never deletes a Session.
//!
//! Renaming is a request to the Session's worker, because only the worker
//! writes the Session's metadata. A Session whose worker is not running
//! can't be renamed.
//!
//! Terminating is a request to the worker too: it hangs up the shell and
//! every program in the Session, kills what is left after a grace period,
//! deletes the Session's state and replies once the Session has Ended. An
//! Interrupted Session has no shell left to end, so terminating it just
//! deletes its saved state, under the Session's recovery lock (see
//! [`crate::recover`]).

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use neno_proto::{
    Alert, Body, DescribeSession, Envelope, ErrorCode, Hello, PROTOCOL_REVISION, PromptState,
    RenameSession, SessionInfo, Terminate, read_frame, write_frame,
};

use crate::connect::{ConnectError, connect_in};
use crate::identity;
use crate::layout::Layout;
use crate::record::{RecipeRecord, SessionId, SessionRecord};
use crate::recover;
use crate::release::ReleaseIdentity;

/// How long a worker may take to answer a request.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a terminated Session may take to End: the worker's grace
/// period, then killing what is left, with plenty to spare.
const TERMINATE_TIMEOUT: Duration = Duration::from_secs(30);

/// A Session's lifecycle state, as a listing sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Its worker runs. With no attachers it is detached, not Ended.
    Running,
    /// Its record and saved state are there, but its worker is not running.
    Interrupted,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Interrupted => "interrupted",
        }
    }
}

/// What Interrupted a Session: how its worker stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interruption {
    /// The Host rebooted (or shut down) since the worker started.
    Reboot,
    /// SIGTERM stopped the worker while the Host kept running, at `at`
    /// (seconds since the Unix epoch): someone, or a policy that ends
    /// processes at logout, stopped it.
    Stopped {
        /// When.
        at: u64,
    },
    /// The worker died without a word while the Host kept running:
    /// SIGKILL, running out of memory, or a crash.
    Killed,
}

impl Interruption {
    /// What a record whose worker isn't running says about why.
    pub fn of(record: &SessionRecord) -> Interruption {
        let rebooted = identity::boot_id().map_or(true, |boot| boot != record.worker.boot_id);
        match &record.stopped {
            _ if rebooted => Interruption::Reboot,
            Some(stopped) => Interruption::Stopped { at: stopped.at },
            None => Interruption::Killed,
        }
    }
}

/// One Session in a listing.
#[derive(Clone, Debug)]
pub struct SessionSummary {
    /// The Session's ID.
    pub session_id: SessionId,
    /// Its name, if it has one.
    pub name: Option<String>,
    /// Whether its worker runs.
    pub state: State,
    /// The Release that runs (or ran) it.
    pub release_id: String,
    /// The shell's working directory, as last known.
    pub cwd: Option<PathBuf>,
    /// How many connections are attached; `None` if the worker is not
    /// running or did not answer.
    pub attachers: Option<u32>,
    /// When it was created, in seconds since the Unix epoch.
    pub created_at: u64,
    /// What its shell's integration last reported at a prompt; `None` if
    /// it hasn't, or the worker is not running.
    pub prompt: Option<PromptState>,
    /// Why it is Interrupted; `None` while it runs.
    pub interruption: Option<Interruption>,
    /// The Recipe and Tab that created it, if one did.
    pub recipe: Option<RecipeRecord>,
    /// The Alerts its worker remembers (raised while nothing was attached).
    pub alerts: Vec<Alert>,
    /// When something last attached to it, if anything did.
    pub attached_at: Option<u64>,
}

/// Every Session on this machine, oldest first.
pub fn list_sessions(layout: &Layout) -> io::Result<Vec<SessionSummary>> {
    let entries = match fs::read_dir(layout.sessions_dir()) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut sessions = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Some(session) = entry
            .file_name()
            .to_str()
            .and_then(|name| SessionId::parse(name).ok())
        else {
            continue;
        };
        let record = match SessionRecord::read(&entry.path()) {
            Ok(record) => record,
            // Still being created, or deleted while we looked.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                eprintln!("neno-server: skipping Session {session}: {error}");
                continue;
            }
        };
        sessions.extend(summarise(layout, session, record));
    }
    sessions.sort_by(|a, b| {
        (a.created_at, a.session_id.as_str()).cmp(&(b.created_at, b.session_id.as_str()))
    });
    Ok(sessions)
}

/// One Session, as [`list_sessions`] shows it; `None` if there is no such
/// Session (any more).
pub fn summary(layout: &Layout, session: &SessionId) -> io::Result<Option<SessionSummary>> {
    match SessionRecord::read(&layout.session_dir(session)) {
        Ok(record) => Ok(summarise(layout, session.clone(), record)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// A Session as its record shows it, completed by its worker if it runs.
/// `None` if it Ended while we looked.
fn summarise(layout: &Layout, session: SessionId, record: SessionRecord) -> Option<SessionSummary> {
    let interruption = Interruption::of(&record);
    let mut summary = SessionSummary {
        session_id: session,
        name: record.name,
        state: State::Interrupted,
        release_id: record.release_id,
        cwd: record.cwd,
        attachers: None,
        created_at: record.created_at,
        prompt: None,
        interruption: Some(interruption),
        recipe: record.recipe,
        alerts: Vec::new(),
        attached_at: record.attached_at,
    };
    if !record.worker.is_running() {
        return Some(summary);
    }
    summary.state = State::Running;
    summary.interruption = None;
    let described = WorkerClient::open(layout, &summary.session_id).and_then(|mut worker| {
        worker.request(Body::DescribeSession(DescribeSession {}), REPLY_TIMEOUT)
    });
    match described {
        Ok(Body::SessionInfo(info)) => {
            summary.name = Some(info.name).filter(|name| !name.is_empty());
            summary.cwd = Some(PathBuf::from(OsStr::from_bytes(&info.cwd)))
                .filter(|cwd| !cwd.as_os_str().is_empty())
                .or(summary.cwd);
            summary.attachers = Some(info.attachers);
            summary.prompt = info.prompt;
            summary.alerts = info.alerts;
        }
        Err(RequestError::Connect(ConnectError::NoSuchSession(_))) => return None,
        Err(RequestError::Connect(ConnectError::NotRunning(_))) => {
            summary.state = State::Interrupted;
            summary.interruption = Some(interruption);
        }
        Ok(_) => eprintln!(
            "neno-server: Session {} gave an unexpected reply",
            summary.session_id
        ),
        Err(error) => eprintln!(
            "neno-server: Session {} did not answer: {error}",
            summary.session_id
        ),
    }
    Some(summary)
}

/// Runs `neno-server session list`.
pub fn run_list(json: bool) -> ExitCode {
    let sessions = match Layout::from_env().and_then(|layout| list_sessions(&layout)) {
        Ok(sessions) => sessions,
        Err(error) => {
            eprintln!("neno-server: cannot list Sessions: {error}");
            return ExitCode::FAILURE;
        }
    };
    let text = if json {
        list_json(&sessions)
    } else {
        list_table(&sessions)
    };
    match io::stdout().write_all(text.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn list_json(sessions: &[SessionSummary]) -> String {
    let entries: Vec<serde_json::Value> = sessions
        .iter()
        .map(|session| {
            serde_json::json!({
                "session_id": session.session_id.as_str(),
                "name": session.name,
                "state": session.state.as_str(),
                "release_id": session.release_id,
                "cwd": session.cwd.as_ref().map(|cwd| cwd.to_string_lossy()),
                "attachers": session.attachers,
                "created_at": session.created_at,
                "prompt": session.prompt.as_ref().map(|prompt| serde_json::json!({
                    "shell": prompt.shell,
                    "prompts": prompt.prompts,
                    "exit_status": prompt.exit_status,
                    "at_prompt": prompt.at_prompt,
                })),
                "recipe": session.recipe.as_ref().map(|recipe| serde_json::json!({
                    "name": recipe.name,
                    "tab": recipe.tab,
                })),
                "alerts": session.alerts.iter().map(|alert| serde_json::json!({
                    "title": alert.title,
                    "body": alert.body,
                    "command_failed": alert.command_failed.as_ref().map(|failed| serde_json::json!({
                        "command": failed.command,
                        "exit_status": failed.exit_status,
                    })),
                    "bell": alert.bell.is_some(),
                    "notification": alert.notification.as_ref().map(|shown| serde_json::json!({
                        "title": shown.title,
                        "body": shown.body,
                    })),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&entries).unwrap_or_default();
    text.push('\n');
    text
}

fn list_table(sessions: &[SessionSummary]) -> String {
    let header = ["ID", "NAME", "STATE", "RELEASE", "ATTACHERS", "DIRECTORY"].map(str::to_owned);
    let rows: Vec<[String; 6]> = sessions
        .iter()
        .map(|session| {
            [
                session.session_id.to_string(),
                session.name.clone().unwrap_or_else(|| "-".to_owned()),
                session.state.as_str().to_owned(),
                session.release_id.clone(),
                session
                    .attachers
                    .map_or_else(|| "-".to_owned(), |n| n.to_string()),
                session
                    .cwd
                    .as_ref()
                    .map_or_else(|| "-".to_owned(), |cwd| cwd.to_string_lossy().into_owned()),
            ]
        })
        .collect();
    let mut widths = header.clone().map(|cell| cell.chars().count());
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let mut text = String::new();
    for row in std::iter::once(&header).chain(&rows) {
        let mut line = String::new();
        for (i, cell) in row.iter().enumerate() {
            if i + 1 == row.len() {
                line.push_str(cell);
            } else {
                line.push_str(&format!("{cell:<width$}  ", width = widths[i]));
            }
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text
}

/// Runs `neno-server session rename`.
pub fn run_rename(session: &str, name: &str) -> ExitCode {
    let result = parse_id(session).and_then(|session| {
        let layout = Layout::from_env().map_err(|error| error.to_string())?;
        rename(&layout, &session, name)
            .map_err(|error| format!("cannot rename Session {session}: {error}"))
    });
    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("neno-server: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Names a Session (an empty name removes its name), and returns what it is
/// like now. Only a running worker can do that.
pub fn rename(
    layout: &Layout,
    session: &SessionId,
    name: &str,
) -> Result<SessionInfo, RequestError> {
    let reply = WorkerClient::open(layout, session).and_then(|mut worker| {
        worker.request(
            Body::RenameSession(RenameSession {
                name: name.to_owned(),
                ..RenameSession::default()
            }),
            REPLY_TIMEOUT,
        )
    })?;
    match reply {
        Body::SessionInfo(info) => Ok(info),
        _ => Err(RequestError::Io(io::Error::other(
            "the worker gave an unexpected reply",
        ))),
    }
}

/// Runs `neno-server session terminate`.
pub fn run_terminate(session: &str) -> ExitCode {
    let result = parse_id(session).and_then(|session| {
        let layout = Layout::from_env().map_err(|error| error.to_string())?;
        terminate(&layout, &session)
            .map_err(|error| format!("cannot terminate Session {session}: {error}"))
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("neno-server: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Ends a Session on purpose, and returns once it has Ended and its state
/// is gone.
pub fn terminate(layout: &Layout, session: &SessionId) -> Result<(), RequestError> {
    let dir = layout.session_dir(session);
    // A Session Recovered while we wait for its lock is ended through its
    // new worker: once more round.
    for _ in 0..3 {
        let ended = WorkerClient::open(layout, session).and_then(|mut worker| {
            worker.request(Body::Terminate(Terminate::default()), TERMINATE_TIMEOUT)
        });
        match ended {
            Ok(Body::SessionEnded(_)) => return Ok(()),
            Ok(_) => {
                return Err(RequestError::Io(io::Error::other(
                    "the worker gave an unexpected reply",
                )));
            }
            Err(RequestError::Connect(ConnectError::NotRunning(_))) => {
                if delete_interrupted(&dir)? {
                    // Its worker, which deletes them at the end, is gone.
                    crate::drops::delete(layout, session).map_err(RequestError::Io)?;
                    return Ok(());
                }
            }
            // It Ended by itself while we asked.
            Err(RequestError::Io(_)) if !dir.exists() => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    Err(RequestError::Io(io::Error::other(
        "the Session kept being Recovered while it was being terminated",
    )))
}

/// Deletes an Interrupted Session's saved state, its only remains, under
/// its recovery lock, so a Recovery can't start a worker in it meanwhile.
/// `false` if a Recovery started one before we got the lock.
fn delete_interrupted(dir: &std::path::Path) -> Result<bool, RequestError> {
    let gone = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
    let _lock = match recover::lock(dir) {
        Ok(lock) => lock,
        Err(error) if gone(&error) => return Ok(true),
        Err(error) => return Err(RequestError::Io(error)),
    };
    match SessionRecord::read(dir) {
        Ok(record) if record.worker.is_running() => return Ok(false),
        Err(error) if gone(&error) => return Ok(true),
        _ => {}
    }
    match fs::remove_dir_all(dir) {
        Err(error) if !gone(&error) => Err(RequestError::Io(error)),
        _ => Ok(true),
    }
}

fn parse_id(session: &str) -> Result<SessionId, String> {
    SessionId::parse(session).map_err(|error| error.to_string())
}

/// A connection to a Session's worker for one-off requests. It says `Hello`
/// and never attaches.
pub struct WorkerClient {
    stream: UnixStream,
    next_request: u64,
}

/// Why a request to a worker failed.
#[derive(Debug)]
pub enum RequestError {
    /// The worker couldn't be reached.
    Connect(ConnectError),
    /// The worker refused the request.
    Refused(neno_proto::Error),
    /// The connection failed or closed.
    Io(io::Error),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestError::Connect(error) => write!(f, "{error}"),
            RequestError::Refused(error) => {
                write!(
                    f,
                    "the worker refused: {} ({:?})",
                    error.message,
                    error.code()
                )
            }
            RequestError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for RequestError {}

impl WorkerClient {
    /// Connects to the worker of `session` and exchanges `Hello`.
    pub fn open(layout: &Layout, session: &SessionId) -> Result<WorkerClient, RequestError> {
        WorkerClient::open_in(&layout.session_dir(session), session)
    }

    /// Connects to the worker of `session`, whose state directory is
    /// `dir`, and exchanges `Hello`.
    pub fn open_in(
        dir: &std::path::Path,
        session: &SessionId,
    ) -> Result<WorkerClient, RequestError> {
        let stream = connect_in(dir, session).map_err(RequestError::Connect)?;
        stream
            .set_write_timeout(Some(REPLY_TIMEOUT))
            .map_err(RequestError::Io)?;
        let mut client = WorkerClient {
            stream,
            next_request: 1,
        };
        client.request(Body::Hello(hello()), REPLY_TIMEOUT)?;
        Ok(client)
    }

    /// Sends a request and waits up to `timeout` for its reply, skipping
    /// events and messages this Release doesn't know.
    pub fn request(&mut self, body: Body, timeout: Duration) -> Result<Body, RequestError> {
        let request_id = self.next_request;
        self.next_request += 1;
        self.stream
            .set_read_timeout(Some(timeout))
            .map_err(RequestError::Io)?;
        write_frame(&mut self.stream, &Envelope::request(request_id, body)).map_err(io_error)?;
        loop {
            match read_frame(&mut self.stream) {
                Ok(Some(reply)) if reply.request_id == request_id => {
                    return match reply.body {
                        Some(Body::Error(error)) => Err(RequestError::Refused(error)),
                        Some(body) => Ok(body),
                        None => Err(RequestError::Io(io::Error::other("an empty reply"))),
                    };
                }
                Ok(Some(_)) => {}
                Ok(None) => {
                    return Err(RequestError::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the worker closed the connection",
                    )));
                }
                Err(neno_proto::FrameError::Protocol(error))
                    if error.code == ErrorCode::UnknownMessage => {}
                Err(error) => return Err(io_error(error)),
            }
        }
    }
}

fn io_error(error: neno_proto::FrameError) -> RequestError {
    match error {
        neno_proto::FrameError::Io(error) => RequestError::Io(error),
        neno_proto::FrameError::Protocol(error) => RequestError::Io(io::Error::other(error)),
    }
}

/// What this Release says about itself in `Hello`.
fn hello() -> Hello {
    let release = ReleaseIdentity::current();
    Hello {
        release_id: release.release_id.to_owned(),
        protocol_revision: PROTOCOL_REVISION,
        capabilities: Vec::new(),
        snapshot_format: release.snapshot_format.to_owned(),
        build_sha256: String::new(),
    }
}
