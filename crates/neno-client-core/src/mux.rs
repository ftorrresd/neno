//! The Client's half of `neno-server mux --stdio` (`neno_proto::mux`): every
//! channel to a Host over one byte stream, such as the stdin and stdout of
//! the one `ssh` run that reaches it ([`crate::system_ssh`]).
//!
//! [`MuxChannels`] is the Host's [`HostChannels`]: a channel is a
//! `MuxOpen` naming the Release and the `neno-server` program
//! ([`HostChannels::open_server`]); the mux runs nothing else, so
//! [`HostChannels::open`] (installing's shell scripts) is refused.
//!
//! - **Starting.** [`MuxChannels::start`] skips what the Host's login
//!   scripts printed before the mux's preamble (at most
//!   `neno_proto::mux::MAX_NOISE` bytes), then waits for the
//!   [`MuxHello`], which says which Release the mux is and which Releases
//!   are installed ([`MuxChannels::hello`]).
//! - **Tasks.** A reader task decodes the mux's frames and hands each
//!   channel's data and end to that channel's queue; it never waits for a
//!   channel's owner (the bridge's reader bounds what it keeps, see
//!   `bridge::link`). A writer task writes the frames every channel queues,
//!   in order. Channel IDs count up from 1 and are never reused.
//! - **Flow control.** None in revision 1: a channel's input is split into
//!   frames of at most `MAX_MUX_DATA` bytes and queued for the writer.
//!   Per-channel credit (and round-robin sending, so a Transfer can't
//!   delay a keystroke) goes between [`MuxInput::write`] and the writer
//!   task, and between the reader task and each channel's queue.
//! - **The end.** When the stream ends or fails, or on
//!   [`HostChannels::shut_down`], every channel ends (its output returns
//!   `None`), nothing more opens, and the `on_shut_down` callback given to
//!   [`MuxChannels::start`] runs (it ends the `ssh` run).

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use neno_proto::mux::{MAX_MUX_DATA, MAX_NOISE, PREAMBLE};
use neno_proto::{
    Body, Envelope, LENGTH_PREFIX_LEN, MuxClose, MuxData, MuxEof, MuxExit, MuxHello, MuxOpen,
    MuxProgram, decode_payload, encode_frame, frame_len,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch};

use crate::channel::{
    BoxFuture, Channel, ChannelError, ChannelEvent, ChannelInput, ChannelOutput, Command,
    HostChannels, ServerCommand, ServerProgram,
};

/// Why a mux didn't start.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MuxError {
    /// The stream ended before the mux said hello.
    #[error("the stream ended before neno-server mux started")]
    Ended,
    /// Something other than the mux's preamble came first, for longer
    /// than login scripts print.
    #[error("the Host printed more than {MAX_NOISE} bytes before neno-server mux started")]
    Noise,
    /// The mux broke its protocol.
    #[error("neno-server mux broke its protocol: {0}")]
    Protocol(String),
}

/// Called once when the channels shut down.
pub type ShutDownHandler = Box<dyn FnOnce() + Send>;

/// The channels of one mux. See the [module docs](self).
pub struct MuxChannels {
    shared: Arc<Shared>,
    hello: MuxHello,
}

/// What the handles and the tasks share.
struct Shared {
    /// Frames for the writer task.
    out: mpsc::UnboundedSender<Vec<u8>>,
    /// The open channels' queues.
    channels: Mutex<HashMap<u32, mpsc::UnboundedSender<ChannelEvent>>>,
    next_channel: AtomicU32,
    closed: watch::Sender<bool>,
    on_shut_down: Mutex<Option<ShutDownHandler>>,
}

impl Shared {
    fn channels(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<u32, mpsc::UnboundedSender<ChannelEvent>>> {
        self.channels.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn send(&self, body: Body) -> Result<(), ChannelError> {
        let frame = encode_frame(&Envelope::event(body))
            .map_err(|error| ChannelError::new(error.to_string()))?;
        self.out
            .send(frame)
            .map_err(|_| ChannelError::new("the link to the Host closed"))
    }

    /// Ends every channel, once.
    fn close(&self) {
        self.closed.send_replace(true);
        self.channels().clear();
        let handler = self
            .on_shut_down
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handler) = handler {
            handler();
        }
    }
}

impl fmt::Debug for MuxChannels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MuxChannels")
            .field("hello", &self.hello)
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

impl MuxChannels {
    /// Starts the Client's side of a mux whose output is `reader` and whose
    /// input is `writer`, once it has said hello. `on_shut_down` runs once
    /// the channels end, whatever ends them; not at all if the mux never
    /// said hello. Needs a tokio runtime.
    pub async fn start<R, W>(
        reader: R,
        writer: W,
        on_shut_down: ShutDownHandler,
    ) -> Result<MuxChannels, MuxError>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let mut reader = BufReader::with_capacity(MAX_MUX_DATA, reader);
        let hello = match greet(&mut reader).await {
            Ok(hello) => hello,
            Err(error) => return Err(error),
        };
        let (out, frames) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            out,
            channels: Mutex::new(HashMap::new()),
            next_channel: AtomicU32::new(1),
            closed: watch::Sender::new(false),
            on_shut_down: Mutex::new(Some(on_shut_down)),
        });
        tokio::spawn(write_frames(writer, frames, shared.clone()));
        tokio::spawn(read_frames(reader, shared.clone()));
        Ok(MuxChannels { shared, hello })
    }

    /// What the mux said about itself.
    pub fn hello(&self) -> &MuxHello {
        &self.hello
    }

    /// Waits until the channels have ended.
    pub async fn closed(&self) {
        let mut closed = self.shared.closed.subscribe();
        let _ = closed.wait_for(|closed| *closed).await;
    }
}

impl Drop for MuxChannels {
    fn drop(&mut self) {
        self.shared.close();
    }
}

impl HostChannels for MuxChannels {
    fn open<'a>(&'a self, command: &'a Command) -> BoxFuture<'a, Result<Channel, ChannelError>> {
        Box::pin(async move {
            Err(ChannelError::new(format!(
                "neno-server mux runs only neno-server's bridge and transfer, not {}",
                command.program().to_string_lossy()
            )))
        })
    }

    fn open_server<'a>(
        &'a self,
        server: &'a ServerCommand,
    ) -> BoxFuture<'a, Result<Channel, ChannelError>> {
        Box::pin(async move {
            if self.is_closed() {
                return Err(ChannelError::new("the link to the Host closed"));
            }
            let channel = self.shared.next_channel.fetch_add(1, Ordering::Relaxed);
            let (events, queue) = mpsc::unbounded_channel();
            self.shared.channels().insert(channel, events);
            let program = match server.program {
                ServerProgram::Bridge => MuxProgram::Bridge,
                ServerProgram::Transfer => MuxProgram::Transfer,
            };
            let release_id = match server.release_id == self.hello.release_id {
                true => String::new(),
                false => server.release_id.clone(),
            };
            let opened = self.shared.send(Body::MuxOpen(MuxOpen {
                channel,
                release_id,
                program: program as i32,
                storage_quota: server.storage_quota,
            }));
            if let Err(error) = opened {
                self.shared.channels().remove(&channel);
                return Err(error);
            }
            Ok(Channel {
                input: Box::new(MuxInput {
                    channel,
                    shared: self.shared.clone(),
                    closed: false,
                }),
                output: Box::new(MuxOutput {
                    channel,
                    queue,
                    shared: self.shared.clone(),
                    ended: false,
                }),
            })
        })
    }

    fn shut_down(&self) {
        self.shared.close();
    }

    fn is_closed(&self) -> bool {
        *self.shared.closed.borrow()
    }
}

/// A channel's stdin.
pub struct MuxInput {
    channel: u32,
    shared: Arc<Shared>,
    closed: bool,
}

impl ChannelInput for MuxInput {
    fn write<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), ChannelError>> {
        Box::pin(async move {
            if self.closed {
                return Err(ChannelError::new("the channel was closed"));
            }
            for chunk in data.chunks(MAX_MUX_DATA) {
                self.shared.send(Body::MuxData(MuxData {
                    channel: self.channel,
                    data: chunk.to_vec(),
                    stderr: false,
                }))?;
            }
            Ok(())
        })
    }

    fn finish(&mut self) -> BoxFuture<'_, ()> {
        if !self.closed {
            let _ = self.shared.send(Body::MuxEof(MuxEof {
                channel: self.channel,
            }));
        }
        Box::pin(async {})
    }

    fn close(&mut self) -> BoxFuture<'_, ()> {
        if !std::mem::replace(&mut self.closed, true) {
            let _ = self.shared.send(Body::MuxClose(MuxClose {
                channel: self.channel,
            }));
        }
        Box::pin(async {})
    }
}

/// A channel's output. Dropping it before the channel ended closes it.
pub struct MuxOutput {
    channel: u32,
    queue: mpsc::UnboundedReceiver<ChannelEvent>,
    shared: Arc<Shared>,
    ended: bool,
}

impl ChannelOutput for MuxOutput {
    fn next(&mut self) -> BoxFuture<'_, Option<ChannelEvent>> {
        Box::pin(async move {
            let event = self.queue.recv().await;
            if event.is_none() {
                self.ended = true;
            }
            event
        })
    }
}

impl Drop for MuxOutput {
    fn drop(&mut self) {
        if !self.ended && self.shared.channels().remove(&self.channel).is_some() {
            let _ = self.shared.send(Body::MuxClose(MuxClose {
                channel: self.channel,
            }));
        }
    }
}

/// Skips login scripts' noise up to the preamble, then reads the hello.
async fn greet<R: AsyncRead + Unpin>(reader: &mut R) -> Result<MuxHello, MuxError> {
    let mut seen: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    // Byte by byte: nothing after the preamble may be consumed here.
    loop {
        if seen.ends_with(PREAMBLE)
            && (seen.len() == PREAMBLE.len() || seen[seen.len() - PREAMBLE.len() - 1] == b'\n')
        {
            break;
        }
        if seen.len() >= MAX_NOISE + PREAMBLE.len() {
            return Err(MuxError::Noise);
        }
        match reader.read(&mut byte).await {
            Ok(1) => seen.push(byte[0]),
            _ => return Err(MuxError::Ended),
        }
    }
    match read_frame(reader).await? {
        Some(Envelope {
            body: Some(Body::MuxHello(hello)),
            ..
        }) => Ok(hello),
        Some(other) => Err(MuxError::Protocol(format!(
            "it started with {:?} instead of MuxHello",
            other.body
        ))),
        None => Err(MuxError::Ended),
    }
}

/// Reads one frame; `Ok(None)` at a clean end.
async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Option<Envelope>, MuxError> {
    let mut prefix = [0u8; LENGTH_PREFIX_LEN];
    match reader.read_exact(&mut prefix).await {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(_) => return Err(MuxError::Ended),
    }
    let len = frame_len(prefix).map_err(|error| MuxError::Protocol(error.to_string()))?;
    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .await
        .map_err(|_| MuxError::Ended)?;
    match decode_payload(&payload) {
        Ok(envelope) => Ok(Some(envelope)),
        // A message this Release doesn't know: skipped, as the bridge
        // protocol's readers do.
        Err(error) if !error.is_fatal() => Ok(Some(Envelope {
            version: neno_proto::ENVELOPE_VERSION,
            request_id: error.request_id,
            body: None,
        })),
        Err(error) => Err(MuxError::Protocol(error.to_string())),
    }
}

/// The reader task: hands each channel what the mux sent it, until the
/// stream ends.
async fn read_frames<R: AsyncRead + Unpin>(mut reader: R, shared: Arc<Shared>) {
    let mut closed = shared.closed.subscribe();
    loop {
        let frame = tokio::select! {
            frame = read_frame(&mut reader) => frame,
            _ = closed.wait_for(|closed| *closed) => break,
        };
        let Ok(Some(envelope)) = frame else { break };
        match envelope.body {
            Some(Body::MuxData(MuxData {
                channel,
                data,
                stderr,
            })) => {
                let event = match stderr {
                    true => ChannelEvent::Stderr(data),
                    false => ChannelEvent::Stdout(data),
                };
                if let Some(queue) = shared.channels().get(&channel) {
                    let _ = queue.send(event);
                }
            }
            Some(Body::MuxExit(exit)) => {
                if let Some(queue) = shared.channels().remove(&exit.channel) {
                    for event in exit_events(exit) {
                        let _ = queue.send(event);
                    }
                }
            }
            // The mux's errors are about frames this side sent wrong: a
            // bug, with nothing to do here but carry on.
            _ => {}
        }
    }
    shared.close();
}

/// What a [`MuxExit`] means for the channel's owner.
fn exit_events(exit: MuxExit) -> Vec<ChannelEvent> {
    if !exit.refused.is_empty() {
        let mut message = exit.refused.into_bytes();
        message.push(b'\n');
        return vec![ChannelEvent::Stderr(message), ChannelEvent::Refused];
    }
    match (exit.exit_status, exit.signal) {
        (Some(status), _) => vec![ChannelEvent::Exited(status)],
        (None, signal) if !signal.is_empty() => vec![ChannelEvent::Killed(signal)],
        _ => Vec::new(),
    }
}

/// The writer task: every frame queued, in order, until the stream fails
/// or the channels end.
async fn write_frames<W: AsyncWrite + Unpin>(
    mut writer: W,
    mut frames: mpsc::UnboundedReceiver<Vec<u8>>,
    shared: Arc<Shared>,
) {
    let mut closed = shared.closed.subscribe();
    loop {
        let frame = tokio::select! {
            frame = frames.recv() => frame,
            _ = closed.wait_for(|closed| *closed) => None,
        };
        let Some(frame) = frame else { break };
        if writer.write_all(&frame).await.is_err() {
            break;
        }
        if frames.is_empty() && writer.flush().await.is_err() {
            break;
        }
    }
    let _ = writer.shutdown().await;
    shared.close();
}
