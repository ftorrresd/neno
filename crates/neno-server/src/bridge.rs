//! `neno-server bridge --stdio`: how a Client reaches this machine's
//! Sessions, over an SSH exec channel without a PTY.
//!
//! There is no daemon (ADR 0001): a Client starts one bridge per channel,
//! and each bridge finds workers through their Session records and sockets
//! and connects to them directly. Frames come in on stdin and go out on
//! stdout, and stdout carries nothing else: the bridge moves its own fd 1 to
//! `/dev/null` before anything runs, so a stray print can't corrupt the
//! stream. Diagnostics go to stderr.
//!
//! After `Hello`, the first request decides what the channel is (see "The
//! bridge" in `neno_proto`'s messages):
//!
//! - **Control channel:** `ListSessions`, `CreateSession`, `GetStorage`,
//!   `OpenRecipeSession` (under a lock per Recipe Tab, see
//!   [`crate::recipe::lock`]), `RenameSession`/`Terminate` naming a
//!   Session, `RemoveUnusedReleases`
//!   ([`crate::releases`]), `MoveSession` ([`crate::moving`]) and
//!   `Diagnose` ([`crate::doctor`]). Each request runs on a thread of its
//!   own and is answered by its request ID, so a slow Terminate doesn't
//!   hold up a listing. `Ping` (the Client's heartbeat) is answered with
//!   `Pong` at once, before any of them too.
//! - **Terminal channel:** `Attach`. The bridge connects to the Session's
//!   worker, Recovering the Session first if it is Interrupted
//!   ([`crate::recover`]), passes the Client's own `Hello` and `Attach` on,
//!   and then copies bytes both ways until either side closes. Frames go
//!   through untouched, so the worker sees the Client's snapshot format and
//!   fields this Release may not know. A running Session of another Release
//!   is refused with `OtherRelease`: each Session is served by the bridge of
//!   its own Release (ADR 0009). An Interrupted one is Recovered onto this
//!   Release: Clients attach Interrupted Sessions through the newest
//!   Release's bridge. If another bridge Recovered it first, onto another
//!   Release, it is refused like any running Session of another Release.
//!
//! The total storage quota is checked when a Client asks (`GetStorage`,
//! which the Client sends when it connects) and before every new Session:
//! while neno's saved state is over the quota, `CreateSession` is refused
//! with `StorageFull`.
//!
//! A bridge the Local Host's Client started has
//! [`LOCAL_HOST_MARKER`] in its environment (ADR 0019). Only such a bridge
//! uses the environment a `CreateSession`, a Recovering `Attach` or a
//! `MoveSession` carries, for the new shell; it refuses one that is too big
//! or that a shell can't be given with `InvalidArgument`. Any other bridge
//! ignores it, so a remote Session keeps the environment sshd gives it.
//! The environment goes to the worker on its stdin (see [`crate::create`])
//! and is never stored. An `Attach` frame passed on to a running worker
//! still holds it; the worker ignores it.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use neno_proto::{
    Attach, Body, Diagnosis, Envelope, ErrorCode, FindingSeverity, Hello, LENGTH_PREFIX_LEN,
    PROTOCOL_REVISION, Pong, ProtocolError, RecipeLink, RecipeSessionOpened, ReleasesRemoved,
    SessionCreated, SessionEnded, SessionList, SessionMoved, SessionState, Storage, decode_payload,
    frame_len,
};

use neno_proto::environment::{EnvVar, LOCAL_HOST_MARKER, check_environment};

use crate::connect::{ConnectError, connect};
use crate::create::{self, CreateOptions};
use crate::doctor::{self, Severity};
use crate::layout::Layout;
use crate::moving::{MoveError, move_session};
use crate::record::{SessionId, SessionRecord, session_name};
use crate::release::ReleaseIdentity;
use crate::sessions::{self, Interruption, RequestError, SessionSummary, State};
use crate::{drops, recipe, recover, releases, storage, worker};

/// The most control requests a channel serves at once, each on a thread of
/// its own; more are refused with [`ErrorCode::Busy`].
const MAX_REQUESTS_IN_FLIGHT: usize = 16;

/// How long a worker may take to answer the bridge's `Hello`.
const WORKER_HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// The most bytes copied in one go between the channel and a worker.
const COPY_CHUNK: usize = 64 * 1024;

/// The largest width or height a new Session may have.
const MAX_CELLS: u32 = 4096;

/// Arguments of `neno-server bridge`.
#[derive(Clone, Debug)]
pub struct BridgeArgs {
    /// The most bytes neno's saved state on this machine may take before
    /// new Sessions are refused.
    pub storage_quota: u64,
}

/// What every request needs.
struct Shared {
    layout: Result<Layout, String>,
    storage_quota: u64,
    output: Output,
    /// The Local Host's Client started this bridge
    /// ([`neno_proto::environment::LOCAL_HOST_MARKER`]): its environment
    /// is used.
    local_host: bool,
}

/// The channel's stdout. Each frame is written whole under the lock.
struct Output(Mutex<File>);

impl Output {
    fn send(&self, envelope: &Envelope) {
        match neno_proto::encode_frame(envelope) {
            Ok(frame) => {
                let mut out = self.0.lock().unwrap_or_else(|e| e.into_inner());
                if let Err(error) = out.write_all(&frame) {
                    eprintln!("neno-server bridge: cannot write to the channel: {error}");
                }
            }
            Err(error) => eprintln!("neno-server bridge: cannot encode a reply: {error}"),
        }
    }
}

/// Runs a bridge on stdin and stdout until the Client closes the channel,
/// or the worker of an attached Session closes its connection.
pub fn run(args: BridgeArgs) -> ExitCode {
    let (input, output) = match take_stdio() {
        Ok(stdio) => stdio,
        Err(error) => {
            eprintln!("neno-server bridge: cannot use its standard streams: {error}");
            return ExitCode::FAILURE;
        }
    };
    let shared = Arc::new(Shared {
        layout: Layout::from_env().map_err(|error| error.to_string()),
        storage_quota: args.storage_quota,
        output: Output(Mutex::new(output)),
        local_host: std::env::var_os(LOCAL_HOST_MARKER).is_some(),
    });
    serve(&shared, BufReader::with_capacity(COPY_CHUNK, input))
}

/// The channel's two ends as files of our own, with fd 1 pointed at
/// `/dev/null` so only frames reach the channel.
pub(crate) fn take_stdio() -> io::Result<(File, File)> {
    let input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let output = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    rustix::stdio::dup2_stdout(File::open("/dev/null")?)?;
    Ok((input, output))
}

fn serve(shared: &Arc<Shared>, mut input: BufReader<File>) -> ExitCode {
    let mut peer: Option<(Hello, Vec<u8>)> = None;
    // Set by the first request that makes this a control channel.
    let mut control = false;
    let mut running: Vec<JoinHandle<()>> = Vec::new();
    loop {
        let (frame, envelope) = match read_raw_frame(&mut input) {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(Received::Refused(error)) => {
                shared.output.send(&error.to_envelope());
                if error.is_fatal() {
                    return ExitCode::FAILURE;
                }
                continue;
            }
            Err(Received::Io(error)) => {
                eprintln!("neno-server bridge: reading the channel failed: {error}");
                break;
            }
        };
        let request_id = envelope.request_id;
        let Some(body) = envelope.body else { continue };
        if hidden(&body) {
            // As a Release that doesn't know the message: it decodes no body.
            continue;
        }
        let refusal = match (&peer, body) {
            (None, Body::Hello(hello)) => {
                shared
                    .output
                    .send(&Envelope::request(request_id, Body::Hello(own_hello())));
                // A Client connected: nothing else cleans up old Drops
                // (ADR 0001). Off the channel's way.
                if let Ok(layout) = &shared.layout {
                    let layout = layout.clone();
                    thread::spawn(move || drops::clean_up(&layout, SystemTime::now()));
                }
                peer = Some((hello, frame));
                None
            }
            (None, _) => Some(unexpected(request_id, "send hello first")),
            // The Client's heartbeat: answered at once, on any channel that
            // isn't a terminal channel yet.
            (Some(_), Body::Ping(_)) => {
                shared
                    .output
                    .send(&Envelope::request(request_id, Body::Pong(Pong {})));
                None
            }
            (Some(_), Body::Hello(_)) => {
                Some(unexpected(request_id, "hello was already exchanged"))
            }
            (Some(_), Body::Attach(_)) if control => Some(unexpected(
                request_id,
                "attach on a channel of its own: this one has made other requests",
            )),
            (Some((_, hello_frame)), Body::Attach(attach)) => {
                match open_session(shared, hello_frame, &frame, request_id, &attach) {
                    Ok(worker) => return pipe(input, &shared.output, worker),
                    Err(error) => Some(error),
                }
            }
            (
                Some(_),
                body @ (Body::ListSessions(_)
                | Body::CreateSession(_)
                | Body::GetStorage(_)
                | Body::RenameSession(_)
                | Body::Terminate(_)
                | Body::RemoveUnusedReleases(_)
                | Body::MoveSession(_)
                | Body::Diagnose(_)
                | Body::OpenRecipeSession(_)),
            ) => {
                control = true;
                running.retain(|handle| !handle.is_finished());
                if running.len() >= MAX_REQUESTS_IN_FLIGHT {
                    shared.output.send(
                        &ProtocolError::new(
                            ErrorCode::Busy,
                            request_id,
                            format!(
                                "the bridge is already serving {MAX_REQUESTS_IN_FLIGHT} requests: \
                                 try again once one has finished"
                            ),
                        )
                        .to_envelope(),
                    );
                    continue;
                }
                let shared = shared.clone();
                running.push(thread::spawn(move || {
                    let reply = match handle(&shared, request_id, body) {
                        Ok(body) => Envelope::request(request_id, body),
                        Err(error) => error.to_envelope(),
                    };
                    shared.output.send(&reply);
                }));
                None
            }
            (Some(_), Body::Error(error)) => {
                eprintln!(
                    "neno-server bridge: the Client reported error {}: {}",
                    error.code, error.message
                );
                None
            }
            (Some(_), _) => Some(unexpected(
                request_id,
                "a bridge doesn't take this message here",
            )),
        };
        if let Some(error) = refusal {
            shared.output.send(&error.to_envelope());
        }
    }
    // The Client is gone. Let requests in flight finish, so a Session being
    // created is complete before the bridge exits.
    for handle in running {
        let _ = handle.join();
    }
    ExitCode::SUCCESS
}

/// Why a frame couldn't be read.
enum Received {
    Refused(ProtocolError),
    Io(io::Error),
}

/// Reads one frame and returns its bytes along with the envelope.
/// `Ok(None)` at a clean end of stream.
fn read_raw_frame(input: &mut impl Read) -> Result<Option<(Vec<u8>, Envelope)>, Received> {
    let mut prefix = [0u8; LENGTH_PREFIX_LEN];
    let mut filled = 0;
    while filled < prefix.len() {
        match input.read(&mut prefix[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(Received::Io(io::ErrorKind::UnexpectedEof.into())),
            Ok(n) => filled += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Received::Io(error)),
        }
    }
    let len = frame_len(prefix).map_err(Received::Refused)?;
    let mut frame = vec![0u8; LENGTH_PREFIX_LEN + len];
    frame[..LENGTH_PREFIX_LEN].copy_from_slice(&prefix);
    input
        .read_exact(&mut frame[LENGTH_PREFIX_LEN..])
        .map_err(Received::Io)?;
    let envelope = decode_payload(&frame[LENGTH_PREFIX_LEN..]).map_err(Received::Refused)?;
    Ok(Some((frame, envelope)))
}

/// Test-only: a comma-separated list of capabilities the bridge leaves out
/// of its `Hello`, ignoring the requests they cover as a Release without
/// them would, so that tests can check that Clients go by the capabilities
/// a bridge announces.
pub const HIDDEN_CAPABILITIES_OVERRIDE: &str = "NENO_TEST_HIDE_CAPABILITIES";

/// The capabilities [`HIDDEN_CAPABILITIES_OVERRIDE`] hides.
fn hidden_capabilities() -> Vec<String> {
    std::env::var(HIDDEN_CAPABILITIES_OVERRIDE)
        .unwrap_or_default()
        .split(',')
        .filter(|capability| !capability.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether `body` needs a capability [`HIDDEN_CAPABILITIES_OVERRIDE`] hides.
fn hidden(body: &Body) -> bool {
    use neno_proto::capability;
    let needs = match body {
        Body::GetStorage(_) => capability::STORAGE,
        Body::Ping(_) => capability::PING,
        Body::RemoveUnusedReleases(_) => capability::RELEASES,
        Body::MoveSession(_) => capability::MOVE,
        Body::Diagnose(_) => capability::DOCTOR,
        _ => return false,
    };
    hidden_capabilities().iter().any(|hidden| hidden == needs)
}

/// What this bridge says about itself.
fn own_hello() -> Hello {
    let release = ReleaseIdentity::current();
    let hidden = hidden_capabilities();
    Hello {
        release_id: release.release_id.to_owned(),
        protocol_revision: PROTOCOL_REVISION,
        capabilities: neno_proto::capability::BRIDGE
            .iter()
            .filter(|&&capability| !hidden.iter().any(|hidden| hidden == capability))
            .map(|&capability| capability.to_owned())
            .collect(),
        snapshot_format: release.snapshot_format.to_owned(),
        build_sha256: String::new(),
    }
}

fn unexpected(request_id: u64, message: &str) -> ProtocolError {
    ProtocolError::new(ErrorCode::UnexpectedMessage, request_id, message)
}

fn internal(request_id: u64, error: &dyn std::fmt::Display) -> ProtocolError {
    ProtocolError::new(ErrorCode::Internal, request_id, error.to_string())
}

fn layout(shared: &Shared, request_id: u64) -> Result<&Layout, ProtocolError> {
    shared
        .layout
        .as_ref()
        .map_err(|error| internal(request_id, error))
}

fn session_id(request_id: u64, id: &str) -> Result<SessionId, ProtocolError> {
    SessionId::parse(id).map_err(|error| {
        ProtocolError::new(ErrorCode::InvalidArgument, request_id, error.to_string())
    })
}

/// Answers one control request.
fn handle(shared: &Shared, request_id: u64, body: Body) -> Result<Body, ProtocolError> {
    let layout = layout(shared, request_id)?;
    match body {
        Body::ListSessions(_) => {
            let sessions = sessions::list_sessions(layout).map_err(|e| internal(request_id, &e))?;
            Ok(Body::SessionList(SessionList {
                sessions: sessions.iter().map(summary_message).collect(),
            }))
        }
        Body::CreateSession(request) => create_session(shared, layout, request_id, &request),
        Body::OpenRecipeSession(request) => {
            open_recipe_session(shared, layout, request_id, request.create)
        }
        Body::GetStorage(_) => Ok(Body::Storage(Storage {
            used: storage::used(layout),
            quota: shared.storage_quota,
        })),
        Body::RenameSession(rename) => {
            let session = session_id(request_id, &rename.session_id)?;
            sessions::rename(layout, &session, &rename.name)
                .map(Body::SessionInfo)
                .map_err(|error| refused(request_id, &session, error))
        }
        Body::Terminate(terminate) => {
            let session = session_id(request_id, &terminate.session_id)?;
            sessions::terminate(layout, &session)
                .map_err(|error| refused(request_id, &session, error))?;
            Ok(Body::SessionEnded(SessionEnded {
                terminated: true,
                ..SessionEnded::default()
            }))
        }
        Body::RemoveUnusedReleases(_) => releases::remove_unused(layout)
            .map(|release_ids| Body::ReleasesRemoved(ReleasesRemoved { release_ids }))
            .map_err(|error| internal(request_id, &format!("cannot remove Releases: {error}"))),
        Body::MoveSession(request) => {
            let session = session_id(request_id, &request.session_id)?;
            let environment = environment(shared, request_id, &request.environment)?;
            move_session(layout, &session, environment).map_err(|error| {
                let code = match &error {
                    MoveError::NoSuchSession(_) => ErrorCode::NoSuchSession,
                    MoveError::NotOlder { .. } => ErrorCode::InvalidArgument,
                    MoveError::Io { .. } => ErrorCode::Internal,
                };
                ProtocolError::new(code, request_id, error.to_string())
            })?;
            let summary = sessions::summary(layout, &session)
                .map_err(|e| internal(request_id, &e))?
                .ok_or_else(|| internal(request_id, &"the Moved Session ended at once"))?;
            Ok(Body::SessionMoved(SessionMoved {
                session: Some(Box::new(summary_message(&summary))),
            }))
        }
        Body::Diagnose(_) => Ok(Body::Diagnosis(diagnosis())),
        _ => Err(unexpected(request_id, "not a control request")),
    }
}

/// A failed request to a worker, as the Client hears it.
fn refused(request_id: u64, session: &SessionId, error: RequestError) -> ProtocolError {
    match error {
        RequestError::Connect(ConnectError::NoSuchSession(_)) => ProtocolError::new(
            ErrorCode::NoSuchSession,
            request_id,
            format!("there is no Session {session} on this machine"),
        ),
        RequestError::Connect(ConnectError::NotRunning(_)) => ProtocolError::new(
            ErrorCode::SessionNotRunning,
            request_id,
            format!("Session {session} is Interrupted: its shell is not running"),
        ),
        RequestError::Refused(error) => ProtocolError::new(error.code(), request_id, error.message),
        error => internal(request_id, &error),
    }
}

fn create_session(
    shared: &Shared,
    layout: &Layout,
    request_id: u64,
    request: &neno_proto::CreateSession,
) -> Result<Body, ProtocolError> {
    let size_ok = |n: u32| (1..=MAX_CELLS).contains(&n);
    if !size_ok(request.cols) || !size_ok(request.rows) {
        return Err(ProtocolError::new(
            ErrorCode::InvalidArgument,
            request_id,
            format!(
                "a size of {}x{} is outside 1x1 to {MAX_CELLS}x{MAX_CELLS}",
                request.cols, request.rows
            ),
        ));
    }
    let name = session_name(&request.name).map_err(|error| {
        ProtocolError::new(ErrorCode::InvalidArgument, request_id, error.to_string())
    })?;
    let invalid = |error: recipe::InvalidStart| {
        ProtocolError::new(ErrorCode::InvalidArgument, request_id, error.to_string())
    };
    let directory = recipe::starting_directory(&request.directory).map_err(invalid)?;
    recipe::check_commands(&request.commands).map_err(invalid)?;
    let recipe = recipe::recipe_link(&request.recipe, &request.tab).map_err(invalid)?;
    let environment = environment(shared, request_id, &request.environment)?;
    let used = storage::used(layout);
    if used > shared.storage_quota {
        return Err(ProtocolError::new(
            ErrorCode::StorageFull,
            request_id,
            format!(
                "neno's saved state on this machine takes {} MiB, more than its quota of {} MiB; \
                 terminate Sessions you no longer need",
                used.div_ceil(1024 * 1024),
                shared.storage_quota / (1024 * 1024)
            ),
        ));
    }
    let options = CreateOptions {
        cols: request.cols as u16,
        rows: request.rows as u16,
        name,
        replay_buffer: worker::DEFAULT_REPLAY_BUFFER,
        saving: worker::SavingOptions::default(),
        directory,
        commands: request.commands.clone(),
        recipe,
        environment,
    };
    let session = create::create_session(layout, options).map_err(|e| internal(request_id, &e))?;
    let summary = sessions::summary(layout, &session)
        .map_err(|e| internal(request_id, &e))?
        .ok_or_else(|| internal(request_id, &"the new Session ended at once"))?;
    Ok(Body::SessionCreated(SessionCreated {
        session: Some(Box::new(summary_message(&summary))),
    }))
}

/// The Client's environment for a new, Recovered or Moved Session's shell
/// (ADR 0019), if this is the Local Host's bridge; ignored otherwise, so a
/// remote Session keeps the environment sshd gives it. Refused with
/// `InvalidArgument` if it is too big or has a variable a shell can't be
/// given.
fn environment(
    shared: &Shared,
    request_id: u64,
    environment: &[EnvVar],
) -> Result<Vec<(OsString, OsString)>, ProtocolError> {
    if !shared.local_host {
        return Ok(Vec::new());
    }
    check_environment(environment)
        .map_err(|error| ProtocolError::new(ErrorCode::InvalidArgument, request_id, error))?;
    Ok(environment
        .iter()
        .map(|var| {
            (
                OsString::from_vec(var.name.clone()),
                OsString::from_vec(var.value.clone()),
            )
        })
        .collect())
}

/// The Session of a Recipe's Tab: the one that records it, else a new one.
/// Looking and creating happen under the Tab's lock on this machine, so
/// two Clients opening the Recipe at once create one Session.
fn open_recipe_session(
    shared: &Shared,
    layout: &Layout,
    request_id: u64,
    create: Option<neno_proto::CreateSession>,
) -> Result<Body, ProtocolError> {
    let invalid =
        |message: String| ProtocolError::new(ErrorCode::InvalidArgument, request_id, message);
    let create = create.ok_or_else(|| invalid("no Session to create was given".to_owned()))?;
    let link = recipe::recipe_link(&create.recipe, &create.tab)
        .map_err(|error| invalid(error.to_string()))?
        .ok_or_else(|| invalid("a Recipe's Session needs the Recipe's and Tab's names".into()))?;
    let _lock = recipe::lock(layout, &link).map_err(|error| {
        internal(
            request_id,
            &format!("cannot lock the Recipe's Tab: {error}"),
        )
    })?;
    let sessions = sessions::list_sessions(layout).map_err(|e| internal(request_id, &e))?;
    if let Some(session) = recipe::session_of(sessions, &link) {
        return Ok(Body::RecipeSessionOpened(RecipeSessionOpened {
            session: Some(Box::new(summary_message(&session))),
            created: false,
        }));
    }
    match create_session(shared, layout, request_id, &create)? {
        Body::SessionCreated(created) => Ok(Body::RecipeSessionOpened(RecipeSessionOpened {
            session: created.session,
            created: true,
        })),
        _ => Err(internal(request_id, &"creating a Session gave no Session")),
    }
}

fn summary_message(summary: &SessionSummary) -> neno_proto::SessionSummary {
    use std::os::unix::ffi::OsStrExt;
    neno_proto::SessionSummary {
        session_id: summary.session_id.as_str().to_owned(),
        name: summary.name.clone().unwrap_or_default(),
        state: match summary.state {
            State::Running => SessionState::Running,
            State::Interrupted => SessionState::Interrupted,
        } as i32,
        release_id: summary.release_id.clone(),
        cwd: summary
            .cwd
            .as_ref()
            .map(|cwd| cwd.as_os_str().as_bytes().to_vec())
            .unwrap_or_default(),
        attachers: summary.attachers,
        created_at: summary.created_at,
        recipe: summary.recipe.as_ref().map(|recipe| RecipeLink {
            recipe: recipe.name.clone(),
            tab: recipe.tab.clone(),
        }),
        alerts: summary.alerts.clone(),
        attached_at: summary.attached_at,
        at_prompt: summary
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.at_prompt),
        interruption: match summary.interruption {
            None => neno_proto::Interruption::Unspecified,
            Some(Interruption::Reboot) => neno_proto::Interruption::Reboot,
            Some(Interruption::Stopped { .. }) => neno_proto::Interruption::Stopped,
            Some(Interruption::Killed) => neno_proto::Interruption::Killed,
        } as i32,
        stopped_at: match summary.interruption {
            Some(Interruption::Stopped { at }) => Some(at),
            _ => None,
        },
    }
}

/// What `neno-server doctor` finds here, for `Diagnose`.
fn diagnosis() -> Diagnosis {
    Diagnosis {
        findings: doctor::diagnose()
            .into_iter()
            .map(|finding| neno_proto::Finding {
                check: finding.check.to_owned(),
                severity: match finding.severity {
                    Severity::Ok => FindingSeverity::Ok,
                    Severity::Warning => FindingSeverity::Warning,
                    Severity::Error => FindingSeverity::Error,
                } as i32,
                summary: finding.summary,
                explanation: finding.explanation,
            })
            .collect(),
    }
}

/// Connects to the worker of the Session `attach` names, Recovering the
/// Session first if it is Interrupted, and passes the Client's `Hello`
/// and `Attach` frames on.
fn open_session(
    shared: &Shared,
    hello_frame: &[u8],
    attach_frame: &[u8],
    request_id: u64,
    attach: &Attach,
) -> Result<UnixStream, ProtocolError> {
    let layout = layout(shared, request_id)?;
    let session = session_id(request_id, &attach.session_id)?;
    let mut stream = match connect(layout, &session) {
        Ok(stream) => {
            check_release(layout, &session, request_id)?;
            stream
        }
        Err(ConnectError::NotRunning(_)) => {
            let size = (attach.cols != 0 || attach.rows != 0).then(|| {
                let clamp = |n: u32| n.clamp(1, MAX_CELLS) as u16;
                (clamp(attach.cols), clamp(attach.rows))
            });
            let environment = environment(shared, request_id, &attach.environment)?;
            recover::recover_session(layout, &session, size, environment).map_err(|error| {
                ProtocolError::new(
                    ErrorCode::SessionNotRunning,
                    request_id,
                    format!("cannot Recover Session {session}: {error}"),
                )
            })?;
            let stream = connect(layout, &session)
                .map_err(|error| refused(request_id, &session, RequestError::Connect(error)))?;
            // Another bridge may have Recovered it first, onto its Release.
            check_release(layout, &session, request_id)?;
            stream
        }
        Err(error) => return Err(refused(request_id, &session, RequestError::Connect(error))),
    };
    let greet = |stream: &mut UnixStream| -> io::Result<Envelope> {
        stream.set_read_timeout(Some(WORKER_HELLO_TIMEOUT))?;
        stream.set_write_timeout(Some(WORKER_HELLO_TIMEOUT))?;
        stream.write_all(hello_frame)?;
        let reply = read_raw_frame(stream).map_err(|error| match error {
            Received::Io(error) => error,
            Received::Refused(error) => io::Error::other(error),
        })?;
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        reply
            .map(|(_, envelope)| envelope)
            .ok_or_else(|| io::Error::other("the worker closed the connection"))
    };
    match greet(&mut stream).map(|reply| reply.body) {
        Ok(Some(Body::Hello(hello))) => check_build(&hello, &session, request_id)?,
        Ok(Some(Body::Error(error))) => {
            return Err(ProtocolError::new(error.code(), request_id, error.message));
        }
        Ok(_) => return Err(internal(request_id, &"the worker did not say hello")),
        Err(error) => {
            return Err(internal(
                request_id,
                &format!("cannot greet the worker of Session {session}: {error}"),
            ));
        }
    }
    stream
        .write_all(attach_frame)
        .map_err(|error| internal(request_id, &error))?;
    Ok(stream)
}

/// Refuses a worker of another build that carries this bridge's Release ID
/// (a rebuilt or replaced binary): its wire format may differ, and piping
/// to it would leave the Client reconnecting for ever.
fn check_build(hello: &Hello, session: &SessionId, request_id: u64) -> Result<(), ProtocolError> {
    let own = crate::release::build_sha256();
    if own.is_empty() || hello.build_sha256 == own {
        return Ok(());
    }
    Err(ProtocolError::new(
        ErrorCode::OtherBuild,
        request_id,
        format!(
            "Session {session} runs a different neno-server build with the same Release ID ({}): \
             this neno can't attach it. Terminate it from the Host (`neno-server session \
             terminate {session}`) or use the neno that started it",
            hello.release_id
        ),
    ))
}

/// Refuses a running Session of another Release: that Release's bridge
/// serves it (ADR 0009).
fn check_release(
    layout: &Layout,
    session: &SessionId,
    request_id: u64,
) -> Result<(), ProtocolError> {
    let record = SessionRecord::read(&layout.session_dir(session))
        .map_err(|error| internal(request_id, &error))?;
    let own = ReleaseIdentity::current().release_id;
    if record.release_id == own {
        return Ok(());
    }
    Err(ProtocolError::new(
        ErrorCode::OtherRelease,
        request_id,
        format!(
            "Session {session} runs on neno-server {}, not {own}: attach it through that \
             Release's bridge",
            record.release_id
        ),
    ))
}

/// Copies the channel to the worker and the worker to the channel until
/// the worker closes its connection.
fn pipe(input: BufReader<File>, output: &Output, worker: UnixStream) -> ExitCode {
    let pending = input.buffer().to_vec();
    let mut input = input.into_inner();
    let mut to_worker = match worker.try_clone() {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("neno-server bridge: {error}");
            return ExitCode::FAILURE;
        }
    };
    thread::spawn(move || {
        let _ = to_worker
            .write_all(&pending)
            .and_then(|()| copy(&mut input, &mut to_worker));
        // The Client closed the channel: the worker sees the connection
        // end, as if the Client had connected directly.
        let _ = to_worker.shutdown(Shutdown::Write);
    });
    let mut from_worker = worker;
    let mut out = output.0.lock().unwrap_or_else(|e| e.into_inner());
    match copy(&mut from_worker, &mut *out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("neno-server bridge: copying the Session's stream failed: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Copies until the reader ends, writing each chunk as soon as it arrives.
fn copy(reader: &mut impl Read, writer: &mut impl Write) -> io::Result<()> {
    let mut buf = vec![0u8; COPY_CHUNK];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => writer.write_all(&buf[..n])?,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}
