//! `neno-server session attach <id>`: a debug attach command that shows a
//! Session in whatever terminal runs it, on the Host itself.
//!
//! It speaks the same framed protocol as the bridge: `Hello`, then `Attach`
//! with this terminal's size, asking to catch up with plain terminal output,
//! then `Input` for every keystroke and `Resize` on SIGWINCH. The plain
//! terminal output (the Session's screen and scrollback, written over a
//! cleared screen) and then every `Output` go to stdout. Ctrl+\ (or the end
//! of stdin) detaches; the Session keeps running.
//!
//! When stdin is a terminal it is put in raw mode, so every key, Ctrl+C
//! included, goes to the Session. Otherwise the Session keeps its size.
//!
//! Attaching an Interrupted Session Recovers it first (see
//! [`crate::recover`]), at this terminal's size.
//!
//! Attaching takes Control of the Session. When another attach takes it,
//! this one is told and becomes read-only: what it sends is refused by the
//! worker (the first refusal is shown). Ctrl+] then takes Control back,
//! with this terminal's size; while in Control, Ctrl+] goes to the Session
//! like any other key. Input is never sent twice.
//!
//! The worker answers programs' terminal queries (ADR 0006), so queries are
//! taken out of the output ([`QueryFilter`]): the terminal running this
//! command must not answer them a second time through stdin. It sends no
//! presentation facts; the worker keeps the last ones it got.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::time::Duration;

use neno_proto::control::Control;
use neno_proto::{
    Attach, Body, Detach, Envelope, ErrorCode, Hello, MAX_CLIENT_NAME_LEN, MAX_SNAPSHOT_LEN,
    PROTOCOL_REVISION, SessionEnded, SnapshotReceiver, SyncMethod, TakeControl, decode_payload,
    encode_frame, frame_len, read_frame, write_frame,
};
use rustix::termios::{OptionalActions, Termios, isatty, tcgetattr, tcgetwinsize, tcsetattr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;

use crate::connect::{ConnectError, connect};
use crate::layout::Layout;
use crate::query_filter::QueryFilter;
use crate::record::SessionId;
use crate::recover;
use crate::release::ReleaseIdentity;

/// Ctrl+\ detaches.
pub const DETACH_KEY: u8 = 0x1c;

/// Ctrl+] takes Control back, while read-only.
pub const TAKE_CONTROL_KEY: u8 = 0x1d;

/// The request ID of the first take-back request; later ones count up.
const FIRST_TAKE_CONTROL_REQUEST: u64 = 4;

/// How long to wait for the worker to confirm a detach.
const DETACH_TIMEOUT: Duration = Duration::from_secs(5);

/// Runs the attach command.
pub fn run(session: &str) -> ExitCode {
    let result = SessionId::parse(session)
        .map_err(|error| error.to_string())
        .and_then(|session| attach(&session));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("neno-server: {message}");
            ExitCode::FAILURE
        }
    }
}

/// How an attachment ended.
enum Ending {
    Detached,
    Ended(SessionEnded),
    Lost(String),
}

fn attach(session: &SessionId) -> Result<(), String> {
    let layout = Layout::from_env().map_err(|error| error.to_string())?;
    let stdin = io::stdin();
    let is_tty = isatty(&stdin);
    let (cols, rows) = if is_tty { terminal_size() } else { (0, 0) };
    let mut stream = match connect(&layout, session) {
        Ok(stream) => stream,
        // Interrupted: attaching Recovers it, at this terminal's size.
        Err(ConnectError::NotRunning(_)) => {
            let size =
                (cols > 0 && rows > 0).then(|| (cols.min(4096) as u16, rows.min(4096) as u16));
            recover::recover_session(&layout, session, size, Vec::new())
                .map_err(|error| format!("cannot Recover Session {session}: {error}"))?;
            connect(&layout, session).map_err(|error| error.to_string())?
        }
        Err(error) => return Err(error.to_string()),
    };

    request(
        &mut stream,
        Envelope::request(
            1,
            Body::Hello(Hello {
                release_id: ReleaseIdentity::current().release_id.to_owned(),
                protocol_revision: PROTOCOL_REVISION,
                capabilities: Vec::new(),
                snapshot_format: neno_vt::snapshot_format().to_owned(),
                build_sha256: String::new(),
            }),
        ),
    )?;
    let attached = request(
        &mut stream,
        Envelope::request(
            2,
            Body::Attach(Attach {
                session_id: session.as_str().to_owned(),
                cols,
                rows,
                // A real terminal shows the screen; it can't load a snapshot.
                plain_output: true,
                client_name: client_name(),
                ..Attach::default()
            }),
        ),
    )?;
    let mut control = Control::new(client_id().map_err(|error| error.to_string())?);
    let name = match attached.body {
        Some(Body::Attached(attached)) => {
            control.attached(&attached);
            if attached.name.is_empty() {
                String::new()
            } else {
                format!(" ({:?})", attached.name)
            }
        }
        _ => String::new(),
    };

    let raw_mode = if is_tty { RawMode::enter() } else { None };
    let newline = if raw_mode.is_some() { "\r\n" } else { "\n" };
    eprint!("[attached to Session {session}{name}; Ctrl+\\ detaches]{newline}");

    let ending = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())
        .and_then(|runtime| {
            runtime
                .block_on(pump(stream, session, is_tty, control))
                .map_err(|e| e.to_string())
        });
    drop(raw_mode);
    match ending? {
        Ending::Detached => {
            eprint!("[detached from Session {session}]{newline}");
            // Leave without waiting for the blocked stdin reader thread.
            std::process::exit(0);
        }
        Ending::Ended(ended) if ended.terminated => {
            eprint!("[Session {session} was terminated]{newline}");
            std::process::exit(0);
        }
        Ending::Ended(ended) => {
            let how = match (ended.exit_code, ended.signal) {
                (Some(code), _) => format!("its shell exited with status {code}"),
                (None, Some(signal)) => format!("its shell was killed by signal {signal}"),
                _ => "its shell exited".to_owned(),
            };
            eprint!("[Session {session} ended: {how}]{newline}");
            std::process::exit(0);
        }
        Ending::Lost(reason) => Err(reason),
    }
}

/// Sends a request during the handshake and waits for its reply.
fn request(stream: &mut UnixStream, envelope: Envelope) -> Result<Envelope, String> {
    let request_id = envelope.request_id;
    write_frame(stream, &envelope).map_err(|error| error.to_string())?;
    loop {
        match read_frame(stream) {
            Ok(Some(reply)) if reply.request_id == request_id => {
                return match reply.body {
                    Some(Body::Error(error)) => Err(format!(
                        "the worker refused: {} ({:?})",
                        error.message,
                        error.code()
                    )),
                    _ => Ok(reply),
                };
            }
            Ok(Some(_)) => {}
            Ok(None) => return Err("the worker closed the connection".to_owned()),
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// A random ID for this run, never 0.
fn client_id() -> io::Result<u64> {
    loop {
        let mut bytes = [0u8; 8];
        rustix::rand::getrandom(&mut bytes, rustix::rand::GetRandomFlags::empty())?;
        let id = u64::from_ne_bytes(bytes);
        if id != 0 {
            return Ok(id);
        }
    }
}

/// What other attachers see while this one holds Control: the Host's name
/// and this process.
fn client_name() -> String {
    let uname = rustix::system::uname();
    let host = uname.nodename().to_string_lossy();
    let mut name: String = format!("{host} (debug attach {})", std::process::id())
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    while name.len() > MAX_CLIENT_NAME_LEN {
        name.pop();
    }
    name
}

fn terminal_size() -> (u32, u32) {
    match tcgetwinsize(io::stdin()) {
        Ok(size) if size.ws_col > 0 && size.ws_row > 0 => (size.ws_col.into(), size.ws_row.into()),
        _ => (0, 0),
    }
}

/// Moves bytes both ways until the user detaches or the Session ends.
async fn pump(
    stream: UnixStream,
    session: &SessionId,
    is_tty: bool,
    mut control: Control,
) -> io::Result<Ending> {
    stream.set_nonblocking(true)?;
    let (reader, mut writer) = tokio::net::UnixStream::from_std(stream)?.into_split();
    let mut frames = spawn_frame_reader(reader);
    let mut keys = spawn_stdin_reader();
    let mut window = signal(SignalKind::window_change())?;
    let mut detaching = false;
    let mut stdout = io::stdout();
    let mut queries = QueryFilter::default();
    let mut screen: Option<SnapshotReceiver> = None;
    let mut next_request = FIRST_TAKE_CONTROL_REQUEST;
    // Whether a refusal was shown since Control last changed.
    let mut refusal_shown = false;
    loop {
        tokio::select! {
            frame = frames.recv() => match frame {
                Some(Ok(envelope)) => match envelope.body {
                    Some(Body::Output(output)) => {
                        stdout.write_all(&queries.filter(&output.data))?;
                        stdout.flush()?;
                    }
                    Some(Body::SnapshotBegin(begin)) => {
                        if begin.method() != SyncMethod::PlainOutput {
                            return Ok(Ending::Lost("the worker sent a snapshot this command can't show".to_owned()));
                        }
                        screen = Some(SnapshotReceiver::new(begin, MAX_SNAPSHOT_LEN).map_err(io::Error::other)?);
                    }
                    Some(Body::SnapshotChunk(chunk)) => {
                        if let Some(screen) = screen.as_mut() {
                            screen.chunk(&chunk).map_err(io::Error::other)?;
                        }
                    }
                    Some(Body::SnapshotEnd(_)) => {
                        if let Some(screen) = screen.take() {
                            let (_, data) = screen.finish().map_err(io::Error::other)?;
                            // Reset the style, clear the screen, then draw the
                            // Session's.
                            stdout.write_all(b"\x1b[0m\x1b[H\x1b[2J")?;
                            stdout.write_all(&data)?;
                            stdout.flush()?;
                        }
                    }
                    Some(Body::Detached(_)) => return Ok(Ending::Detached),
                    Some(Body::SessionEnded(ended)) => return Ok(Ending::Ended(ended)),
                    Some(Body::SessionChanged(changed)) if changed.name.is_empty() => {
                        eprint!("[Session {session} no longer has a name]\r\n");
                    }
                    Some(Body::SessionChanged(changed)) => {
                        eprint!("[Session {session} is now named {:?}]\r\n", changed.name);
                    }
                    Some(Body::ControlChanged(changed)) => {
                        control.changed(&changed);
                        refusal_shown = false;
                        if control.in_control() {
                            eprint!("[Control of Session {session} is here now]\r\n");
                            // Handed over, not taken back: no size came with it.
                            let (cols, rows) = if is_tty { terminal_size() } else { (0, 0) };
                            if envelope.request_id == 0 && cols > 0 {
                                send(&mut writer, Envelope::event(Body::Resize(control.resize(cols, rows)))).await?;
                            }
                        } else {
                            let holder = match control.holder() {
                                "" => "another attacher".to_owned(),
                                holder => format!("{holder:?}"),
                            };
                            eprint!("[Session {session} is read-only here: Control is with {holder}; Ctrl+] takes it back]\r\n");
                        }
                    }
                    Some(Body::Alert(alert)) => {
                        eprint!("[Alert from Session {session}: {}: {}]\r\n", alert.title, alert.body);
                    }
                    Some(Body::Error(error)) if error.code() == ErrorCode::NotInControl => {
                        if !refusal_shown {
                            eprint!("[refused: {}]\r\n", error.message);
                            refusal_shown = true;
                        }
                    }
                    Some(Body::Error(error)) => {
                        eprint!("[the worker reported {:?}: {}]\r\n", error.code(), error.message);
                    }
                    _ => {}
                },
                Some(Err(reason)) => return Ok(Ending::Lost(reason)),
                None if detaching => return Ok(Ending::Detached),
                None => return Ok(Ending::Lost("the worker closed the connection".to_owned())),
            },
            chunk = keys.recv(), if !detaching => {
                let chunk = chunk.unwrap_or_default();
                let read_only = !control.in_control();
                let (typed, key) = match chunk
                    .iter()
                    .position(|&b| b == DETACH_KEY || (read_only && b == TAKE_CONTROL_KEY))
                {
                    Some(at) => (&chunk[..at], Some(chunk[at])),
                    None if chunk.is_empty() => (&chunk[..], Some(DETACH_KEY)),
                    None => (&chunk[..], None),
                };
                if !typed.is_empty() {
                    let input = control.input(typed.to_vec());
                    send(&mut writer, Envelope::event(Body::Input(input))).await?;
                }
                match key {
                    Some(DETACH_KEY) => {
                        send(&mut writer, Envelope::request(3, Body::Detach(Detach {}))).await?;
                        detaching = true;
                    }
                    // Keys after it in the same read would be refused: the
                    // new token isn't here yet.
                    Some(_) => {
                        let (cols, rows) = if is_tty { terminal_size() } else { (0, 0) };
                        let take = Body::TakeControl(TakeControl { cols, rows });
                        send(&mut writer, Envelope::request(next_request, take)).await?;
                        next_request += 1;
                    }
                    None => {}
                }
            }
            _ = window.recv(), if is_tty => {
                let (cols, rows) = terminal_size();
                if cols > 0 {
                    send(&mut writer, Envelope::event(Body::Resize(control.resize(cols, rows)))).await?;
                }
            }
            _ = tokio::time::sleep(DETACH_TIMEOUT), if detaching => return Ok(Ending::Detached),
        }
    }
}

async fn send(writer: &mut OwnedWriteHalf, envelope: Envelope) -> io::Result<()> {
    let frame = encode_frame(&envelope).map_err(io::Error::other)?;
    writer.write_all(&frame).await
}

/// Reads frames from the worker; an `Err` carries why the connection broke.
fn spawn_frame_reader(mut reader: OwnedReadHalf) -> mpsc::Receiver<Result<Envelope, String>> {
    let (tx, rx) = mpsc::channel(64);
    tokio::spawn(async move {
        loop {
            let mut prefix = [0u8; neno_proto::LENGTH_PREFIX_LEN];
            if reader.read_exact(&mut prefix).await.is_err() {
                return;
            }
            let len = match frame_len(prefix) {
                Ok(len) => len,
                Err(error) => {
                    let _ = tx.send(Err(error.to_string())).await;
                    return;
                }
            };
            let mut payload = vec![0u8; len];
            if reader.read_exact(&mut payload).await.is_err() {
                return;
            }
            let message = match decode_payload(&payload) {
                Ok(envelope) => Ok(envelope),
                Err(error) if error.code == ErrorCode::UnknownMessage => continue,
                Err(error) => Err(error.to_string()),
            };
            if tx.send(message).await.is_err() {
                return;
            }
        }
    });
    rx
}

/// Reads stdin on a thread (a blocking read can't be cancelled). An empty
/// chunk means the end of stdin.
fn spawn_stdin_reader() -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel(16);
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut buf = [0u8; 16 * 1024];
        loop {
            let chunk = match stdin.read(&mut buf) {
                Ok(0) | Err(_) => Vec::new(),
                Ok(n) => buf[..n].to_vec(),
            };
            let end = chunk.is_empty();
            if tx.blocking_send(chunk).is_err() || end {
                return;
            }
        }
    });
    rx
}

/// Raw mode on stdin, restored on drop.
struct RawMode {
    original: Termios,
}

impl RawMode {
    fn enter() -> Option<RawMode> {
        let original = tcgetattr(io::stdin()).ok()?;
        let mut raw = original.clone();
        raw.make_raw();
        tcsetattr(io::stdin(), OptionalActions::Now, &raw).ok()?;
        Some(RawMode { original })
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = tcsetattr(io::stdin(), OptionalActions::Now, &self.original);
    }
}
