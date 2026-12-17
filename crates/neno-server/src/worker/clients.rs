//! The worker's connections: one reader and one writer task per connection,
//! and what each message does.
//!
//! A connection starts by exchanging `Hello`, then `Attach`es. Only attached
//! connections get `Output`. Each has a bounded outgoing queue; one that
//! falls behind is disconnected, so the PTY never waits for it.
//!
//! The latest connection to attach holds Control: only its presentation
//! facts are taken, and only it gets clipboard writes. When it leaves,
//! nobody holds Control until the next attach.

use std::collections::HashMap;
use std::time::Duration;

use neno_proto::{
    Attach, Attached, Body, Detached, Envelope, ErrorCode, Hello, PROTOCOL_REVISION,
    PresentationFacts, ProtocolError, SessionChanged, SessionInfo, decode_payload, encode_frame,
    frame_len,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::presentation::Presentation;
use super::{SessionState, Size, log};
use crate::record::session_name;
use crate::release::ReleaseIdentity;

/// The largest width or height a Session accepts.
const MAX_CELLS: u32 = 4096;

/// Messages queued for one connection before it counts as fallen behind.
const QUEUE_LEN: usize = 128;

/// Identifies one connection while it is open.
pub(super) type ClientId = u64;

/// What a connection's reader task reports to the event loop.
pub(super) enum ClientEvent {
    /// A valid envelope arrived.
    Frame(ClientId, Envelope),
    /// A frame broke the protocol.
    Refused(ClientId, ProtocolError),
    /// The connection closed.
    Closed(ClientId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Waiting for `Hello`.
    Greeting,
    /// `Hello` exchanged; may attach.
    Ready,
    /// Gets output and may send input.
    Attached,
}

struct Client {
    queue: mpsc::Sender<Envelope>,
    reader: JoinHandle<()>,
    writer: JoinHandle<()>,
    stage: Stage,
}

/// Every open connection.
#[derive(Default)]
pub(super) struct Clients {
    next_id: ClientId,
    clients: HashMap<ClientId, Client>,
    /// The attached connection in Control, if any.
    control: Option<ClientId>,
}

impl Clients {
    /// Takes a new connection, if it comes from this user.
    pub(super) fn accept(&mut self, stream: UnixStream, events: &mpsc::Sender<ClientEvent>) {
        let uid = rustix::process::getuid().as_raw();
        match stream.peer_cred() {
            Ok(cred) if cred.uid() == uid => {}
            Ok(cred) => {
                log(format_args!("refused a connection from uid {}", cred.uid()));
                return;
            }
            Err(error) => {
                log(format_args!("refused a connection: {error}"));
                return;
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        let (read_half, write_half) = stream.into_split();
        let (queue, outgoing) = mpsc::channel(QUEUE_LEN);
        self.clients.insert(
            id,
            Client {
                queue,
                reader: tokio::spawn(read_frames(id, read_half, events.clone())),
                writer: tokio::spawn(write_frames(write_half, outgoing)),
                stage: Stage::Greeting,
            },
        );
    }

    /// Sends to every attached connection.
    pub(super) fn broadcast(&mut self, envelope: Envelope) {
        self.broadcast_except(envelope, &[]);
    }

    /// Sends to every attached connection but those in `except`.
    pub(super) fn broadcast_except(&mut self, envelope: Envelope, except: &[ClientId]) {
        let attached: Vec<ClientId> = self
            .clients
            .iter()
            .filter(|(id, client)| client.stage == Stage::Attached && !except.contains(id))
            .map(|(&id, _)| id)
            .collect();
        for id in attached {
            self.send(id, envelope.clone());
        }
    }

    /// Sends to the attached connection in Control, if there is one.
    pub(super) fn send_to_control(&mut self, envelope: Envelope) {
        if let Some(id) = self.control {
            self.send(id, envelope);
        }
    }

    /// Queues a message for one connection; disconnects it if its queue is
    /// full.
    pub(super) fn send(&mut self, id: ClientId, envelope: Envelope) {
        let Some(client) = self.clients.get(&id) else {
            return;
        };
        if client.queue.try_send(envelope).is_err() {
            log(format_args!("disconnected a connection that fell behind"));
            self.close(id);
        }
    }

    /// How many connections are attached.
    pub(super) fn attached(&self) -> u32 {
        let attached = self
            .clients
            .values()
            .filter(|client| client.stage == Stage::Attached)
            .count();
        u32::try_from(attached).unwrap_or(u32::MAX)
    }

    fn stage(&self, id: ClientId) -> Option<Stage> {
        self.clients.get(&id).map(|client| client.stage)
    }

    fn set_stage(&mut self, id: ClientId, stage: Stage) {
        if let Some(client) = self.clients.get_mut(&id) {
            client.stage = stage;
        }
    }

    /// Closes a connection once its queued messages are written.
    fn close(&mut self, id: ClientId) {
        if self.control == Some(id) {
            self.control = None;
        }
        if let Some(client) = self.clients.remove(&id) {
            client.reader.abort();
        }
    }

    /// Closes every connection, giving their writers `grace` to finish.
    pub(super) async fn close_all(&mut self, grace: Duration) {
        let writers: Vec<JoinHandle<()>> = self
            .clients
            .drain()
            .map(|(_, client)| {
                client.reader.abort();
                client.writer
            })
            .collect();
        let _ = tokio::time::timeout(grace, async {
            for writer in writers {
                let _ = writer.await;
            }
        })
        .await;
    }
}

async fn read_frames(id: ClientId, mut reader: OwnedReadHalf, events: mpsc::Sender<ClientEvent>) {
    loop {
        let event = match read_frame(&mut reader).await {
            Ok(Some(envelope)) => ClientEvent::Frame(id, envelope),
            Ok(None) => ClientEvent::Closed(id),
            Err(error) => ClientEvent::Refused(id, error),
        };
        let last = match &event {
            ClientEvent::Closed(_) => true,
            ClientEvent::Refused(_, error) => error.is_fatal(),
            ClientEvent::Frame(..) => false,
        };
        if events.send(event).await.is_err() || last {
            return;
        }
    }
}

/// Reads one frame. `Ok(None)` means the connection ended or failed.
async fn read_frame(reader: &mut OwnedReadHalf) -> Result<Option<Envelope>, ProtocolError> {
    let mut prefix = [0u8; neno_proto::LENGTH_PREFIX_LEN];
    if reader.read_exact(&mut prefix).await.is_err() {
        return Ok(None);
    }
    let mut payload = vec![0u8; frame_len(prefix)?];
    if reader.read_exact(&mut payload).await.is_err() {
        return Ok(None);
    }
    decode_payload(&payload).map(Some)
}

async fn write_frames(mut writer: OwnedWriteHalf, mut outgoing: mpsc::Receiver<Envelope>) {
    while let Some(envelope) = outgoing.recv().await {
        let Ok(frame) = encode_frame(&envelope) else {
            continue;
        };
        if writer.write_all(&frame).await.is_err() {
            return;
        }
    }
    let _ = writer.shutdown().await;
}

fn unexpected(request_id: u64, message: &str) -> ProtocolError {
    ProtocolError::new(ErrorCode::UnexpectedMessage, request_id, message)
}

impl SessionState {
    pub(super) fn handle(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::Frame(id, envelope) => self.handle_frame(id, envelope),
            ClientEvent::Refused(id, error) => {
                self.clients.send(id, error.to_envelope());
                if error.is_fatal() {
                    self.clients.close(id);
                }
            }
            ClientEvent::Closed(id) => self.clients.close(id),
        }
    }

    fn handle_frame(&mut self, id: ClientId, envelope: Envelope) {
        let request_id = envelope.request_id;
        let (Some(stage), Some(body)) = (self.clients.stage(id), envelope.body) else {
            return;
        };
        let result = match (stage, body) {
            (Stage::Greeting, Body::Hello(_)) => {
                self.clients.set_stage(id, Stage::Ready);
                self.clients
                    .send(id, Envelope::request(request_id, Body::Hello(hello())));
                Ok(())
            }
            (Stage::Greeting, _) => Err(unexpected(request_id, "send hello first")),
            (_, Body::Hello(_)) => Err(unexpected(request_id, "hello was already exchanged")),
            (Stage::Ready, Body::Attach(attach)) => self.attach(id, request_id, attach),
            (Stage::Attached, Body::Attach(_)) => Err(unexpected(
                request_id,
                "this connection is already attached",
            )),
            (Stage::Attached, Body::Input(input)) => {
                self.queue_input(&input.data);
                Ok(())
            }
            (Stage::Attached, Body::Resize(resize)) => {
                checked_size(request_id, resize.cols, resize.rows).and_then(|size| {
                    self.resize(size)
                        .map_err(|error| internal(request_id, &error))
                })
            }
            (Stage::Attached, Body::Detach(_)) => {
                self.clients.send(
                    id,
                    Envelope::request(request_id, Body::Detached(Detached {})),
                );
                self.clients.close(id);
                Ok(())
            }
            (Stage::Attached, Body::PresentationFacts(facts)) => {
                self.present(id, request_id, &facts)
            }
            (
                _,
                Body::Input(_) | Body::Resize(_) | Body::Detach(_) | Body::PresentationFacts(_),
            ) => Err(unexpected(request_id, "attach first")),
            (_, Body::DescribeSession(_)) => {
                let info = self.describe();
                self.clients
                    .send(id, Envelope::request(request_id, Body::SessionInfo(info)));
                Ok(())
            }
            (_, Body::RenameSession(rename)) => self.rename(request_id, &rename.name).map(|info| {
                self.clients
                    .send(id, Envelope::request(request_id, Body::SessionInfo(info)));
            }),
            (_, Body::Terminate(_)) => {
                // The reply comes once the Session has Ended (see
                // `Worker::end`).
                self.terminate_requests.push((id, request_id));
                Ok(())
            }
            (_, Body::Error(error)) => {
                log(format_args!(
                    "a connection reported error {}: {}",
                    error.code, error.message
                ));
                Ok(())
            }
            (
                _,
                Body::Output(_)
                | Body::Attached(_)
                | Body::Detached(_)
                | Body::SessionEnded(_)
                | Body::ClipboardWrite(_)
                | Body::SessionInfo(_)
                | Body::SessionChanged(_),
            ) => Err(unexpected(request_id, "only a worker sends this message")),
        };
        if let Err(error) = result {
            self.clients.send(id, error.to_envelope());
        }
    }

    fn attach(
        &mut self,
        id: ClientId,
        request_id: u64,
        attach: Attach,
    ) -> Result<(), ProtocolError> {
        if attach.session_id != self.session.as_str() {
            return Err(ProtocolError::new(
                ErrorCode::NoSuchSession,
                request_id,
                format!(
                    "this worker runs Session {}, not {:?}",
                    self.session, attach.session_id
                ),
            ));
        }
        if attach.cols != 0 || attach.rows != 0 {
            let size = checked_size(request_id, attach.cols, attach.rows)?;
            self.resize(size)
                .map_err(|error| internal(request_id, &error))?;
        }
        self.clients.set_stage(id, Stage::Attached);
        self.clients.control = Some(id);
        self.clients.send(
            id,
            Envelope::request(
                request_id,
                Body::Attached(Attached {
                    session_id: self.session.as_str().to_owned(),
                    cols: self.size.cols.into(),
                    rows: self.size.rows.into(),
                    name: self.record.name.clone().unwrap_or_default(),
                }),
            ),
        );
        Ok(())
    }

    /// Presentation facts: taken only from the attacher in Control.
    fn present(
        &mut self,
        id: ClientId,
        request_id: u64,
        facts: &PresentationFacts,
    ) -> Result<(), ProtocolError> {
        if self.clients.control != Some(id) {
            return Err(ProtocolError::new(
                ErrorCode::PermissionDenied,
                request_id,
                "only the attacher in Control sets presentation facts",
            ));
        }
        let presentation = Presentation::from_facts(facts).map_err(|message| {
            ProtocolError::new(ErrorCode::InvalidArgument, request_id, message)
        })?;
        self.set_presentation(presentation)
            .map_err(|error| internal(request_id, &error))
    }
}

impl SessionState {
    /// Names the Session, or removes its name. The new name is in the
    /// Session's metadata file before anyone hears of it; then every
    /// attacher gets a `SessionChanged` event.
    fn rename(&mut self, request_id: u64, name: &str) -> Result<SessionInfo, ProtocolError> {
        let name = session_name(name).map_err(|error| {
            ProtocolError::new(ErrorCode::InvalidArgument, request_id, error.to_string())
        })?;
        if name != self.record.name {
            let mut record = self.record.clone();
            record.name = name;
            record
                .write(&self.dir)
                .map_err(|error| internal(request_id, &error))?;
            self.record = record;
            self.clients
                .broadcast(Envelope::event(Body::SessionChanged(SessionChanged {
                    name: self.record.name.clone().unwrap_or_default(),
                })));
        }
        Ok(self.describe())
    }
}

fn checked_size(request_id: u64, cols: u32, rows: u32) -> Result<Size, ProtocolError> {
    if !(1..=MAX_CELLS).contains(&cols) || !(1..=MAX_CELLS).contains(&rows) {
        return Err(ProtocolError::new(
            ErrorCode::InvalidArgument,
            request_id,
            format!("a size of {cols}x{rows} is outside 1x1 to {MAX_CELLS}x{MAX_CELLS}"),
        ));
    }
    Ok(Size {
        cols: cols as u16,
        rows: rows as u16,
    })
}

fn internal(request_id: u64, error: &std::io::Error) -> ProtocolError {
    ProtocolError::new(ErrorCode::Internal, request_id, error.to_string())
}

/// What this worker says about itself.
fn hello() -> Hello {
    Hello {
        release_id: ReleaseIdentity::current().release_id.to_owned(),
        protocol_revision: PROTOCOL_REVISION,
        capabilities: Vec::new(),
        snapshot_format: neno_vt::snapshot_format().to_owned(),
    }
}
