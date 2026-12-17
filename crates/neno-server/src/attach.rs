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
//! The worker answers programs' terminal queries (ADR 0006), so queries are
//! taken out of the output ([`QueryFilter`]): the terminal running this
//! command must not answer them a second time through stdin. It sends no
//! presentation facts; the worker keeps the last ones it got.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::time::Duration;

use neno_proto::{
    Attach, Body, Detach, Envelope, ErrorCode, Hello, Input, MAX_SNAPSHOT_LEN, PROTOCOL_REVISION,
    Resize, SessionEnded, SnapshotReceiver, SyncMethod, decode_payload, encode_frame, frame_len,
    read_frame, write_frame,
};
use rustix::termios::{OptionalActions, Termios, isatty, tcgetattr, tcgetwinsize, tcsetattr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;

use crate::connect::connect;
use crate::layout::Layout;
use crate::query_filter::QueryFilter;
use crate::record::SessionId;
use crate::release::ReleaseIdentity;

/// Ctrl+\ detaches.
pub const DETACH_KEY: u8 = 0x1c;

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
    let mut stream = connect(&layout, session).map_err(|error| error.to_string())?;
    let stdin = io::stdin();
    let is_tty = isatty(&stdin);
    let (cols, rows) = if is_tty { terminal_size() } else { (0, 0) };

    request(
        &mut stream,
        Envelope::request(
            1,
            Body::Hello(Hello {
                release_id: ReleaseIdentity::current().release_id.to_owned(),
                protocol_revision: PROTOCOL_REVISION,
                capabilities: Vec::new(),
                snapshot_format: neno_vt::snapshot_format().to_owned(),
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
                ..Attach::default()
            }),
        ),
    )?;
    let name = match attached.body {
        Some(Body::Attached(attached)) if !attached.name.is_empty() => {
            format!(" ({:?})", attached.name)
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
                .block_on(pump(stream, session, is_tty))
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

fn terminal_size() -> (u32, u32) {
    match tcgetwinsize(io::stdin()) {
        Ok(size) if size.ws_col > 0 && size.ws_row > 0 => (size.ws_col.into(), size.ws_row.into()),
        _ => (0, 0),
    }
}

/// Moves bytes both ways until the user detaches or the Session ends.
async fn pump(stream: UnixStream, session: &SessionId, is_tty: bool) -> io::Result<Ending> {
    stream.set_nonblocking(true)?;
    let (reader, mut writer) = tokio::net::UnixStream::from_std(stream)?.into_split();
    let mut frames = spawn_frame_reader(reader);
    let mut keys = spawn_stdin_reader();
    let mut window = signal(SignalKind::window_change())?;
    let mut detaching = false;
    let mut stdout = io::stdout();
    let mut queries = QueryFilter::default();
    let mut screen: Option<SnapshotReceiver> = None;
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
                let (typed, detach) = match chunk.iter().position(|&b| b == DETACH_KEY) {
                    Some(at) => (&chunk[..at], true),
                    None => (&chunk[..], chunk.is_empty()),
                };
                if !typed.is_empty() {
                    send(&mut writer, Envelope::event(Body::Input(Input { data: typed.to_vec() }))).await?;
                }
                if detach {
                    send(&mut writer, Envelope::request(3, Body::Detach(Detach {}))).await?;
                    detaching = true;
                }
            }
            _ = window.recv(), if is_tty => {
                let (cols, rows) = terminal_size();
                if cols > 0 {
                    send(&mut writer, Envelope::event(Body::Resize(Resize { cols, rows }))).await?;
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
