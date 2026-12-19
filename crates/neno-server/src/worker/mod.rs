//! `neno-server worker`: the process that owns one Session.
//!
//! It holds the Session's PTY, the login shell running on it, and a headless
//! libghostty-vt terminal fed with everything the shell prints. Attachers
//! connect to its Unix socket and speak framed `neno-proto` messages.
//!
//! Start-up, in order:
//!
//! 1. Detach, before any runtime or thread exists (checked: the worker
//!    refuses to start otherwise): `setsid()` (the worker is
//!    not a process group leader, because [`crate::create`] spawns it as an
//!    ordinary child), then close every inherited descriptor above 2. Its
//!    creator already pointed stdin at `/dev/null` and stderr at the
//!    Session's log.
//! 2. Start a single-threaded tokio runtime.
//! 3. Open the PTY, start the shell, create the terminal, bind the socket and
//!    write the Session record.
//! 4. Report `ready` (or `error: <reason>`) on stdout, then point stdout at
//!    `/dev/null`.
//!
//! A new Session may start its shell in a starting directory, and have
//! commands typed into it once its prompt is ready (`runner`; ADR 0017).
//! A Local Host Session's shell starts from the environment of the Client
//! that creates, Recovers or Moves it (ADR 0019; [`LoginShell::adopt`]
//! says which variables win). The commands and the environment come on the
//! worker's standard input ([`crate::create::Handover`]), before anything
//! else, and are kept only in memory.
//!
//! The Session is Ended when its shell exits or is terminated: its state is
//! deleted. SIGTERM stops the worker instead, as a shutdown does: the
//! journal is synced and the socket removed, but the state stays, and the
//! Session is Interrupted until it is Recovered. A shutdown signals every
//! process at about the same time, so a shell killed by a signal may die
//! just before its worker hears of the shutdown: the worker then waits
//! [`SHUTDOWN_GRACE`] for a SIGTERM before it ends the Session.

mod alerts;
mod clients;
mod control;
mod downloads;
mod integration;
mod outbox;
mod presentation;
pub(crate) mod programs;
mod pty;
mod recovery;
mod replay;
mod runner;
mod saving;
pub mod shell;
mod socket;
mod sync;

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, ExitStatus, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use neno_proto::{
    Alert, Body, ClipboardContent, ClipboardLocation, ClipboardWrite, Envelope, MAX_FRAME_LEN,
    Output, PromptState, Resized, SessionEnded, SessionInfo,
};
use neno_vt::Terminal;
use tokio::net::unix::pipe;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::create::Handover;
use crate::identity::ProcessIdentity;
use crate::layout::Layout;
use crate::recipe;
use crate::record::{
    LimitsRecord, RecipeRecord, SessionId, SessionRecord, ShellRecord, StopRecord, session_name,
};
use crate::release::ReleaseIdentity;
use clients::{ClientEvent, ClientId, Clients};
use integration::Integration;
use presentation::Presentation;
use recovery::{Banner, Recovery};
pub(crate) use replay::DEFAULT_REPLAY_BUFFER;
use replay::ReplayBuffer;
pub(crate) use runner::PROMPT_TIMEOUT_OVERRIDE;
use runner::Runner;
use saving::Saving;
pub(crate) use saving::{DEFAULT_SNAPSHOT_INTERVAL, DEFAULT_STORAGE_QUOTA, SavingOptions};
use shell::LoginShell;
use socket::Listener;

/// The most PTY output read and forwarded in one go.
const READ_CHUNK: usize = 64 * 1024;

/// How long a worker whose shell was killed by a signal waits for its own
/// SIGTERM before it ends the Session: in a shutdown, the shell may go
/// first.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(1);

/// The most input queued for the PTY. Input arriving while it is full is
/// dropped whole, so an escape sequence is never torn.
const PTY_INPUT_MAX: usize = 256 * 1024;

/// Arguments of `neno-server worker`.
#[derive(Clone, Debug)]
pub struct WorkerArgs {
    /// The Session's ID; its directory exists already.
    pub session: String,
    /// Initial width in cells.
    pub cols: u16,
    /// Initial height in cells.
    pub rows: u16,
    /// Bytes of recent events kept for attachers to catch up by replay;
    /// also the most bytes queued for any one attacher.
    pub replay_buffer: usize,
    /// The Session's name, if it starts with one.
    pub name: Option<String>,
    /// How the Session's screen is saved.
    pub saving: SavingOptions,
    /// Recover the Interrupted Session whose directory this is, instead of
    /// starting a new one (see [`crate::recover`]).
    pub recover: bool,
    /// Where a new Session's shell starts, as written (see
    /// [`crate::recipe::resolve_directory`]).
    pub directory: Option<PathBuf>,
    /// The Recipe and Tab that create the Session.
    pub recipe: Option<(String, String)>,
    /// Read a [`crate::create::Handover`] from stdin: the commands to type
    /// into a new shell and the Local Host's environment, as JSON,
    /// array of strings, which the creator writes and closes.
    pub handover_on_stdin: bool,
    /// The Recovery Moves the Session onto this Release (see
    /// [`crate::moving`]).
    pub moved: bool,
}

/// Runs a Session until its shell exits.
pub fn run(args: WorkerArgs) -> ExitCode {
    let handover = if args.handover_on_stdin {
        match read_handover() {
            Ok(handover) => handover,
            Err(error) => return report_failure(&error),
        }
    } else {
        Handover::default()
    };
    if let Err(error) = detach() {
        return report_failure(&error);
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return report_failure(&error),
    };
    // Exit without dropping the runtime: nothing is left to wait for.
    let code = runtime.block_on(async move {
        let worker = match Worker::start(&args, handover) {
            Ok(worker) => worker,
            Err(error) => return report_failure(&error),
        };
        if let Err(error) = report("ready") {
            log(format_args!("cannot report readiness: {error}"));
        }
        // Worked out aside, so the first attach doesn't wait for it (it
        // reads /proc/self/exe, the file this process started from even
        // if an installer replaced it since).
        std::thread::spawn(|| {
            crate::release::build_sha256();
        });
        worker.run().await
    });
    std::process::exit(if code == ExitCode::SUCCESS { 0 } else { 1 });
}

/// Reads what the creator wrote on stdin, then points stdin at
/// `/dev/null`.
fn read_handover() -> io::Result<Handover> {
    let mut json = Vec::new();
    io::stdin().take(Handover::MAX_LEN).read_to_end(&mut json)?;
    rustix::stdio::dup2_stdin(File::open("/dev/null")?)?;
    let handover: Handover = serde_json::from_slice(&json)
        .map_err(|error| io::Error::other(format!("unreadable handover: {error}")))?;
    recipe::check_commands(&handover.commands).map_err(io::Error::other)?;
    Ok(handover)
}

/// Leaves the creator's session and closes what it leaked to us. Refuses
/// once a thread has started: a thread may hold a lock or a descriptor the
/// detached worker would never see released.
fn detach() -> io::Result<()> {
    only_thread()?;
    rustix::process::setsid()?;
    close_inherited_fds()
}

/// Fails unless the calling thread is the process's only one.
fn only_thread() -> io::Result<()> {
    let threads = fs::read_dir("/proc/self/task")?.count();
    if threads == 1 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "the worker must detach before any thread starts, and {threads} run"
        )))
    }
}

/// Closes every descriptor above 2, such as an SSH channel's pipes a shell
/// passed down. Runs before the worker opens anything, so none of them is
/// owned by Rust code. `close_range(2)` needs Linux 5.9, so this lists
/// `/proc/self/fd` instead.
fn close_inherited_fds() -> io::Result<()> {
    let fds: Vec<i32> = fs::read_dir("/proc/self/fd")?
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    // The directory's own descriptor is closed by now, and is in the list:
    // closing it again fails harmlessly.
    for fd in fds.into_iter().filter(|&fd| fd > 2) {
        let _ = nix::unistd::close(fd);
    }
    Ok(())
}

/// Tells the creator how start-up went, then points stdout at `/dev/null`.
fn report(line: &str) -> io::Result<()> {
    let mut stdout = io::stdout();
    writeln!(stdout, "{line}")?;
    stdout.flush()?;
    rustix::stdio::dup2_stdout(File::open("/dev/null")?)?;
    Ok(())
}

fn report_failure(error: &io::Error) -> ExitCode {
    log(format_args!("cannot start: {error}"));
    let _ = report(&format!("error: {error}"));
    ExitCode::FAILURE
}

/// Writes a line to the worker's log (its stderr). Never terminal contents.
fn log(message: std::fmt::Arguments) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    eprintln!("{now} worker {}: {message}", std::process::id());
}

/// The cells a Session measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Size {
    cols: u16,
    rows: u16,
}

struct Worker {
    layout: Layout,
    session: SessionId,
    shell: tokio::process::Child,
    listener: Listener,
    state: SessionState,
}

/// What the event loop's handlers change.
struct SessionState {
    session: SessionId,
    /// The Session's state directory.
    dir: PathBuf,
    /// The Session's metadata, as last written to `dir`. Only this worker
    /// writes it.
    record: SessionRecord,
    /// The PTY master, three times: tokio's pipe types register any
    /// non-blocking descriptor with the reactor (its `AsyncFd` needs
    /// `unsafe`), and the third is for size changes.
    pty_reader: pipe::Receiver,
    pty_writer: pipe::Sender,
    pty_master: OwnedFd,
    /// Answers programs' queries (side effects on, ADR 0006).
    terminal: Terminal,
    size: Size,
    /// What queries are answered from: the last facts the attacher in
    /// Control sent, or the fallback.
    presentation: Presentation,
    /// The Session's generation: every event carries it.
    generation: u64,
    /// The sequence number of the last event.
    sequence: u64,
    replay: ReplayBuffer,
    /// Writes the snapshots and the journal.
    saving: Saving,
    pty_input: VecDeque<u8>,
    pty_open: bool,
    clients: Clients,
    /// Connections that asked to terminate the Session, with their request
    /// IDs. Each gets a `SessionEnded` reply once it has Ended.
    terminate_requests: Vec<(ClientId, u64)>,
    /// The worker's end of the shell's integration, if it has one.
    integration: Option<Integration>,
    /// What the shell's integration last reported at a prompt.
    prompt: Option<PromptState>,
    /// The working directory the shell's integration last reported, as
    /// attachers heard it.
    shell_cwd: Option<PathBuf>,
    /// Types the commands the Session was created with, while it does.
    runner: Option<Runner>,
    /// Alerts raised while nothing was attached, oldest first.
    alerts: Vec<Alert>,
    /// When the bell last raised an Alert.
    last_bell: Option<Instant>,
}

impl Worker {
    fn start(args: &WorkerArgs, handover: Handover) -> io::Result<Worker> {
        // Recovery never runs commands again (ADR 0017).
        let mut commands = if args.recover {
            Vec::new()
        } else {
            handover.commands
        };
        let layout = Layout::from_env()?;
        let session = SessionId::parse(&args.session).map_err(io::Error::other)?;
        let dir = layout.session_dir(&session);
        if !dir.is_dir() {
            return Err(io::Error::other(format!(
                "the Session directory {} is missing",
                dir.display()
            )));
        }
        // Recovering: what the Session's last worker left.
        let mut recovery = if args.recover {
            Some(Recovery::read(&dir, &session, args.moved)?)
        } else {
            None
        };
        let name = match (&recovery, &args.name) {
            (Some(recovery), _) => recovery.previous.name.clone(),
            (None, Some(name)) => session_name(name).map_err(io::Error::other)?,
            (None, None) => None,
        };
        // A Recovered Session keeps its saved size unless the attacher
        // that Recovers it gave one.
        let size = match (args.cols, args.rows) {
            (0, _) | (_, 0) => recovery
                .as_ref()
                .and_then(Recovery::saved_size)
                .unwrap_or(Size { cols: 80, rows: 24 }),
            (cols, rows) => Size { cols, rows },
        };
        let mut login = LoginShell::for_session(&session)?;
        login.adopt(
            handover
                .environment
                .into_iter()
                .map(|(name, value)| (OsString::from_vec(name), OsString::from_vec(value))),
        );
        // Lines for a new Session's screen, before the shell's first output.
        let mut banner = Vec::new();
        if recovery.is_none()
            && let Some(directory) = &args.directory
        {
            let directory = recipe::resolve_directory(directory, &login.home);
            if recovery::usable_directory(&directory) {
                if recipe::names_itself(&directory) {
                    login
                        .env
                        .push(("PWD".to_owned(), directory.clone().into_os_string()));
                }
                login.cwd = directory;
            } else {
                log(format_args!(
                    "the starting directory {} can't be entered; the shell starts in {}",
                    directory.display(),
                    login.cwd.display()
                ));
                banner.push(format!(
                    "Warning: {} {}, so the shell started in your home directory.",
                    directory.display(),
                    if directory.exists() {
                        "isn't a directory you can enter"
                    } else {
                        "doesn't exist"
                    }
                ));
                if !commands.is_empty() {
                    banner.extend(runner::not_typed(
                        "These commands were meant for it, so neno didn't type them:",
                        &std::mem::take(&mut commands),
                    ));
                }
            }
        }
        let mut cwd_warning = None;
        if let Some(recovery) = &recovery {
            let (cwd, warning) = recovery.working_directory(&login.cwd);
            if warning.is_none() {
                // The shell names it as the user did, through any symbolic
                // links (shells take `PWD` if it leads to where they are).
                login
                    .env
                    .push(("PWD".to_owned(), cwd.clone().into_os_string()));
            }
            login.cwd = cwd;
            cwd_warning = warning;
        }
        let generation = recovery
            .as_ref()
            .map_or(sync::FIRST_GENERATION, |recovery| recovery.generation);
        let integration =
            integration::prepare(&dir, &login.path).map(|(injection, integration)| {
                login.args = injection.args;
                login.inject(injection.env);
                integration
            });
        if integration.is_none() && !commands.is_empty() {
            let shell = login
                .path
                .file_name()
                .map_or_else(|| "this shell".into(), |name| name.to_string_lossy());
            banner.extend(runner::not_typed(
                &format!(
                    "neno can only type commands into bash or zsh, not {shell}, \
                     so it didn't type these:"
                ),
                &std::mem::take(&mut commands),
            ));
        }
        let presentation = recovery
            .as_ref()
            .and_then(Recovery::presentation)
            .unwrap_or_else(Presentation::fallback);
        let mut terminal = match &mut recovery {
            Some(recovery) => {
                let banner = Banner {
                    cwd: login.cwd.clone(),
                    history: integration.is_some(),
                    cwd_warning,
                };
                recovery.terminal(size, &banner)
            }
            None => Terminal::new(size.cols, size.rows),
        }
        .map_err(io::Error::other)?;
        terminal.set_side_effects(true).map_err(io::Error::other)?;
        presentation
            .apply(&mut terminal)
            .map_err(io::Error::other)?;
        let pty = pty::open(size.cols, size.rows, presentation.cell)?;
        let shell = spawn_shell(&login, pty.slave)?;
        let shell_pid = shell
            .id()
            .ok_or_else(|| io::Error::other("the shell exited at once"))?;
        let runner = Runner::new(commands, Instant::now(), runner::prompt_timeout());
        let listener = Listener::bind(&layout, &session)?;
        // Written before the record, whose directory sync covers it.
        let saving = match &recovery {
            None => Saving::start(&dir, &session, args.saving, generation, size)?,
            Some(_) => {
                let snapshot = terminal.snapshot().map_err(io::Error::other)?;
                Saving::start_recovered(&dir, &session, args.saving, generation, size, &snapshot)?
            }
        };
        let current = SessionRecord {
            format: SessionRecord::FORMAT,
            session_id: session.as_str().to_owned(),
            release_id: ReleaseIdentity::current().release_id.to_owned(),
            created_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            socket: listener.path.clone(),
            worker: ProcessIdentity::current()?,
            shell: ShellRecord {
                path: login.path.clone(),
                pid: shell_pid,
            },
            name,
            cwd: Some(login.cwd.clone()),
            recipe: args
                .recipe
                .clone()
                .map(|(name, tab)| RecipeRecord { name, tab }),
            presentation: None,
            generation: Some(generation),
            limits: Some(LimitsRecord {
                replay_buffer: args.replay_buffer as u64,
                storage_quota: args.saving.storage_quota,
                snapshot_interval_ms: args.saving.snapshot_interval.as_millis() as u64,
            }),
            stopped: None,
            attached_at: None,
        };
        let record = match recovery {
            None => current,
            // Everything else in the Session's metadata (its creation time,
            // presentation facts, and what later Releases add) stays.
            Some(recovery) => SessionRecord {
                format: current.format,
                release_id: current.release_id,
                socket: current.socket,
                worker: current.worker,
                shell: current.shell,
                cwd: current.cwd,
                generation: current.generation,
                limits: current.limits,
                stopped: None,
                ..recovery.previous
            },
        };
        record.write(&dir)?;
        if let Some(runner) = &runner {
            log(format_args!(
                "{} commands to type once the shell's prompt is ready",
                runner.progress().1
            ));
        }
        log(format_args!(
            "Session {session} {} {} (pid {shell_pid}), generation {generation}, listening at {}",
            if args.recover {
                "Recovered with"
            } else {
                "running"
            },
            login.path.display(),
            listener.path.display()
        ));
        let mut worker = Worker {
            layout,
            shell,
            listener,
            state: SessionState {
                session: session.clone(),
                dir,
                record,
                pty_reader: pipe::Receiver::from_owned_fd_unchecked(pty.master.try_clone()?)?,
                pty_writer: pipe::Sender::from_owned_fd_unchecked(pty.master.try_clone()?)?,
                pty_master: pty.master,
                terminal,
                size,
                presentation,
                generation,
                sequence: 0,
                replay: ReplayBuffer::new(args.replay_buffer),
                saving,
                pty_input: VecDeque::new(),
                pty_open: true,
                clients: Clients::new(args.replay_buffer),
                terminate_requests: Vec::new(),
                integration,
                prompt: None,
                shell_cwd: None,
                runner,
                alerts: Vec::new(),
                last_bell: None,
            },
            session,
        };
        if !banner.is_empty() {
            worker.state.forward_output(&runner::banner(&banner, false));
        }
        Ok(worker)
    }

    async fn run(mut self) -> ExitCode {
        let (events_tx, mut events) = mpsc::channel::<ClientEvent>(64);
        let mut rebind = match signal(SignalKind::user_defined1()) {
            Ok(signal) => signal,
            Err(error) => {
                log(format_args!("cannot handle SIGUSR1: {error}"));
                return ExitCode::FAILURE;
            }
        };
        let mut stopping = match signal(SignalKind::terminate()) {
            Ok(signal) => signal,
            Err(error) => {
                log(format_args!("cannot handle SIGTERM: {error}"));
                return ExitCode::FAILURE;
            }
        };
        let mut buf = vec![0u8; READ_CHUNK];
        // Set once the Session is being terminated, with when to take its
        // next step.
        let mut ending: Option<programs::Ending> = None;
        let mut ending_at: Option<Instant> = None;
        loop {
            let state = &mut self.state;
            let writing = state.pty_open && !state.pty_input.is_empty();
            tokio::select! {
                status = self.shell.wait() => {
                    return self.end(status, ending, &mut stopping).await;
                }
                _ = stopping.recv() => return self.stop().await,
                accepted = self.listener.socket.accept() => match accepted {
                    Ok((stream, _)) => state.clients.accept(stream, &events_tx),
                    Err(error) => log(format_args!("accept failed: {error}")),
                },
                Some(event) = events.recv() => {
                    state.handle(event);
                    if ending.is_none() && !state.terminate_requests.is_empty() {
                        log(format_args!("terminating Session {}", state.session));
                        let started = ending.insert(programs::Ending::start(state.record.shell.pid));
                        ending_at = started.step().map(Instant::from_std);
                    }
                }
                () = sleep_until_or_never(ending_at) => {
                    // The shell hasn't exited yet.
                    ending_at = ending.as_mut().and_then(programs::Ending::step).map(Instant::from_std);
                }
                ready = state.pty_reader.readable(), if state.pty_open => {
                    let n = ready.and_then(|()| read_pty(&state.pty_reader, &mut buf));
                    match n {
                        Ok(n) => state.forward_output(&buf[..n]),
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                        Err(error) => {
                            // EIO: every slave descriptor is closed. The
                            // Session ends when the shell is reaped.
                            if error.raw_os_error() != Some(rustix::io::Errno::IO.raw_os_error()) {
                                log(format_args!("reading the PTY failed: {error}"));
                            }
                            state.pty_open = false;
                        }
                    }
                }
                ready = state.pty_writer.writable(), if writing => {
                    let input = state.pty_input.make_contiguous();
                    match ready.and_then(|()| state.pty_writer.try_write(input)) {
                        Ok(n) => { state.pty_input.drain(..n); }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                        Err(error) => {
                            log(format_args!("writing to the PTY failed: {error}"));
                            state.pty_input.clear();
                        }
                    }
                }
                work = state.saving.next() => state.do_saving(work),
                _ = rebind.recv() => self.rebind(),
                _ = integration::readable(&state.integration) => state.read_prompt_reports(),
                () = sleep_until_or_never(state.runner.as_ref().and_then(Runner::deadline)) => {
                    state.tick_runner();
                }
            }
        }
    }

    /// SIGUSR1: an attacher found no socket at the recorded path. Bind
    /// again, at a fallback path if the old directory can't be re-created.
    fn rebind(&mut self) {
        if self.listener.is_in_place() {
            return;
        }
        match Listener::bind(&self.layout, &self.session) {
            Ok(listener) => {
                log(format_args!(
                    "socket re-created at {}",
                    listener.path.display()
                ));
                self.listener = listener;
                if self.state.record.socket != self.listener.path {
                    self.state.record.socket = self.listener.path.clone();
                    self.state.save_record();
                }
            }
            Err(error) => log(format_args!("cannot re-create the socket: {error}")),
        }
    }

    /// SIGTERM: the machine is shutting down, or someone stopped the
    /// worker. The Session stays, Interrupted: what was saved is synced, the
    /// socket removed and the connections closed, without a word of an end.
    async fn stop(mut self) -> ExitCode {
        log(format_args!(
            "stopped by SIGTERM: Session {} is Interrupted",
            self.session
        ));
        // So that `neno-server doctor` can tell a Session stopped while
        // the Host kept running (at a logout, say) from one a reboot
        // Interrupted.
        self.state.record.stopped = Some(StopRecord {
            signal: "SIGTERM".to_owned(),
            at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        });
        self.state.save_record();
        self.listener.remove_file();
        self.state.saving.flush().await;
        self.state
            .clients
            .close_all(Duration::from_millis(500))
            .await;
        ExitCode::SUCCESS
    }

    /// The shell exited, or was terminated: the Session is Ended. When it
    /// was terminated, the programs left in it are finished off. Attachers
    /// get the last output; then the Session's socket and state are deleted,
    /// and only then is everyone told, so whoever hears of the end no longer
    /// finds the Session. A shell killed by a signal may be a shutdown's
    /// doing: a SIGTERM within [`SHUTDOWN_GRACE`] stops the worker instead.
    async fn end(
        mut self,
        status: io::Result<ExitStatus>,
        ending: Option<programs::Ending>,
        stopping: &mut tokio::signal::unix::Signal,
    ) -> ExitCode {
        let state = &mut self.state;
        let terminated = ending.is_some();
        if let Some(ending) = ending {
            ending.finish().await;
        }
        let mut buf = vec![0u8; READ_CHUNK];
        while state.pty_open {
            match read_pty(&state.pty_reader, &mut buf) {
                Ok(n) => state.forward_output(&buf[..n]),
                Err(_) => break,
            }
        }
        let (exit_code, signal) = match &status {
            Ok(status) => (status.code(), status.signal()),
            Err(_) => (None, None),
        };
        // A shell that dies of a signal reports it, or, catching a
        // shutdown's SIGHUP or SIGTERM, exits with 128 plus its number
        // (zsh after SIGHUP). Other statuses above 128 are the user's
        // (`exit 130` after a Ctrl+C): those end the Session at once.
        const CAUGHT_SHUTDOWN: [i32; 2] = [128 + 1, 128 + 15];
        let killed =
            signal.is_some() || exit_code.is_some_and(|code| CAUGHT_SHUTDOWN.contains(&code));
        if !terminated
            && killed
            && tokio::time::timeout(SHUTDOWN_GRACE, stopping.recv())
                .await
                .is_ok()
        {
            return self.stop().await;
        }
        log(format_args!(
            "Session {} ended: exit code {exit_code:?}, signal {signal:?}, terminated {terminated}",
            self.session
        ));
        self.listener.remove_file();
        state.saving.finish().await;
        if let Err(error) = fs::remove_dir_all(&state.dir) {
            log(format_args!("cannot delete the Session's state: {error}"));
        }
        if let Err(error) = crate::drops::delete(&self.layout, &self.session) {
            log(format_args!("cannot delete the Session's Drops: {error}"));
        }
        let ended = SessionEnded {
            exit_code,
            signal,
            terminated,
        };
        let requesters: Vec<ClientId> =
            state.terminate_requests.iter().map(|&(id, _)| id).collect();
        state.clients.broadcast_except(
            Envelope::event(Body::SessionEnded(ended.clone())),
            &requesters,
        );
        for &(id, request_id) in &state.terminate_requests {
            state.clients.send(
                id,
                Envelope::request(request_id, Body::SessionEnded(ended.clone())),
            );
        }
        state.clients.close_all(Duration::from_secs(2)).await;
        ExitCode::SUCCESS
    }
}

/// Whether two paths lead to the same file.
fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// Sleeps until `deadline`, or forever if there is none.
async fn sleep_until_or_never(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Reads what the shell wrote, without blocking. `Ok(0)` never comes back:
/// the end of output is an error (EIO on Linux).
fn read_pty(reader: &pipe::Receiver, buf: &mut [u8]) -> io::Result<usize> {
    match reader.try_read(buf) {
        Ok(0) => Err(io::Error::from_raw_os_error(
            rustix::io::Errno::IO.raw_os_error(),
        )),
        result => result,
    }
}

/// Starts `neno-server exec-shell` on the PTY's slave side, which becomes
/// the login shell.
fn spawn_shell(login: &LoginShell, slave: OwnedFd) -> io::Result<tokio::process::Child> {
    let mut command = tokio::process::Command::new(std::env::current_exe()?);
    command
        .arg("exec-shell")
        .arg(&login.path)
        .arg("--")
        .args(&login.args)
        .env_clear()
        .envs(login.env.iter().map(|(name, value)| (name, value)))
        .current_dir(&login.cwd)
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave))
        .kill_on_drop(true);
    command.spawn()
}

impl SessionState {
    /// Replaces the Session's metadata file with [`SessionState::record`].
    fn save_record(&mut self) {
        if let Err(error) = self.record.write(&self.dir) {
            log(format_args!("cannot update the Session record: {error}"));
        }
        self.saving.others_changed();
    }

    /// What the Session is like now. Refreshes the last known working
    /// directory first.
    fn describe(&mut self) -> SessionInfo {
        self.refresh_cwd();
        SessionInfo {
            session_id: self.session.as_str().to_owned(),
            name: self.record.name.clone().unwrap_or_default(),
            release_id: self.record.release_id.clone(),
            cwd: self
                .record
                .cwd
                .as_ref()
                .map(|cwd| cwd.as_os_str().as_bytes().to_vec())
                .unwrap_or_default(),
            attachers: self.clients.attached(),
            prompt: self.prompt.clone().map(|prompt| PromptState {
                at_prompt: self.shell_in_foreground(),
                ..prompt
            }),
            alerts: self.alerts.clone(),
        }
    }

    /// Reads the shell's working directory and records it if it changed.
    /// The directory the shell last reported at a prompt is kept while it
    /// is the same one: it names it the way the user does, through any
    /// symbolic links.
    fn refresh_cwd(&mut self) {
        let proc_cwd = format!("/proc/{}/cwd", self.record.shell.pid);
        let Ok(cwd) = fs::read_link(&proc_cwd) else {
            return;
        };
        if let Some(recorded) = &self.record.cwd
            && same_file(recorded, Path::new(&proc_cwd))
        {
            return;
        }
        if self.record.cwd.as_ref() != Some(&cwd) {
            self.record.cwd = Some(cwd);
            self.save_record();
        }
    }

    /// Feeds the shell's output to the terminal and to every attacher, then
    /// acts on what the output asked for.
    fn forward_output(&mut self, data: &[u8]) {
        self.terminal.write(data);
        self.publish(|generation, sequence| {
            Body::Output(Output {
                data: data.to_vec(),
                generation,
                sequence,
            })
        });
        self.pass_on_effects();
    }

    /// Writes the terminal's replies to the PTY, each whole, and passes
    /// clipboard writes to the attacher in Control. Nobody else answers
    /// queries (ADR 0006), so they get answers even while nothing is
    /// attached.
    fn pass_on_effects(&mut self) {
        let replies = self.terminal.take_replies();
        if !replies.is_empty() {
            self.queue_input(&replies);
        }
        for attention in self.terminal.take_attention() {
            self.attention(attention, Instant::now());
        }
        for write in self.terminal.take_clipboard_writes() {
            let size: usize = write.contents.iter().map(|c| c.data.len()).sum();
            // Leave room for the envelope around the data.
            if size > MAX_FRAME_LEN - 4096 {
                log(format_args!(
                    "dropped a clipboard write of {size} bytes: too large to send"
                ));
                continue;
            }
            let location = match write.location {
                neno_vt::ClipboardLocation::Standard => ClipboardLocation::Standard,
                neno_vt::ClipboardLocation::Selection => ClipboardLocation::Selection,
                neno_vt::ClipboardLocation::Primary => ClipboardLocation::Primary,
            };
            let contents = write
                .contents
                .into_iter()
                .map(|content| ClipboardContent {
                    mime: content.mime,
                    data: content.data,
                })
                .collect();
            self.clients
                .send_to_control(Envelope::event(Body::ClipboardWrite(ClipboardWrite {
                    location: location as i32,
                    contents,
                })));
        }
    }

    /// New presentation facts from the attacher in Control. Programs that
    /// asked are told about new colours (mode 2031) and a new cell size
    /// (mode 2048); the Session record is rewritten.
    fn set_presentation(&mut self, presentation: Presentation) -> io::Result<()> {
        if presentation == self.presentation {
            return Ok(());
        }
        if presentation.colors_differ(&self.presentation) {
            presentation
                .apply_colors(&mut self.terminal)
                .map_err(io::Error::other)?;
            self.terminal.report_color_change();
        }
        if presentation.cell != self.presentation.cell {
            pty::resize(
                &self.pty_master,
                self.size.cols,
                self.size.rows,
                presentation.cell,
            )?;
            self.terminal
                .set_cell_size(Some(presentation.cell))
                .map_err(io::Error::other)?;
        }
        self.record.presentation = Some(presentation.to_record());
        self.presentation = presentation;
        self.save_record();
        self.pass_on_effects();
        Ok(())
    }

    /// Queues input for the PTY, or drops it whole if the queue is full.
    fn queue_input(&mut self, data: &[u8]) {
        if self.pty_input.len() + data.len() > PTY_INPUT_MAX {
            log(format_args!(
                "dropped {} bytes of input: the PTY is not reading",
                data.len()
            ));
            return;
        }
        self.pty_input.extend(data);
    }

    /// Changes the Session's size: the PTY's, the terminal's, and every
    /// attacher's, through a resize event.
    fn resize(&mut self, size: Size) -> io::Result<()> {
        if size == self.size {
            return Ok(());
        }
        pty::resize(
            &self.pty_master,
            size.cols,
            size.rows,
            self.presentation.cell,
        )?;
        self.terminal
            .resize(size.cols, size.rows)
            .map_err(io::Error::other)?;
        self.size = size;
        self.publish(|generation, sequence| {
            Body::Resized(Resized {
                cols: size.cols.into(),
                rows: size.rows.into(),
                generation,
                sequence,
            })
        });
        // A program that asked for in-band size reports (mode 2048) gets one.
        self.pass_on_effects();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detaching_is_refused_once_a_thread_runs() {
        // The test harness runs this test on a thread of its own.
        let (stop, wait) = std::sync::mpsc::channel::<()>();
        let other = std::thread::spawn(move || wait.recv());
        let error = only_thread().unwrap_err();
        assert!(
            error.to_string().contains("before any thread starts"),
            "{error}"
        );
        drop(stop);
        let _ = other.join();
    }
}
