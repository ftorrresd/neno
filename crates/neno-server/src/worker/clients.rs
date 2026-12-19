//! The worker's connections: one reader and one writer task per connection,
//! and what each message does.
//!
//! A connection starts by exchanging `Hello`, then `Attach`es, and catches up
//! with the Session (see [`super::sync`]). Only attached connections get
//! events. Each has an [`Outbox`] whose events and replies are bounded by the
//! catch-up limit; an attacher that goes past it is re-synced, or dropped
//! with [`ErrorCode::FellBehind`], so the PTY never waits for it.
//!
//! One attached connection holds Control (see [`super::control`]): only its
//! input, resizes and presentation facts are taken, and only it gets
//! clipboard writes.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use neno_proto::{
    Attached, Body, Detached, Digest, Envelope, ErrorCode, Hello, PROTOCOL_REVISION, Pong,
    PresentationFacts, ProtocolError, RecipeLink, SessionChanged, SessionInfo, decode_payload,
    encode_frame, frame_len,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::control::{Control, client_name};
use super::outbox::{Frame, Full, Kind, Outbox};
use super::presentation::Presentation;
use super::{SessionState, Size, log};
use crate::record::session_name;
use crate::release::ReleaseIdentity;

/// The largest width or height a Session accepts.
const MAX_CELLS: u32 = 4096;

/// How long a closed connection's writer gets to deliver what is queued
/// (an error, say) before the connection is dropped.
const CLOSE_GRACE: Duration = Duration::from_secs(10);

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
    /// Gets events and may send input.
    Attached,
}

struct Client {
    outbox: Arc<Outbox>,
    reader: JoinHandle<()>,
    writer: JoinHandle<()>,
    stage: Stage,
    /// The snapshot format the peer named in its `Hello`.
    snapshot_format: String,
    /// The peer asked for plain terminal output instead of snapshots.
    plain_output: bool,
    /// The capabilities the peer named in its `Hello`.
    capabilities: Vec<String>,
}

/// Every open connection.
pub(super) struct Clients {
    next_id: ClientId,
    clients: HashMap<ClientId, Client>,
    /// The most bytes of events and replies queued for one connection.
    limit: usize,
    /// Who holds Control, and the fences on input.
    pub(super) control: Control,
}

/// Encodes an envelope once, for every connection it goes to.
pub(super) fn encode(envelope: &Envelope) -> Option<Frame> {
    match encode_frame(envelope) {
        Ok(frame) => Some(frame.into()),
        Err(error) => {
            log(format_args!("cannot encode a message: {error}"));
            None
        }
    }
}

impl Clients {
    pub(super) fn new(limit: usize) -> Clients {
        Clients {
            next_id: 0,
            clients: HashMap::new(),
            limit,
            control: Control::new(),
        }
    }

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
        let outbox = Outbox::new();
        self.clients.insert(
            id,
            Client {
                reader: tokio::spawn(read_frames(id, read_half, events.clone())),
                writer: tokio::spawn(write_frames(write_half, outbox.clone())),
                outbox,
                stage: Stage::Greeting,
                snapshot_format: String::new(),
                plain_output: false,
                capabilities: Vec::new(),
            },
        );
    }

    /// Queues an event for every attached connection, and returns those that
    /// fell too far behind to take it.
    pub(super) fn broadcast(&mut self, frame: &Frame) -> Vec<ClientId> {
        let limit = self.limit;
        self.clients
            .iter()
            .filter(|(_, client)| client.stage == Stage::Attached)
            .filter_map(|(&id, client)| {
                client
                    .outbox
                    .push(Kind::Event, frame.clone(), limit)
                    .err()
                    .map(|Full| id)
            })
            .collect()
    }

    /// Sends a message that is not part of the Session's event order (such
    /// as `SessionChanged` or `SessionEnded`) to every attached connection
    /// but those in `except`. A re-sync keeps it.
    pub(super) fn broadcast_except(&mut self, envelope: Envelope, except: &[ClientId]) {
        let Some(frame) = encode(&envelope) else {
            return;
        };
        for (id, client) in &self.clients {
            if client.stage == Stage::Attached && !except.contains(id) {
                // Rare and small, so it never counts as falling behind.
                let _ = client.outbox.push(Kind::Reply, frame.clone(), usize::MAX);
            }
        }
    }

    /// The attached connection in Control and its name, if it named
    /// `capability` in its `Hello`.
    pub(super) fn control_with(&self, capability: &str) -> Option<(ClientId, String)> {
        let id = self.control.holder()?;
        let client = self.clients.get(&id)?;
        (client.stage == Stage::Attached && client.capabilities.iter().any(|c| c == capability))
            .then(|| (id, self.control.changed_for(id).holder))
    }

    /// Sends to the attached connection in Control, if there is one.
    pub(super) fn send_to_control(&mut self, envelope: Envelope) {
        if let Some(id) = self.control.holder() {
            self.send(id, envelope);
        }
    }

    /// Tells every attached connection but `except` who holds Control now,
    /// each from its own point of view. A re-sync keeps it.
    pub(super) fn tell_control(&mut self, except: Option<ClientId>) {
        for (&id, client) in &self.clients {
            if client.stage != Stage::Attached || Some(id) == except {
                continue;
            }
            let changed = self.control.changed_for(id);
            if let Some(frame) = encode(&Envelope::event(Body::ControlChanged(changed))) {
                // Rare and small, so it never counts as falling behind.
                let _ = client.outbox.push(Kind::Reply, frame, usize::MAX);
            }
        }
    }

    /// Queues a reply. A connection that doesn't read its replies is
    /// dropped.
    pub(super) fn send(&mut self, id: ClientId, envelope: Envelope) {
        let (Some(client), Some(frame)) = (self.clients.get(&id), encode(&envelope)) else {
            return;
        };
        if client.outbox.push(Kind::Reply, frame, self.limit).is_err() {
            self.fell_behind(id);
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

    /// Queues a catch-up for a connection.
    pub(super) fn sync(&mut self, id: ClientId, frames: Vec<Frame>) {
        if let Some(client) = self.clients.get(&id) {
            client.outbox.push_sync(frames);
        }
    }

    /// Whether a connection's last catch-up is still being written.
    pub(super) fn has_pending_sync(&self, id: ClientId) -> bool {
        self.clients
            .get(&id)
            .is_some_and(|client| client.outbox.has_pending_sync())
    }

    /// Replaces a connection's queued events with a fresh catch-up.
    pub(super) fn resync(&mut self, id: ClientId, frames: Vec<Frame>) {
        if let Some(client) = self.clients.get(&id) {
            client.outbox.resync(frames);
        }
    }

    /// Drops a connection that can't keep up, telling it why.
    pub(super) fn fell_behind(&mut self, id: ClientId) {
        log(format_args!(
            "dropped a connection that fell too far behind"
        ));
        let error = Envelope::error(
            0,
            ErrorCode::FellBehind,
            "fell too far behind the Session's output; attach again to catch up",
        );
        let Some(frame) = encode(&error) else {
            return self.close(id);
        };
        if let Some(client) = self.clients.remove(&id) {
            client.reader.abort();
            client.outbox.fail(frame);
            watch_closing(client.writer);
        }
        if self.control.leave(id) {
            self.tell_control(None);
        }
    }

    fn stage(&self, id: ClientId) -> Option<Stage> {
        self.clients.get(&id).map(|client| client.stage)
    }

    fn set_stage(&mut self, id: ClientId, stage: Stage) {
        if let Some(client) = self.clients.get_mut(&id) {
            client.stage = stage;
        }
    }

    /// How a connection wants to catch up: plain terminal output, or
    /// snapshots in the format it named.
    pub(super) fn sync_preference(&self, id: ClientId) -> Option<(bool, &str)> {
        self.clients
            .get(&id)
            .map(|client| (client.plain_output, client.snapshot_format.as_str()))
    }

    /// Closes a connection once its queued messages are written.
    pub(super) fn close(&mut self, id: ClientId) {
        if let Some(client) = self.clients.remove(&id) {
            client.reader.abort();
            client.outbox.close();
            watch_closing(client.writer);
        }
        if self.control.leave(id) {
            self.tell_control(None);
        }
    }

    /// Closes every connection, giving their writers `grace` to finish.
    pub(super) async fn close_all(&mut self, grace: Duration) {
        let writers: Vec<JoinHandle<()>> = self
            .clients
            .drain()
            .map(|(_, client)| {
                client.reader.abort();
                client.outbox.close();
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

/// Gives a closed connection's writer [`CLOSE_GRACE`] to finish, then drops
/// the connection: a peer that never reads can't keep it open.
fn watch_closing(mut writer: JoinHandle<()>) {
    tokio::spawn(async move {
        if tokio::time::timeout(CLOSE_GRACE, &mut writer)
            .await
            .is_err()
        {
            writer.abort();
        }
    });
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

async fn write_frames(mut writer: OwnedWriteHalf, outbox: Arc<Outbox>) {
    while let Some(frame) = outbox.next().await {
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
            (Stage::Greeting, Body::Hello(peer)) => {
                if let Some(client) = self.clients.clients.get_mut(&id) {
                    client.snapshot_format = peer.snapshot_format;
                    client.capabilities = peer.capabilities;
                }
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
            (Stage::Attached, Body::Input(input)) => self.input(id, request_id, &input),
            (Stage::Attached, Body::Resize(resize)) => self.resize_request(id, request_id, &resize),
            (Stage::Attached, Body::TakeControl(take)) => self.take_control(id, request_id, &take),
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
            (Stage::Attached, Body::RunCommands(run)) => self.run_commands(id, request_id, run),
            (
                _,
                Body::Input(_)
                | Body::Resize(_)
                | Body::Detach(_)
                | Body::PresentationFacts(_)
                | Body::TakeControl(_)
                | Body::RunCommands(_),
            ) => Err(unexpected(request_id, "attach first")),
            (_, Body::GetDigest(_)) => self
                .terminal
                .semantic_digest()
                .map(|digest| {
                    let reply = Digest {
                        generation: self.generation,
                        sequence: self.sequence,
                        digest: digest.as_bytes().to_vec(),
                    };
                    self.clients
                        .send(id, Envelope::request(request_id, Body::Digest(reply)));
                })
                .map_err(|error| internal(request_id, &error)),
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
            (_, Body::SendToClient(send)) => self.send_to_client(id, request_id, &send),
            (_, Body::Ping(_)) => {
                self.clients
                    .send(id, Envelope::request(request_id, Body::Pong(Pong {})));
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
                | Body::Resized(_)
                | Body::SnapshotBegin(_)
                | Body::SnapshotChunk(_)
                | Body::SnapshotEnd(_)
                | Body::Digest(_)
                | Body::SessionInfo(_)
                | Body::SessionChanged(_)
                | Body::ControlChanged(_)
                | Body::Pong(_)
                | Body::Alert(_)
                | Body::CommandsRunning(_)
                | Body::WorkingDirectory(_)
                | Body::SentToClient(_)
                | Body::DownloadRequest(_),
            ) => Err(unexpected(request_id, "only a worker sends this message")),
            (
                _,
                Body::ListSessions(_)
                | Body::CreateSession(_)
                | Body::GetStorage(_)
                | Body::SessionList(_)
                | Body::SessionCreated(_)
                | Body::Storage(_)
                | Body::RemoveUnusedReleases(_)
                | Body::ReleasesRemoved(_)
                | Body::Diagnose(_)
                | Body::Diagnosis(_)
                | Body::MoveSession(_)
                | Body::SessionMoved(_)
                | Body::OpenRecipeSession(_)
                | Body::RecipeSessionOpened(_),
            ) => Err(unexpected(
                request_id,
                "a worker serves one Session; ask a bridge about Sessions",
            )),
            (
                _,
                Body::PutFile(_)
                | Body::PutReady(_)
                | Body::FileData(_)
                | Body::FileAck(_)
                | Body::PutEnd(_)
                | Body::PutDone(_)
                | Body::GetFile(_)
                | Body::GetReady(_)
                | Body::GetEnd(_)
                | Body::CancelTransfer(_)
                | Body::TransferCancelled(_),
            ) => Err(unexpected(
                request_id,
                "files go through `neno-server transfer`, not a Session's worker",
            )),
            (
                _,
                Body::MuxHello(_)
                | Body::MuxOpen(_)
                | Body::MuxData(_)
                | Body::MuxEof(_)
                | Body::MuxClose(_)
                | Body::MuxExit(_),
            ) => Err(unexpected(
                request_id,
                "mux messages go to `neno-server mux`, not a Session's worker",
            )),
        };
        if let Err(error) = result {
            self.clients.send(id, error.to_envelope());
        }
    }

    fn attach(
        &mut self,
        id: ClientId,
        request_id: u64,
        attach: neno_proto::Attach,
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
        let name = client_name(&attach.client_name, request_id)?;
        let takes_control = self
            .clients
            .control
            .attach_takes_control(attach.client_id, attach.resume);
        let size = requested_size(request_id, attach.cols, attach.rows)?;
        // A read-only attacher leaves the size to the holder.
        if let Some(size) = size.filter(|_| takes_control) {
            self.resize(size)
                .map_err(|error| internal(request_id, &error))?;
        }
        if let Some(client) = self.clients.clients.get_mut(&id) {
            client.plain_output = attach.plain_output;
        }
        // The ordering boundary: the catch-up covers every event so far, and
        // the connection gets every later one.
        let catch_up = self
            .catch_up(id, Some((attach.generation, attach.sequence)))
            .map_err(|error| internal(request_id, &error))?;
        // The latest attach takes Control, unless it resumes after a dropped
        // link while another Client holds it.
        let control_token = self
            .clients
            .control
            .attach(id, name, attach.client_id, takes_control);
        let holder = self.clients.control.changed_for(id).holder;
        let attached = Attached {
            session_id: self.session.as_str().to_owned(),
            cols: self.size.cols.into(),
            rows: self.size.rows.into(),
            generation: self.generation,
            sequence: catch_up.sequence,
            sync: catch_up.method as i32,
            name: self.record.name.clone().unwrap_or_default(),
            control_token,
            holder: if control_token == 0 {
                holder
            } else {
                String::new()
            },
            recipe: self.record.recipe.as_ref().map(|recipe| RecipeLink {
                recipe: recipe.name.clone(),
                tab: recipe.tab.clone(),
            }),
        };
        let Some(reply) = encode(&Envelope::request(request_id, Body::Attached(attached))) else {
            self.clients.control.leave(id);
            self.clients.tell_control(None);
            return Err(ProtocolError::new(
                ErrorCode::Internal,
                request_id,
                "encoding",
            ));
        };
        self.clients.set_stage(id, Stage::Attached);
        self.clients
            .sync(id, std::iter::once(reply).chain(catch_up.frames).collect());
        self.deliver_alerts(id);
        self.tell_working_directory(id);
        self.record.attached_at = Some(crate::record::now());
        self.save_record();
        if control_token != 0 {
            self.clients.tell_control(Some(id));
        }
        Ok(())
    }

    /// Presentation facts: taken only from the attacher in Control.
    fn present(
        &mut self,
        id: ClientId,
        request_id: u64,
        facts: &PresentationFacts,
    ) -> Result<(), ProtocolError> {
        if self.clients.control.holder() != Some(id) {
            return Err(ProtocolError::new(
                ErrorCode::NotInControl,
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
            self.clients.broadcast_except(
                Envelope::event(Body::SessionChanged(SessionChanged {
                    name: self.record.name.clone().unwrap_or_default(),
                })),
                &[],
            );
        }
        Ok(self.describe())
    }
}

pub(super) fn checked_size(request_id: u64, cols: u32, rows: u32) -> Result<Size, ProtocolError> {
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

/// The size an attach or a take-back request asks for: 0 × 0 keeps the
/// Session's.
pub(super) fn requested_size(
    request_id: u64,
    cols: u32,
    rows: u32,
) -> Result<Option<Size>, ProtocolError> {
    if cols == 0 && rows == 0 {
        return Ok(None);
    }
    checked_size(request_id, cols, rows).map(Some)
}

pub(super) fn internal(request_id: u64, error: &dyn std::fmt::Display) -> ProtocolError {
    ProtocolError::new(ErrorCode::Internal, request_id, error.to_string())
}

/// What this worker says about itself.
fn hello() -> Hello {
    Hello {
        release_id: ReleaseIdentity::current().release_id.to_owned(),
        protocol_revision: PROTOCOL_REVISION,
        capabilities: Vec::new(),
        snapshot_format: neno_vt::snapshot_format().to_owned(),
        build_sha256: crate::release::build_sha256().to_owned(),
    }
}
