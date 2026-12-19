//! `neno-server mux --stdio`: every channel a Client needs on this machine,
//! over the one stream of the Client's `ssh` run (ADR 0018).
//!
//! The protocol is `neno_proto::mux`'s. Here is how this side runs it:
//!
//! - **Threads.** One thread reads frames from stdin and another writes
//!   them to stdout (both blocking, whatever kind of file sshd hands over:
//!   a pipe or a socket); everything else runs as tasks on a
//!   current-thread tokio runtime. Stdout carries nothing but the preamble
//!   and frames: fd 1 is pointed at `/dev/null` first, as in the bridge.
//! - **Channels.** A `MuxOpen` starts `<release>/neno-server <program>
//!   --stdio --storage-quota N` with the mux's own environment and its
//!   stdio piped. The mux's own Release runs as `/proc/self/exe`, so it
//!   works from a development build too; another one must be installed in
//!   the install directory ([`releases::installed_binary`]). One task per
//!   channel writes what the Client sends to the program's stdin, in order,
//!   from an unbounded queue, so the frame reader never waits for a
//!   program; another reads its stdout and stderr in chunks of at most
//!   `MAX_MUX_DATA` and queues them as `MuxData` frames for the writer.
//!   After the program has exited and its pipes have closed (each gets
//!   [`DRAIN_WAIT`] once the other has happened), the channel leaves the
//!   table of open channels and only then queues its `MuxExit`, so a
//!   Client that reuses the ID after reading it finds it free.
//! - **Flow control.** None of its own in revision 1. The queue to the
//!   writer is bounded ([`WRITE_QUEUE`] frames), so programs' output waits
//!   while the link is slow, in the order it was read. Per-channel credit
//!   and round-robin sending are the seam's next step: they go between the
//!   channel tasks and the writer ([`Outgoing`]), and in the stdin queue.
//! - **The end.** When the Client's side of the stream ends, every stdin
//!   is closed; the mux waits up to [`END_WAIT`] for the programs and
//!   exits. Bridges exit when their stdin ends; Sessions' workers aren't
//!   the mux's children and keep running.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{ExitCode, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neno_proto::mux::{MAX_MUX_DATA, MUX_REVISION, PREAMBLE, ToMux};
use neno_proto::{
    Body, Envelope, LENGTH_PREFIX_LEN, MuxData, MuxExit, MuxHello, ProtocolError, decode_payload,
    encode_frame, frame_len,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStderr, ChildStdout};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::release::ReleaseIdentity;
use crate::releases;

/// How many frames may wait for the writer.
const WRITE_QUEUE: usize = 64;

/// How long a channel waits for the rest (its exit, its other pipe) once
/// the program has exited or closed its stdout.
const DRAIN_WAIT: Duration = Duration::from_secs(2);

/// How long the mux waits for its programs once the Client has gone.
const END_WAIT: Duration = Duration::from_secs(5);

/// What the reader thread passes on.
enum Incoming {
    Message(ToMux),
    Refused(ProtocolError),
    /// The Client's side ended (or failed); nothing follows.
    End,
}

/// What the Client sends to a channel's program.
enum Stdin {
    Data(Vec<u8>),
    Eof,
}

/// Where frames go out: the writer thread.
type Outgoing = mpsc::Sender<Vec<u8>>;

/// An open channel, as the frame dispatcher sees it.
struct Open {
    /// Its stdin queue; `None` once the stdin was closed.
    input: Option<mpsc::UnboundedSender<Stdin>>,
    /// Set once the Client closed it: its output is dropped.
    closed: Arc<AtomicBool>,
}

type Channels = Arc<Mutex<HashMap<u32, Open>>>;

/// Runs the mux on stdin and stdout until the Client's side ends.
pub fn run() -> ExitCode {
    let (input, output) = match crate::bridge::take_stdio() {
        Ok(stdio) => stdio,
        Err(error) => {
            eprintln!("neno-server mux: cannot use its standard streams: {error}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("neno-server mux: cannot start: {error}");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(serve(input, output))
}

async fn serve(input: File, output: File) -> ExitCode {
    let (out, frames) = mpsc::channel(WRITE_QUEUE);
    let writer = std::thread::spawn(move || write_frames(output, frames));
    let (incoming_tx, mut incoming) = mpsc::channel(16);
    std::thread::spawn(move || read_frames(input, incoming_tx));

    send(&out, Body::MuxHello(hello())).await;
    let channels: Channels = Arc::default();
    let mut tasks = tokio::task::JoinSet::new();
    let mut status = ExitCode::SUCCESS;
    while let Some(message) = incoming.recv().await {
        match message {
            Incoming::Message(message) => dispatch(message, &channels, &out, &mut tasks),
            Incoming::Refused(error) => {
                send_envelope(&out, &error.to_envelope()).await;
                if error.is_fatal() {
                    status = ExitCode::FAILURE;
                    break;
                }
            }
            Incoming::End => break,
        }
        while tasks.try_join_next().is_some() {}
    }
    // The Client is gone: every program's stdin ends.
    for open in lock(&channels).values_mut() {
        open.input = None;
    }
    let _ = tokio::time::timeout(END_WAIT, async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    drop(out);
    let _ = writer.join();
    status
}

fn lock(channels: &Channels) -> std::sync::MutexGuard<'_, HashMap<u32, Open>> {
    channels.lock().unwrap_or_else(|e| e.into_inner())
}

fn hello() -> MuxHello {
    let own = ReleaseIdentity::current().release_id.to_owned();
    let root = releases::install_root();
    let mut installed = root
        .as_deref()
        .map(releases::installed_in)
        .unwrap_or_default();
    if !installed.contains(&own) {
        installed.push(own.clone());
        installed.sort_by(|a, b| neno_proto::release::compare(a, b));
    }
    MuxHello {
        release_id: own,
        mux_revision: MUX_REVISION,
        capabilities: Vec::new(),
        install_root: root
            .and_then(|root| root.to_str().map(str::to_owned))
            .unwrap_or_default(),
        installed,
    }
}

/// Acts on one message from the Client.
fn dispatch(
    message: ToMux,
    channels: &Channels,
    out: &Outgoing,
    tasks: &mut tokio::task::JoinSet<()>,
) {
    match message {
        ToMux::Open {
            channel,
            release_id,
            program,
            storage_quota,
        } => {
            let refuse = |reason: String| {
                let out = out.clone();
                tokio::spawn(async move { send(&out, exit(channel, None, reason)).await });
            };
            if lock(channels).contains_key(&channel) {
                return refuse(format!("channel {channel} is already open"));
            }
            let path = match program_path(release_id.as_deref()) {
                Ok(path) => path,
                Err(reason) => return refuse(reason),
            };
            let subcommand = program.subcommand().unwrap_or("bridge");
            let child = tokio::process::Command::new(&path)
                .args([subcommand, "--stdio", "--storage-quota"])
                .arg(storage_quota.to_string())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();
            let mut child = match child {
                Ok(child) => child,
                Err(error) => return refuse(format!("cannot run {}: {error}", path.display())),
            };
            let (input, stdin_rx) = mpsc::unbounded_channel();
            let closed = Arc::new(AtomicBool::new(false));
            lock(channels).insert(
                channel,
                Open {
                    input: Some(input),
                    closed: closed.clone(),
                },
            );
            if let Some(stdin) = child.stdin.take() {
                tasks.spawn(write_stdin(stdin, stdin_rx));
            }
            let output = Output {
                channel,
                stdout: child.stdout.take(),
                stderr: child.stderr.take(),
                closed,
                out: out.clone(),
            };
            let channels = channels.clone();
            tasks.spawn(async move {
                let mut output = output;
                let status = output.relay(child).await;
                lock(&channels).remove(&channel);
                send(&output.out, exit(channel, status, String::new())).await;
            });
        }
        ToMux::Data { channel, data } => {
            if let Some(input) = lock(channels).get(&channel).and_then(|o| o.input.as_ref()) {
                let _ = input.send(Stdin::Data(data));
            }
        }
        ToMux::Eof(channel) => {
            if let Some(open) = lock(channels).get_mut(&channel)
                && let Some(input) = open.input.take()
            {
                let _ = input.send(Stdin::Eof);
            }
        }
        ToMux::Close(channel) => {
            if let Some(open) = lock(channels).get_mut(&channel) {
                open.closed.store(true, Ordering::SeqCst);
                open.input = None;
            }
        }
    }
}

/// The `neno-server` that runs a channel of `release` (`None`: this one).
fn program_path(release: Option<&str>) -> Result<PathBuf, String> {
    let own = ReleaseIdentity::current().release_id;
    match release {
        None => Ok(PathBuf::from("/proc/self/exe")),
        Some(id) if id == own => Ok(PathBuf::from("/proc/self/exe")),
        Some(id) => releases::installed_binary(id).ok_or_else(|| {
            let root = releases::install_root().map_or_else(
                || "the install directory".to_owned(),
                |r| r.display().to_string(),
            );
            format!("neno-server Release {id} is not installed in {root}")
        }),
    }
}

/// Writes what the Client sends to a program's stdin, then closes it.
async fn write_stdin(
    mut stdin: tokio::process::ChildStdin,
    mut queue: mpsc::UnboundedReceiver<Stdin>,
) {
    while let Some(Stdin::Data(data)) = queue.recv().await {
        if stdin.write_all(&data).await.is_err() || stdin.flush().await.is_err() {
            // The program closed its stdin: what follows is dropped.
            break;
        }
    }
}

/// A channel's output on its way to the Client.
struct Output {
    channel: u32,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    closed: Arc<AtomicBool>,
    out: Outgoing,
}

impl Output {
    /// Relays the program's stdout and stderr until it has exited and both
    /// have closed, or [`DRAIN_WAIT`] after the first of those; returns how
    /// it ended, if it did.
    async fn relay(&mut self, mut child: tokio::process::Child) -> Option<ExitStatus> {
        let mut status = None;
        let mut deadline: Option<Instant> = None;
        let mut buf = vec![0; MAX_MUX_DATA];
        let mut err_buf = vec![0; MAX_MUX_DATA];
        while status.is_none() || self.stdout.is_some() || self.stderr.is_some() {
            let until = deadline;
            tokio::select! {
                read = read_from(self.stdout.as_mut(), &mut buf) => match read {
                    Some(n) => self.forward(&buf[..n], false).await,
                    None => {
                        self.stdout = None;
                        deadline.get_or_insert_with(|| Instant::now() + DRAIN_WAIT);
                    }
                },
                read = read_from(self.stderr.as_mut(), &mut err_buf) => match read {
                    Some(n) => self.forward(&err_buf[..n], true).await,
                    None => self.stderr = None,
                },
                exited = child.wait(), if status.is_none() => match exited {
                    Ok(exited) => {
                        status = Some(exited);
                        deadline.get_or_insert_with(|| Instant::now() + DRAIN_WAIT);
                    }
                    Err(_) => break,
                },
                () = sleep_until(until) => break,
            }
        }
        if status.is_none() {
            // It keeps running with its stdout closed: it is reaped later,
            // without the Client.
            tokio::spawn(async move { child.wait().await });
        }
        status
    }

    async fn forward(&self, data: &[u8], stderr: bool) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let body = Body::MuxData(MuxData {
            channel: self.channel,
            data: data.to_vec(),
            stderr,
        });
        send(&self.out, body).await;
    }
}

/// Reads once: the bytes read, or `None` at the end. Never finishes when
/// there is nothing to read from.
async fn read_from(
    pipe: Option<&mut (impl tokio::io::AsyncRead + Unpin)>,
    buf: &mut [u8],
) -> Option<usize> {
    let Some(pipe) = pipe else {
        return std::future::pending().await;
    };
    match pipe.read(buf).await {
        Ok(0) | Err(_) => None,
        Ok(n) => Some(n),
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn exit(channel: u32, status: Option<ExitStatus>, refused: String) -> Body {
    use std::os::unix::process::ExitStatusExt;
    let (exit_status, signal) = match status {
        Some(status) => match (status.code(), status.signal()) {
            (Some(code), _) => (Some(code as u32), String::new()),
            (None, Some(signal)) => (None, signal_name(signal)),
            (None, None) => (None, String::new()),
        },
        None => (None, String::new()),
    };
    Body::MuxExit(MuxExit {
        channel,
        exit_status,
        signal,
        refused,
    })
}

/// A signal's name without `SIG`, as SSH names it, or its number.
fn signal_name(signal: i32) -> String {
    let name = match signal {
        1 => "HUP",
        2 => "INT",
        3 => "QUIT",
        4 => "ILL",
        6 => "ABRT",
        8 => "FPE",
        9 => "KILL",
        10 => "USR1",
        11 => "SEGV",
        12 => "USR2",
        13 => "PIPE",
        14 => "ALRM",
        15 => "TERM",
        _ => return signal.to_string(),
    };
    name.to_owned()
}

async fn send(out: &Outgoing, body: Body) {
    send_envelope(out, &Envelope::event(body)).await;
}

async fn send_envelope(out: &Outgoing, envelope: &Envelope) {
    match encode_frame(envelope) {
        Ok(frame) => {
            let _ = out.send(frame).await;
        }
        Err(error) => eprintln!("neno-server mux: cannot encode a frame: {error}"),
    }
}

/// The writer thread: the preamble, then every frame queued, in order.
/// Once stdout fails, the rest is dropped.
fn write_frames(output: File, mut frames: mpsc::Receiver<Vec<u8>>) {
    let mut output = io::BufWriter::new(output);
    let mut ok = output.write_all(PREAMBLE).is_ok();
    while let Some(frame) = frames.blocking_recv() {
        if ok {
            ok = output.write_all(&frame).is_ok();
            // Flush once nothing else is waiting.
            if ok && frames.is_empty() {
                ok = output.flush().is_ok();
            }
        }
    }
    let _ = output.flush();
}

/// The reader thread: frames from the Client, checked, until its side
/// ends or a frame's length can't be trusted.
fn read_frames(input: File, incoming: mpsc::Sender<Incoming>) {
    let mut input = BufReader::with_capacity(MAX_MUX_DATA, input);
    loop {
        let message = match read_frame(&mut input) {
            Ok(Some(envelope)) => match ToMux::from_envelope(envelope) {
                Ok(message) => Incoming::Message(message),
                Err(error) => Incoming::Refused(error),
            },
            Ok(None) => Incoming::End,
            Err(Ok(error)) => Incoming::Refused(error),
            Err(Err(error)) => {
                eprintln!("neno-server mux: reading the stream failed: {error}");
                Incoming::End
            }
        };
        let last = match &message {
            Incoming::End => true,
            Incoming::Refused(error) => error.is_fatal(),
            Incoming::Message(_) => false,
        };
        if incoming.blocking_send(message).is_err() || last {
            return;
        }
    }
}

/// One frame: `Ok(None)` at a clean end; `Err(Ok(_))` for a frame that
/// breaks the protocol, `Err(Err(_))` when the stream failed.
#[allow(clippy::type_complexity)]
fn read_frame(input: &mut impl Read) -> Result<Option<Envelope>, Result<ProtocolError, io::Error>> {
    let mut prefix = [0u8; LENGTH_PREFIX_LEN];
    let mut filled = 0;
    while filled < prefix.len() {
        match input.read(&mut prefix[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(Err(io::ErrorKind::UnexpectedEof.into())),
            Ok(n) => filled += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Err(error)),
        }
    }
    let len = frame_len(prefix).map_err(Ok)?;
    let mut payload = vec![0u8; len];
    input.read_exact(&mut payload).map_err(Err)?;
    decode_payload(&payload).map(Some).map_err(Ok)
}
