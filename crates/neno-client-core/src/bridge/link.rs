//! One bridge process and its channel: `neno-server bridge --stdio` on an
//! SSH exec channel (or, for tests, a local process), with frames going in
//! and coming out.
//!
//! A reader task decodes the bridge's stdout into envelopes and queues them
//! for whoever owns the channel. It never waits for that owner: russh
//! hands every channel's data over from the connection's one task, so a
//! channel that stops reading would stall every other channel to the Host.
//! Instead the queue is bounded in bytes ([`MAX_QUEUED`]); an owner that
//! lets it grow past that loses the channel, and attaching again catches
//! up, the way a worker drops an attacher that falls behind.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neno_proto::{
    Envelope, ErrorCode, LENGTH_PREFIX_LEN, ProtocolError, decode_payload, frame_len,
};
use russh::client::Msg;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin};
use tokio::sync::mpsc;

use super::BridgeError;
use crate::ssh::SshConnection;

/// The most bytes of frames queued for a channel's owner.
pub(crate) const MAX_QUEUED: usize = 64 * 1024 * 1024;

/// The most stderr kept for error messages.
const STDERR_LIMIT: usize = 16 * 1024;

/// The most unexpected output quoted back in [`BridgeError::Noise`].
const NOISE_LIMIT: usize = 4096;

/// How long a local bridge gets to exit once its output has ended.
const EXIT_WAIT: Duration = Duration::from_secs(2);

/// Called after each frame arrives, from the reader task.
pub type ActivityHandler = Arc<dyn Fn() + Send + Sync>;

/// How bridge processes are started: one per channel.
#[derive(Clone)]
pub enum Launcher {
    /// Exec channels on an SSH connection to the Host, each running the
    /// installed `neno-server` at `server_path` (an absolute path on the
    /// Host, such as [`crate::install::InstalledRelease::server_path`]).
    Ssh {
        /// The Host's one SSH connection; every channel shares it.
        connection: Arc<SshConnection>,
        /// The `neno-server` to run.
        server_path: String,
    },
    /// Local processes, for tests and development: `program` with exactly
    /// the environment `env`.
    Local {
        /// The `neno-server` binary.
        program: PathBuf,
        /// Its whole environment.
        env: Vec<(OsString, OsString)>,
    },
}

impl fmt::Debug for Launcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Launcher::Ssh { server_path, .. } => f
                .debug_struct("Ssh")
                .field("server_path", server_path)
                .finish_non_exhaustive(),
            Launcher::Local { program, .. } => f
                .debug_struct("Local")
                .field("program", program)
                .finish_non_exhaustive(),
        }
    }
}

/// What came over a channel.
pub(crate) enum Incoming {
    /// A frame.
    Frame(Envelope),
    /// The channel ended; nothing follows.
    Ended(Ending),
}

/// Why a channel ended, for error messages.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ending {
    /// What went wrong on our side, if anything did.
    pub(crate) problem: Option<String>,
    /// Text that came instead of the first frame (noisy login scripts).
    pub(crate) noise: Option<String>,
    /// The end of the bridge's stderr.
    pub(crate) stderr: String,
    /// The bridge's exit status, if it exited.
    pub(crate) exit_status: Option<u32>,
}

impl Ending {
    /// The error for a channel that ended before it should have.
    pub(crate) fn error(&self) -> BridgeError {
        if let Some(output) = &self.noise {
            return BridgeError::Noise {
                output: output.clone(),
            };
        }
        BridgeError::Closed {
            reason: self.to_string(),
        }
    }
}

impl fmt::Display for Ending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if let Some(problem) = &self.problem {
            parts.push(problem.clone());
        }
        if let Some(status) = self.exit_status {
            parts.push(format!("neno-server exited with status {status}"));
        }
        let stderr = self.stderr.trim();
        if !stderr.is_empty() {
            parts.push(format!("it said: {stderr}"));
        }
        if parts.is_empty() {
            f.write_str("the channel closed")
        } else {
            f.write_str(&parts.join("; "))
        }
    }
}

/// The receiving side of a channel, as its owner sees it.
pub(crate) struct Receiver {
    rx: mpsc::UnboundedReceiver<Incoming>,
    queued: Arc<AtomicUsize>,
}

impl Receiver {
    /// The next frame or the end, waiting for it.
    pub(crate) async fn recv(&mut self) -> Incoming {
        let incoming = self.rx.recv().await;
        self.received(incoming)
    }

    /// The next frame or the end, if one has arrived.
    pub(crate) fn try_recv(&mut self) -> Option<Incoming> {
        match self.rx.try_recv() {
            Ok(incoming) => Some(self.received(Some(incoming))),
            Err(mpsc::error::TryRecvError::Empty) => None,
            Err(mpsc::error::TryRecvError::Disconnected) => Some(self.received(None)),
        }
    }

    fn received(&self, incoming: Option<Incoming>) -> Incoming {
        match incoming {
            Some(Incoming::Frame(envelope)) => {
                self.queued
                    .fetch_sub(queued_size(&envelope), Ordering::Relaxed);
                Incoming::Frame(envelope)
            }
            Some(ended) => ended,
            None => Incoming::Ended(Ending {
                problem: Some("the channel's reader stopped".to_owned()),
                ..Ending::default()
            }),
        }
    }
}

fn queued_size(envelope: &Envelope) -> usize {
    prost::Message::encoded_len(envelope)
}

/// The sending side of a channel.
pub(crate) enum Sender {
    Ssh(ChannelWriteHalf<Msg>),
    /// The program's stdin, until it is closed.
    Local(Option<ChildStdin>),
}

impl Sender {
    /// Sends one frame.
    pub(crate) async fn send(&mut self, envelope: &Envelope) -> Result<(), BridgeError> {
        let frame = neno_proto::encode_frame(envelope)
            .map_err(|error| BridgeError::Protocol(error.to_string()))?;
        match self {
            Sender::Ssh(half) => half
                .data(&frame[..])
                .await
                .map_err(|error| BridgeError::Closed {
                    reason: format!("cannot write to the channel: {error}"),
                }),
            Sender::Local(stdin) => {
                let result = async {
                    let stdin = stdin.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?;
                    stdin.write_all(&frame).await?;
                    stdin.flush().await
                }
                .await;
                result.map_err(|error| BridgeError::Closed {
                    reason: format!("cannot write to the bridge: {error}"),
                })
            }
        }
    }

    /// Tells the program nothing more is coming, keeping the channel open
    /// for what it says as it exits (its end follows once it has exited).
    pub(crate) async fn finish(&mut self) {
        match self {
            Sender::Ssh(half) => {
                let _ = half.eof().await;
            }
            // Only closing the pipe tells the program.
            Sender::Local(stdin) => drop(stdin.take()),
        }
    }

    /// Tells the bridge nothing more is coming.
    pub(crate) async fn close(&mut self) {
        match self {
            Sender::Ssh(half) => {
                let _ = half.eof().await;
                let _ = half.close().await;
            }
            Sender::Local(stdin) => drop(stdin.take()),
        }
    }
}

/// A started bridge: its two directions.
pub(crate) struct Link {
    pub(crate) sender: Sender,
    pub(crate) receiver: Receiver,
}

/// Which `neno-server` subcommand a channel runs.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Program {
    /// `bridge --stdio`: a control or terminal channel.
    Bridge,
    /// `transfer --stdio`: a transfer channel.
    Transfer,
}

impl Program {
    fn subcommand(self) -> &'static str {
        match self {
            Program::Bridge => "bridge",
            Program::Transfer => "transfer",
        }
    }
}

impl Launcher {
    /// Ends the link at once, and with it every channel on it: for a link
    /// that stopped answering. Local bridges have no link to end.
    pub(crate) fn shut_down(&self) {
        if let Launcher::Ssh { connection, .. } = self {
            connection.shut_down();
        }
    }

    /// Starts one bridge. `on_activity` is called after each frame arrives.
    pub(crate) async fn launch(
        &self,
        storage_quota: u64,
        on_activity: Option<ActivityHandler>,
    ) -> Result<Link, BridgeError> {
        self.launch_program(Program::Bridge, storage_quota, on_activity)
            .await
    }

    /// Starts `program` on a channel of its own. `on_activity` is called
    /// after each frame arrives.
    pub(crate) async fn launch_program(
        &self,
        subcommand: Program,
        storage_quota: u64,
        on_activity: Option<ActivityHandler>,
    ) -> Result<Link, BridgeError> {
        let (tx, rx) = mpsc::unbounded_channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let queue = Queue {
            tx,
            queued: queued.clone(),
            on_activity,
        };
        let sender = match self {
            Launcher::Ssh {
                connection,
                server_path,
            } => {
                let command = format!(
                    "{} {} --stdio --storage-quota {storage_quota}",
                    quote(server_path)?,
                    subcommand.subcommand()
                );
                let channel = connection
                    .open_session_channel()
                    .await
                    .map_err(|error| BridgeError::Launch(error.to_string()))?;
                channel
                    .exec(true, command)
                    .await
                    .map_err(|error| BridgeError::Launch(error.to_string()))?;
                let (read_half, write_half) = channel.split();
                // The reader keeps the connection open while its channel
                // is: dropping the last handle closes the socket.
                let connection = connection.clone();
                tokio::spawn(async move {
                    read_ssh(read_half, queue).await;
                    drop(connection);
                });
                Sender::Ssh(write_half)
            }
            Launcher::Local { program, env } => {
                let mut child = tokio::process::Command::new(program)
                    .args([subcommand.subcommand(), "--stdio", "--storage-quota"])
                    .arg(storage_quota.to_string())
                    .env_clear()
                    .envs(env.iter().map(|(k, v)| (k, v)))
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()
                    .map_err(|error| {
                        BridgeError::Launch(format!("cannot run {}: {error}", program.display()))
                    })?;
                let stdin = child.stdin.take().expect("piped stdin");
                tokio::spawn(read_local(child, queue));
                Sender::Local(Some(stdin))
            }
        };
        Ok(Link {
            sender,
            receiver: Receiver { rx, queued },
        })
    }
}

/// `path` in single quotes, which every login shell (sh, bash, zsh, ksh,
/// fish, csh) reads the same way, unless it holds a character one of them
/// treats specially even there.
fn quote(path: &str) -> Result<String, BridgeError> {
    if path.is_empty() || path.contains(['\'', '\\', '!', '\n', '\r']) {
        return Err(BridgeError::Launch(format!(
            "the path {path:?} can't be quoted for every shell"
        )));
    }
    Ok(format!("'{path}'"))
}

/// Where the reader task puts what it decodes.
struct Queue {
    tx: mpsc::UnboundedSender<Incoming>,
    queued: Arc<AtomicUsize>,
    on_activity: Option<ActivityHandler>,
}

impl Queue {
    /// Queues a frame; `false` once the owner is gone or too far behind.
    fn frame(&self, envelope: Envelope) -> bool {
        let size = queued_size(&envelope);
        if self.queued.fetch_add(size, Ordering::Relaxed) + size > MAX_QUEUED {
            return false;
        }
        let sent = self.tx.send(Incoming::Frame(envelope)).is_ok();
        self.wake();
        sent
    }

    fn end(&self, ending: Ending) {
        let _ = self.tx.send(Incoming::Ended(ending));
        self.wake();
    }

    fn wake(&self) {
        if let Some(on_activity) = &self.on_activity {
            on_activity();
        }
    }
}

/// Splits a byte stream into frames.
#[derive(Default)]
struct Decoder {
    buf: VecDeque<u8>,
    /// Whether a frame has been decoded: text before the first one is
    /// noise from login scripts, not a protocol error.
    started: bool,
}

enum Decoded {
    Frame(Envelope),
    /// The stream can't go on.
    Broken(Ending),
}

impl Decoder {
    fn push(&mut self, data: &[u8]) {
        self.buf.extend(data);
    }

    fn next(&mut self) -> Option<Decoded> {
        loop {
            if self.buf.len() < LENGTH_PREFIX_LEN {
                return None;
            }
            let mut prefix = [0u8; LENGTH_PREFIX_LEN];
            for (i, byte) in prefix.iter_mut().enumerate() {
                *byte = self.buf[i];
            }
            let len = match frame_len(prefix) {
                Ok(len) => len,
                Err(error) => return Some(Decoded::Broken(self.broken(&error))),
            };
            if self.buf.len() < LENGTH_PREFIX_LEN + len {
                return None;
            }
            let payload: Vec<u8> = self
                .buf
                .range(LENGTH_PREFIX_LEN..LENGTH_PREFIX_LEN + len)
                .copied()
                .collect();
            match decode_payload(&payload) {
                Ok(envelope) => {
                    self.buf.drain(..LENGTH_PREFIX_LEN + len);
                    self.started = true;
                    return Some(Decoded::Frame(envelope));
                }
                // A message from a newer Release: skip it.
                Err(error) if self.started && error.code == ErrorCode::UnknownMessage => {
                    self.buf.drain(..LENGTH_PREFIX_LEN + len);
                }
                Err(error) => return Some(Decoded::Broken(self.broken(&error))),
            }
        }
    }

    fn broken(&self, error: &ProtocolError) -> Ending {
        if self.started {
            return Ending {
                problem: Some(format!("the bridge sent a bad frame: {error}")),
                ..Ending::default()
            };
        }
        let bytes: Vec<u8> = self.buf.iter().take(NOISE_LIMIT).copied().collect();
        Ending {
            noise: Some(String::from_utf8_lossy(&bytes).into_owned()),
            ..Ending::default()
        }
    }

    /// Text that arrived but never made a frame, when nothing did.
    fn leftover_noise(&self) -> Option<String> {
        (!self.started && !self.buf.is_empty()).then(|| {
            let bytes: Vec<u8> = self.buf.iter().take(NOISE_LIMIT).copied().collect();
            String::from_utf8_lossy(&bytes).into_owned()
        })
    }
}

/// Decodes what arrived and queues it; `Err` once the channel is done for.
fn deliver(decoder: &mut Decoder, queue: &Queue, data: &[u8]) -> Result<(), Ending> {
    decoder.push(data);
    while let Some(decoded) = decoder.next() {
        match decoded {
            Decoded::Frame(envelope) => {
                if !queue.frame(envelope) {
                    return Err(Ending {
                        problem: Some(
                            "the Client fell too far behind the bridge's output".to_owned(),
                        ),
                        ..Ending::default()
                    });
                }
            }
            Decoded::Broken(ending) => return Err(ending),
        }
    }
    Ok(())
}

/// Appends to a capped stderr buffer.
fn keep_stderr(stderr: &mut Vec<u8>, data: &[u8]) {
    let room = STDERR_LIMIT.saturating_sub(stderr.len());
    stderr.extend_from_slice(&data[..data.len().min(room)]);
}

async fn read_ssh(mut read_half: ChannelReadHalf, queue: Queue) {
    let mut decoder = Decoder::default();
    let mut stderr = Vec::new();
    let mut ending = Ending::default();
    // On giving up, `read_half` is dropped, so russh's connection task
    // never waits for this channel.
    let mut broken: Option<Ending> = None;
    while let Some(message) = read_half.wait().await {
        match message {
            ChannelMsg::Data { data } => {
                if let Err(problem) = deliver(&mut decoder, &queue, &data) {
                    broken = Some(problem);
                    break;
                }
            }
            ChannelMsg::ExtendedData { data, ext: 1 } => keep_stderr(&mut stderr, &data),
            ChannelMsg::ExitStatus { exit_status } => ending.exit_status = Some(exit_status),
            ChannelMsg::ExitSignal { signal_name, .. } => {
                ending.problem = Some(format!("neno-server was killed by {signal_name:?}"));
            }
            ChannelMsg::Failure => {
                ending.problem = Some("the Host refused to run neno-server".to_owned());
                break;
            }
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    if let Some(problem) = broken {
        ending.problem = problem.problem;
        ending.noise = problem.noise;
    } else if ending.noise.is_none() {
        ending.noise = decoder.leftover_noise();
    }
    ending.stderr = String::from_utf8_lossy(&stderr).into_owned();
    queue.end(ending);
}

async fn read_local(mut child: Child, queue: Queue) {
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let stderr_task = child.stderr.take().map(|pipe| {
        let stderr = stderr.clone();
        tokio::spawn(collect_stderr(pipe, stderr))
    });
    let mut ending = Ending::default();
    let mut decoder = Decoder::default();
    if let Err(problem) = read_stdout(stdout, &mut decoder, &queue).await {
        ending.problem = problem.problem;
        ending.noise = problem.noise;
        let _ = child.start_kill();
    } else {
        ending.noise = decoder.leftover_noise();
    }
    if let Ok(Ok(status)) = tokio::time::timeout(EXIT_WAIT, child.wait()).await {
        ending.exit_status = status.code().map(|code| code as u32);
    }
    if let Some(task) = stderr_task {
        let _ = tokio::time::timeout(EXIT_WAIT, task).await;
    }
    ending.stderr =
        String::from_utf8_lossy(&stderr.lock().unwrap_or_else(|e| e.into_inner())).into_owned();
    queue.end(ending);
}

async fn read_stdout(
    mut stdout: impl AsyncRead + Unpin,
    decoder: &mut Decoder,
    queue: &Queue,
) -> Result<(), Ending> {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match stdout.read(&mut buf).await {
            Ok(0) | Err(_) => return Ok(()),
            Ok(n) => deliver(decoder, queue, &buf[..n])?,
        }
    }
}

async fn collect_stderr(mut pipe: impl AsyncRead + Unpin, stderr: Arc<Mutex<Vec<u8>>>) {
    let mut buf = [0u8; 4096];
    while let Ok(n) = pipe.read(&mut buf).await {
        if n == 0 {
            break;
        }
        keep_stderr(
            &mut stderr.lock().unwrap_or_else(|e| e.into_inner()),
            &buf[..n],
        );
    }
}
