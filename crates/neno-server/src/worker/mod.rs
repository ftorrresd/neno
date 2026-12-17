//! `neno-server worker`: the process that owns one Session.
//!
//! It holds the Session's PTY, the login shell running on it, and a headless
//! libghostty-vt terminal fed with everything the shell prints. Attachers
//! connect to its Unix socket and speak framed `neno-proto` messages.
//!
//! Start-up, in order:
//!
//! 1. Detach, before any runtime or thread exists: `setsid()` (the worker is
//!    not a process group leader, because [`crate::create`] spawns it as an
//!    ordinary child), then close every inherited descriptor above 2. Its
//!    creator already pointed stdin at `/dev/null` and stderr at the
//!    Session's log.
//! 2. Start a single-threaded tokio runtime.
//! 3. Open the PTY, start the shell, create the terminal, bind the socket and
//!    write the Session record.
//! 4. Report `ready` (or `error: <reason>`) on stdout, then point stdout at
//!    `/dev/null`.

mod clients;
mod presentation;
mod pty;
pub mod shell;
mod socket;

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{ExitCode, ExitStatus, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use neno_proto::{
    Body, ClipboardContent, ClipboardLocation, ClipboardWrite, Envelope, MAX_FRAME_LEN, Output,
    SessionEnded,
};
use neno_vt::Terminal;
use tokio::net::unix::pipe;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;

use crate::identity::ProcessIdentity;
use crate::layout::Layout;
use crate::record::{SessionId, SessionRecord, ShellRecord};
use crate::release::ReleaseIdentity;
use clients::{ClientEvent, Clients};
use presentation::Presentation;
use shell::LoginShell;
use socket::Listener;

/// The most PTY output read and forwarded in one go.
const READ_CHUNK: usize = 64 * 1024;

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
}

/// Runs a Session until its shell exits.
pub fn run(args: WorkerArgs) -> ExitCode {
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
        let worker = match Worker::start(&args) {
            Ok(worker) => worker,
            Err(error) => return report_failure(&error),
        };
        if let Err(error) = report("ready") {
            log(format_args!("cannot report readiness: {error}"));
        }
        worker.run().await
    });
    std::process::exit(if code == ExitCode::SUCCESS { 0 } else { 1 });
}

/// Leaves the creator's session and closes what it leaked to us.
fn detach() -> io::Result<()> {
    rustix::process::setsid()?;
    close_inherited_fds()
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
    dir: PathBuf,
    record: SessionRecord,
    shell: tokio::process::Child,
    listener: Listener,
    state: SessionState,
}

/// What the event loop's handlers change.
struct SessionState {
    session: SessionId,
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
    /// The presentation changed since the Session record was last written.
    presentation_unsaved: bool,
    pty_input: VecDeque<u8>,
    pty_open: bool,
    clients: Clients,
}

impl Worker {
    fn start(args: &WorkerArgs) -> io::Result<Worker> {
        let layout = Layout::from_env()?;
        let session = SessionId::parse(&args.session).map_err(io::Error::other)?;
        let dir = layout.session_dir(&session);
        if !dir.is_dir() {
            return Err(io::Error::other(format!(
                "the Session directory {} is missing",
                dir.display()
            )));
        }
        let size = Size {
            cols: args.cols.max(1),
            rows: args.rows.max(1),
        };
        let login = LoginShell::for_session(&session)?;
        let presentation = Presentation::fallback();
        let pty = pty::open(size.cols, size.rows, presentation.cell)?;
        let shell = spawn_shell(&login, pty.slave)?;
        let shell_pid = shell
            .id()
            .ok_or_else(|| io::Error::other("the shell exited at once"))?;
        let mut terminal = Terminal::new(size.cols, size.rows).map_err(io::Error::other)?;
        terminal.set_side_effects(true).map_err(io::Error::other)?;
        presentation
            .apply(&mut terminal)
            .map_err(io::Error::other)?;
        let listener = Listener::bind(&layout, &session)?;
        let record = SessionRecord {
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
            presentation: None,
        };
        record.write(&dir)?;
        log(format_args!(
            "Session {session} running {} (pid {shell_pid}), listening at {}",
            login.path.display(),
            listener.path.display()
        ));
        Ok(Worker {
            layout,
            dir,
            record,
            shell,
            listener,
            state: SessionState {
                session: session.clone(),
                pty_reader: pipe::Receiver::from_owned_fd_unchecked(pty.master.try_clone()?)?,
                pty_writer: pipe::Sender::from_owned_fd_unchecked(pty.master.try_clone()?)?,
                pty_master: pty.master,
                terminal,
                size,
                presentation,
                presentation_unsaved: false,
                pty_input: VecDeque::new(),
                pty_open: true,
                clients: Clients::default(),
            },
            session,
        })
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
        let mut buf = vec![0u8; READ_CHUNK];
        loop {
            let state = &mut self.state;
            let writing = state.pty_open && !state.pty_input.is_empty();
            tokio::select! {
                status = self.shell.wait() => {
                    return self.end(status).await;
                }
                accepted = self.listener.socket.accept() => match accepted {
                    Ok((stream, _)) => state.clients.accept(stream, &events_tx),
                    Err(error) => log(format_args!("accept failed: {error}")),
                },
                Some(event) = events.recv() => {
                    state.handle(event);
                    if std::mem::take(&mut state.presentation_unsaved) {
                        self.record.presentation = Some(state.presentation.to_record());
                        if let Err(error) = self.record.write(&self.dir) {
                            log(format_args!("cannot update the Session record: {error}"));
                        }
                    }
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
                _ = rebind.recv() => self.rebind(),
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
                if self.record.socket != self.listener.path {
                    self.record.socket = self.listener.path.clone();
                    if let Err(error) = self.record.write(&self.dir) {
                        log(format_args!("cannot update the Session record: {error}"));
                    }
                }
            }
            Err(error) => log(format_args!("cannot re-create the socket: {error}")),
        }
    }

    /// The shell exited: the Session is Ended. Attachers get the last output
    /// and a Session-ended event, and the Session's state is deleted.
    async fn end(mut self, status: io::Result<ExitStatus>) -> ExitCode {
        let state = &mut self.state;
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
        log(format_args!(
            "Session {} ended: exit code {exit_code:?}, signal {signal:?}",
            self.session
        ));
        state
            .clients
            .broadcast(Envelope::event(Body::SessionEnded(SessionEnded {
                exit_code,
                signal,
            })));
        state.clients.close_all(Duration::from_secs(2)).await;
        self.listener.remove_file();
        if let Err(error) = fs::remove_dir_all(&self.dir) {
            log(format_args!("cannot delete the Session's state: {error}"));
        }
        ExitCode::SUCCESS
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
    /// Feeds the shell's output to the terminal and to every attacher, then
    /// acts on what the output asked for.
    fn forward_output(&mut self, data: &[u8]) {
        self.terminal.write(data);
        self.clients.broadcast(Envelope::event(Body::Output(Output {
            data: data.to_vec(),
        })));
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
        self.presentation = presentation;
        self.presentation_unsaved = true;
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

    fn resize(&mut self, size: Size) -> io::Result<()> {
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
        // A program that asked for in-band size reports (mode 2048) gets one.
        self.pass_on_effects();
        Ok(())
    }
}
