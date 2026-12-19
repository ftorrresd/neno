//! One bridge process and its channel: `neno-server bridge --stdio` on a
//! channel to the Host ([`HostChannels`]), or, for tests, a local process,
//! with frames going in and coming out.
//!
//! A reader task decodes the bridge's stdout into envelopes and queues them
//! for whoever owns the channel. It never waits for that owner: the SSH
//! client hands every channel's data over from the connection's one task,
//! so a channel that stops reading would stall every other channel to the
//! Host. Instead the queue is bounded in bytes ([`MAX_QUEUED`]); an owner
//! that lets it grow past that loses the channel, and attaching again
//! catches up, the way a worker drops an attacher that falls behind.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use neno_proto::{
    Envelope, ErrorCode, LENGTH_PREFIX_LEN, ProtocolError, decode_payload, frame_len,
};
use tokio::sync::mpsc;

use super::BridgeError;
use crate::channel::{
    ChannelEvent, ChannelInput, ChannelOutput, HostChannels, LocalChannels, ServerCommand,
};

/// The most bytes of frames queued for a channel's owner.
pub(crate) const MAX_QUEUED: usize = 64 * 1024 * 1024;

/// The most stderr kept for error messages.
const STDERR_LIMIT: usize = 16 * 1024;

/// The most unexpected output quoted back in [`BridgeError::Noise`].
const NOISE_LIMIT: usize = 4096;

/// Called after each frame arrives, from the reader task.
pub type ActivityHandler = Arc<dyn Fn() + Send + Sync>;

/// How bridge processes are started: one per channel.
#[derive(Clone)]
pub enum Launcher {
    /// Channels to the Host, each running the `neno-server` of the
    /// installed Release `release_id` ([`HostChannels::open_server`]).
    Host {
        /// The Host's channels; every bridge shares them.
        channels: Arc<dyn HostChannels>,
        /// The Release.
        release_id: String,
        /// Its `neno-server`: an absolute path on the Host, such as
        /// [`crate::install::InstalledRelease::server_path`].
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
            Launcher::Host {
                release_id,
                server_path,
                ..
            } => f
                .debug_struct("Host")
                .field("release_id", release_id)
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
pub(crate) struct Sender(Box<dyn ChannelInput>);

impl Sender {
    /// Sends one frame.
    pub(crate) async fn send(&mut self, envelope: &Envelope) -> Result<(), BridgeError> {
        let frame = neno_proto::encode_frame(envelope)
            .map_err(|error| BridgeError::Protocol(error.to_string()))?;
        self.0
            .write(&frame)
            .await
            .map_err(|error| BridgeError::Closed {
                reason: format!("cannot write to the bridge: {error}"),
            })
    }

    /// Tells the program nothing more is coming, keeping the channel open
    /// for what it says as it exits (its end follows once it has exited).
    pub(crate) async fn finish(&mut self) {
        self.0.finish().await;
    }

    /// Tells the bridge nothing more is coming.
    pub(crate) async fn close(&mut self) {
        self.0.close().await;
    }
}

/// A started bridge: its two directions.
pub(crate) struct Link {
    pub(crate) sender: Sender,
    pub(crate) receiver: Receiver,
}

pub(crate) use crate::channel::ServerProgram as Program;

impl Launcher {
    /// Ends every channel to the Host at once: for a Host that stopped
    /// answering. Local bridges have nothing to end (each runs on
    /// channels of its own).
    pub(crate) fn shut_down(&self) {
        if let Launcher::Host { channels, .. } = self {
            channels.shut_down();
        }
    }

    /// Whether `self` and `other` start the same `neno-server` on the same
    /// channels.
    pub fn same_as(&self, other: &Launcher) -> bool {
        match (self, other) {
            (
                Launcher::Host {
                    channels: a,
                    release_id: release_a,
                    server_path: path_a,
                },
                Launcher::Host {
                    channels: b,
                    release_id: release_b,
                    server_path: path_b,
                },
            ) => Arc::ptr_eq(a, b) && release_a == release_b && path_a == path_b,
            (
                Launcher::Local {
                    program: a,
                    env: env_a,
                },
                Launcher::Local {
                    program: b,
                    env: env_b,
                },
            ) => a == b && env_a == env_b,
            _ => false,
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
        program: Program,
        storage_quota: u64,
        on_activity: Option<ActivityHandler>,
    ) -> Result<Link, BridgeError> {
        let (channels, opened): (Arc<dyn HostChannels>, _) = match self {
            Launcher::Host {
                channels,
                release_id,
                server_path,
            } => {
                let server = ServerCommand {
                    release_id: release_id.clone(),
                    path: server_path.clone(),
                    program,
                    storage_quota,
                };
                (channels.clone(), channels.open_server(&server).await)
            }
            Launcher::Local { program: path, env } => {
                let local = LocalChannels::new(env.clone());
                let opened = local.open(&program.command(path, storage_quota)).await;
                (Arc::new(local), opened)
            }
        };
        let channel = opened.map_err(|error| BridgeError::Launch(error.to_string()))?;
        let (tx, rx) = mpsc::unbounded_channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let queue = Queue {
            tx,
            queued: queued.clone(),
            on_activity,
        };
        tokio::spawn(async move {
            read(channel.output, queue).await;
            // The channels stay open while this one is: dropping the last
            // handle to them may end them (an SSH client disconnects).
            drop(channels);
        });
        Ok(Link {
            sender: Sender(channel.input),
            receiver: Receiver { rx, queued },
        })
    }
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

/// Reads the bridge's output until its channel closes, then queues the end.
async fn read(mut output: Box<dyn ChannelOutput>, queue: Queue) {
    let mut decoder = Decoder::default();
    let mut stderr = Vec::new();
    let mut ending = Ending::default();
    let mut broken: Option<Ending> = None;
    while let Some(event) = output.next().await {
        match event {
            ChannelEvent::Stdout(data) => {
                if let Err(problem) = deliver(&mut decoder, &queue, &data) {
                    broken = Some(problem);
                    break;
                }
            }
            ChannelEvent::Stderr(data) => keep_stderr(&mut stderr, &data),
            ChannelEvent::Exited(status) => ending.exit_status = Some(status),
            ChannelEvent::Killed(signal) => {
                ending.problem = Some(format!("neno-server was killed by {signal}"));
            }
            ChannelEvent::Refused => {
                ending.problem = Some("the Host refused to run neno-server".to_owned());
                break;
            }
        }
    }
    // On giving up, the output goes at once: the SSH client never waits for
    // this channel again, and a local bridge is killed.
    drop(output);
    if let Some(problem) = broken {
        ending.problem = problem.problem;
        ending.noise = problem.noise;
    } else if ending.noise.is_none() {
        ending.noise = decoder.leftover_noise();
    }
    ending.stderr = String::from_utf8_lossy(&stderr).into_owned();
    queue.end(ending);
}
