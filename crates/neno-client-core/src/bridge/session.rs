//! One attached Session: its terminal channel, its replica, and Control.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use neno_proto::control::Control;
use neno_proto::{
    Body, ClipboardWrite, Detach, Envelope, ErrorCode, GetDigest, PresentationFacts, RenameSession,
    SyncMethod, TakeControl,
};
use neno_vt::Terminal;
use tokio::sync::mpsc;

use super::link::{self, ActivityHandler, Incoming, Link, Sender};
use super::{BridgeError, BridgeOptions, ClientIdentity, body_name, client_hello};
use crate::replica::Replica;

/// The most messages queued towards the worker. Input beyond that is
/// refused ([`InputError::Congested`]) rather than delayed.
const OUTGOING_LIMIT: usize = 1024;

/// How to attach.
#[derive(Clone, Default)]
pub struct AttachOptions {
    /// The Client's size in cells, which the Session takes while this
    /// Client holds Control. 0 × 0 keeps the Session's size.
    pub cols: u16,
    /// See `cols`.
    pub rows: u16,
    /// The Client's presentation facts (its Theme's colours, light or dark,
    /// and its cell size), which programs in the Session see when they ask.
    /// Sent whenever this Client gains Control.
    pub presentation: Option<PresentationFacts>,
    /// Called from a background task whenever something arrives for the
    /// Session: a GUI wakes its event loop here and then takes the events
    /// with [`AttachedSession::try_next_event`].
    pub on_activity: Option<ActivityHandler>,
}

impl fmt::Debug for AttachOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AttachOptions")
            .field("cols", &self.cols)
            .field("rows", &self.rows)
            .field("presentation", &self.presentation.is_some())
            .field("on_activity", &self.on_activity.is_some())
            .finish()
    }
}

/// Something that happened to an attached Session. Screen changes are
/// already applied to the replica when the event comes out.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SessionEvent {
    /// Output from the Session's programs went into the replica.
    Output,
    /// The Session's size changed; the replica has the new size.
    Resized {
        /// Width in cells.
        cols: u16,
        /// Height in cells.
        rows: u16,
    },
    /// The replica caught up with the Session: after attaching, or after a
    /// re-sync when this Client fell behind.
    CaughtUp {
        /// How: replayed events, a snapshot, or plain terminal output.
        method: SyncMethod,
    },
    /// Control of the Session moved.
    Control {
        /// Whether this Client holds it: what it types is taken.
        in_control: bool,
        /// The name of the computer that holds Control (this Client's own
        /// name while it does).
        holder: String,
    },
    /// The Session's name changed (by any Client).
    Renamed {
        /// The new name; `None` if it has none now.
        name: Option<String>,
    },
    /// A program in the Session wrote to the clipboard (only the Client in
    /// Control hears of it).
    Clipboard(ClipboardWrite),
    /// The worker's digest of its terminal, compared with the replica's
    /// ([`AttachedSession::request_digest`]).
    Digest {
        /// The generation it describes.
        generation: u64,
        /// The last event it covers.
        sequence: u64,
        /// Whether the replica agrees; `None` if the replica isn't at that
        /// point.
        agrees: Option<bool>,
    },
    /// The worker refused something this Client sent, such as input while
    /// read-only.
    Refused(neno_proto::Error),
    /// The Session Ended: its shell exited or it was terminated. Nothing
    /// follows.
    Ended {
        /// The shell's exit status, if it exited normally.
        exit_code: Option<i32>,
        /// The signal that killed it, if one did.
        signal: Option<i32>,
        /// Whether it was terminated on purpose.
        terminated: bool,
    },
    /// Detached on request. Nothing follows until [`super::Bridge::reattach`].
    Detached,
    /// The terminal channel closed while the Session goes on: the link
    /// dropped, or this Client fell too far behind. Nothing follows until
    /// [`super::Bridge::reattach`], which catches up.
    Closed {
        /// What is known about why.
        reason: String,
    },
}

/// Why input (or a resize, or a request) wasn't sent.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InputError {
    /// The Session isn't attached (any more).
    #[error("the Session is not attached")]
    NotAttached,
    /// Another Client holds Control; this one is read-only.
    #[error("read-only: Control is with {holder:?}")]
    ReadOnly {
        /// The name of the computer that holds Control.
        holder: String,
    },
    /// Too much is waiting to go out; the link is too slow or stalled.
    #[error("too much input is waiting to be sent")]
    Congested,
}

/// A Session shown by this Client. See [`super::Bridge::attach`].
///
/// Read events with [`AttachedSession::next_event`] (async) or
/// [`AttachedSession::try_next_event`] (a GUI's event loop, after
/// `on_activity`); reading them is what applies the Session's output to the
/// replica. Render from [`AttachedSession::terminal_mut`].
pub struct AttachedSession {
    session_id: String,
    client: ClientIdentity,
    replica: Replica,
    control: Control,
    name: Option<String>,
    size: Option<(u16, u16)>,
    /// The Client's own size, which the Session takes while it holds
    /// Control.
    wanted: (u16, u16),
    presentation: Option<PresentationFacts>,
    on_activity: Option<ActivityHandler>,
    stream: Option<Stream>,
    events: VecDeque<SessionEvent>,
    next_request: u64,
    /// Set while a `TakeControl` awaits its reply.
    take_control: Option<u64>,
    /// Set once `Detach` was sent.
    detaching: bool,
    /// How the snapshot being received catches up.
    pending_method: Option<SyncMethod>,
}

/// An open terminal channel.
struct Stream {
    receiver: link::Receiver,
    outgoing: mpsc::Sender<Envelope>,
}

impl fmt::Debug for AttachedSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AttachedSession")
            .field("session_id", &self.session_id)
            .field("attached", &self.is_attached())
            .field("in_control", &self.control.in_control())
            .field("position", &self.replica.position())
            .finish_non_exhaustive()
    }
}

impl AttachedSession {
    pub(super) fn new(
        session_id: &str,
        options: AttachOptions,
        bridge: &BridgeOptions,
    ) -> AttachedSession {
        AttachedSession {
            session_id: session_id.to_owned(),
            control: Control::new(bridge.client.id()),
            client: bridge.client.clone(),
            replica: Replica::new(),
            name: None,
            size: None,
            wanted: (options.cols, options.rows),
            presentation: options.presentation,
            on_activity: options.on_activity,
            stream: None,
            events: VecDeque::new(),
            next_request: 1,
            take_control: None,
            detaching: false,
            pending_method: None,
        }
    }

    pub(super) fn on_activity(&self) -> Option<ActivityHandler> {
        self.on_activity.clone()
    }

    /// The Session's ID.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// The Session's name, if it has one.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The Session's size in cells, as the replica has it.
    pub fn size(&self) -> Option<(u16, u16)> {
        self.size
    }

    /// Whether the terminal channel is open.
    pub fn is_attached(&self) -> bool {
        self.stream.is_some()
    }

    /// Whether this Client holds Control: what it types is taken.
    pub fn in_control(&self) -> bool {
        self.stream.is_some() && self.control.in_control()
    }

    /// While read-only: the name of the computer that holds Control.
    pub fn holder(&self) -> &str {
        self.control.holder()
    }

    /// The Session's generation as of the last attach: it grows when the
    /// Session is Recovered.
    pub fn generation(&self) -> u64 {
        self.control.generation()
    }

    /// The replica of the Session's terminal.
    pub fn replica(&self) -> &Replica {
        &self.replica
    }

    /// The replica's terminal, once it has caught up.
    pub fn terminal(&self) -> Option<&Terminal> {
        self.replica.terminal()
    }

    /// The replica's terminal, for rendering (a render state's update takes
    /// it mutably). Writing to it would make it disagree with the Session.
    pub fn terminal_mut(&mut self) -> Option<&mut Terminal> {
        self.replica.terminal_mut()
    }

    /// Sends bytes to the Session, as typed. Only while this Client holds
    /// Control; input is never queued for later or sent twice.
    pub fn input(&mut self, data: impl Into<Vec<u8>>) -> Result<(), InputError> {
        if self.stream.is_none() {
            return Err(InputError::NotAttached);
        }
        if !self.control.in_control() {
            return Err(InputError::ReadOnly {
                holder: self.control.holder().to_owned(),
            });
        }
        let mut input = self.control.input(data.into());
        input.input_id = self.client.next_input_id();
        self.send(Envelope::event(Body::Input(input)))
    }

    /// The Client's new size. The Session takes it now if this Client holds
    /// Control, else whenever it gains Control.
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<(), InputError> {
        self.wanted = (cols, rows);
        if !self.in_control() || cols == 0 || rows == 0 {
            return Ok(());
        }
        let resize = self.control.resize(cols.into(), rows.into());
        self.send(Envelope::event(Body::Resize(resize)))
    }

    /// The Client's new presentation facts (a new Theme, font size or
    /// scale). Programs in the Session see them from now on if this Client
    /// holds Control, else once it gains Control.
    pub fn set_presentation(&mut self, facts: PresentationFacts) -> Result<(), InputError> {
        self.presentation = Some(facts);
        if !self.in_control() {
            return Ok(());
        }
        self.send_presentation()
    }

    /// Takes Control back from another Client, at this Client's size. A
    /// [`SessionEvent::Control`] says when it has.
    pub fn take_control(&mut self) -> Result<(), InputError> {
        let (cols, rows) = self.wanted;
        let request_id = self.request_id();
        self.take_control = Some(request_id);
        self.send(Envelope::request(
            request_id,
            Body::TakeControl(TakeControl {
                cols: cols.into(),
                rows: rows.into(),
            }),
        ))
    }

    /// Names the Session, or removes its name (`""`). A
    /// [`SessionEvent::Renamed`] follows, as for every attached Client.
    pub fn rename(&mut self, name: &str) -> Result<(), InputError> {
        let request_id = self.request_id();
        self.send(Envelope::request(
            request_id,
            Body::RenameSession(RenameSession {
                name: name.to_owned(),
                ..RenameSession::default()
            }),
        ))
    }

    /// Asks the worker for a digest of its terminal; a
    /// [`SessionEvent::Digest`] says whether the replica agrees.
    pub fn request_digest(&mut self) -> Result<(), InputError> {
        let request_id = self.request_id();
        self.send(Envelope::request(request_id, Body::GetDigest(GetDigest {})))
    }

    /// Detaches: the Session keeps running, and its channel closes. Waits
    /// up to `timeout` for the worker to confirm. Events still on their way
    /// are dropped.
    pub async fn detach(&mut self, timeout: Duration) -> Result<(), BridgeError> {
        if self.stream.is_none() {
            return Ok(());
        }
        let request_id = self.request_id();
        self.detaching = true;
        self.send(Envelope::request(request_id, Body::Detach(Detach {})))
            .map_err(|error| BridgeError::Closed {
                reason: error.to_string(),
            })?;
        let finished = tokio::time::timeout(timeout, async {
            while let Some(event) = self.next_event().await {
                if matches!(
                    event,
                    SessionEvent::Detached
                        | SessionEvent::Ended { .. }
                        | SessionEvent::Closed { .. }
                ) {
                    break;
                }
            }
        })
        .await;
        self.events.clear();
        self.finish();
        finished.map_err(|_| BridgeError::Timeout {
            what: "Detach",
            after: timeout,
        })
    }

    /// The next event, waiting for it. `None` once the Session is not
    /// attached and every event has been taken.
    pub async fn next_event(&mut self) -> Option<SessionEvent> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }
            let incoming = self.stream.as_mut()?.receiver.recv().await;
            self.process(incoming);
        }
    }

    /// The next event if one has arrived, without waiting.
    pub fn try_next_event(&mut self) -> Option<SessionEvent> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }
            let incoming = self.stream.as_mut()?.receiver.try_recv()?;
            self.process(incoming);
        }
    }

    /// Opens the Session over `link`: `Hello`, `Attach`, and the catch-up,
    /// within `timeout`.
    pub(super) async fn attach_over(
        &mut self,
        link: Link,
        timeout: Duration,
    ) -> Result<(), BridgeError> {
        self.finish();
        self.events.clear();
        self.detaching = false;
        let Link { sender, receiver } = link;
        let (outgoing, rx) = mpsc::channel(OUTGOING_LIMIT);
        tokio::spawn(write_frames(sender, rx));
        self.stream = Some(Stream { receiver, outgoing });
        let result = tokio::time::timeout(timeout, self.handshake()).await;
        let result = result.unwrap_or(Err(BridgeError::Timeout {
            what: "the attach",
            after: timeout,
        }));
        if result.is_err() {
            self.finish();
            self.events.clear();
        }
        result
    }

    async fn handshake(&mut self) -> Result<(), BridgeError> {
        let hello = self.request_id();
        self.send_or_closed(Envelope::request(hello, Body::Hello(client_hello())))?;
        match self.reply(hello).await? {
            Body::Hello(_) => {}
            other => return Err(protocol("Hello", &other)),
        }
        let (cols, rows) = self.wanted;
        let mut attach = self
            .replica
            .attach(&self.session_id, cols.into(), rows.into());
        attach.client_name = self.client.name().to_owned();
        let request_id = self.request_id();
        self.send_or_closed(Envelope::request(request_id, Body::Attach(attach)))?;
        let attached = match self.reply(request_id).await? {
            Body::Attached(attached) => attached,
            other => return Err(protocol("Attached", &other)),
        };
        self.process_frame(request_id, Body::Attached(attached));
        // The catch-up follows at once; the replica shows the Session when
        // it has arrived.
        while !self.replica.is_caught_up() {
            let incoming = match self.stream.as_mut() {
                Some(stream) => stream.receiver.recv().await,
                None => break,
            };
            self.process(incoming);
        }
        if self.replica.is_caught_up() {
            return Ok(());
        }
        // The channel closed during the catch-up.
        match self.events.iter().rev().find_map(|event| match event {
            SessionEvent::Closed { reason } => Some(reason.clone()),
            SessionEvent::Ended { .. } => Some("the Session Ended".to_owned()),
            _ => None,
        }) {
            Some(reason) => Err(BridgeError::Closed { reason }),
            None => Err(BridgeError::Closed {
                reason: "the channel closed during the catch-up".to_owned(),
            }),
        }
    }

    /// Waits for the reply to `request_id` during the handshake.
    async fn reply(&mut self, request_id: u64) -> Result<Body, BridgeError> {
        loop {
            let Some(stream) = self.stream.as_mut() else {
                return Err(BridgeError::Closed {
                    reason: "the channel closed".to_owned(),
                });
            };
            match stream.receiver.recv().await {
                Incoming::Frame(envelope) if envelope.request_id == request_id => {
                    return match envelope.body {
                        Some(Body::Error(error)) => Err(BridgeError::Refused(error)),
                        Some(body) => Ok(body),
                        None => Err(BridgeError::Protocol("an empty reply".into())),
                    };
                }
                Incoming::Frame(_) => {}
                Incoming::Ended(ending) => {
                    self.stream = None;
                    return Err(ending.error());
                }
            }
        }
    }

    fn process(&mut self, incoming: Incoming) {
        match incoming {
            Incoming::Frame(envelope) => {
                if let Some(body) = envelope.body {
                    self.process_frame(envelope.request_id, body);
                }
            }
            Incoming::Ended(ending) => {
                let event = if self.detaching {
                    SessionEvent::Detached
                } else {
                    SessionEvent::Closed {
                        reason: ending.to_string(),
                    }
                };
                self.finish();
                self.events.push_back(event);
            }
        }
    }

    fn process_frame(&mut self, request_id: u64, body: Body) {
        let screen = match &body {
            Body::Attached(_)
            | Body::SnapshotBegin(_)
            | Body::SnapshotChunk(_)
            | Body::SnapshotEnd(_)
            | Body::Output(_)
            | Body::Resized(_) => Some(self.replica.apply(&body)),
            _ => None,
        };
        if let Some(Err(error)) = screen {
            // The replica can't follow; attaching again catches it up.
            self.finish();
            self.events.push_back(SessionEvent::Closed {
                reason: format!("the replica lost track of the Session: {error}"),
            });
            return;
        }
        let event = match body {
            Body::Attached(attached) => {
                let replayed = attached.sync() == SyncMethod::Replay;
                self.control.attached(&attached);
                self.size = Some((clamp(attached.cols), clamp(attached.rows)));
                self.name = Some(attached.name).filter(|name| !name.is_empty());
                let _ = self.send_presentation();
                self.events.push_back(SessionEvent::Control {
                    in_control: true,
                    holder: self.client.name().to_owned(),
                });
                replayed.then_some(SessionEvent::CaughtUp {
                    method: SyncMethod::Replay,
                })
            }
            Body::SnapshotBegin(begin) => {
                self.size = Some((clamp(begin.cols), clamp(begin.rows)));
                self.pending_method = Some(begin.method());
                None
            }
            Body::SnapshotChunk(_) => None,
            Body::SnapshotEnd(_) => Some(SessionEvent::CaughtUp {
                method: self.pending_method.take().unwrap_or(SyncMethod::Snapshot),
            }),
            Body::Output(_) => Some(SessionEvent::Output),
            Body::Resized(resized) => {
                let size = (clamp(resized.cols), clamp(resized.rows));
                self.size = Some(size);
                Some(SessionEvent::Resized {
                    cols: size.0,
                    rows: size.1,
                })
            }
            Body::ControlChanged(changed) => {
                self.control.changed(&changed);
                let answered = self.take_control == Some(request_id) && request_id != 0;
                if answered {
                    self.take_control = None;
                }
                if changed.in_control {
                    let _ = self.send_presentation();
                    // Control passed on to us: the Session should take our
                    // size (a take-back carried it already).
                    if !answered && self.wanted.0 != 0 && self.wanted.1 != 0 {
                        let resize = self
                            .control
                            .resize(self.wanted.0.into(), self.wanted.1.into());
                        let _ = self.send(Envelope::event(Body::Resize(resize)));
                    }
                }
                Some(SessionEvent::Control {
                    in_control: changed.in_control,
                    holder: changed.holder,
                })
            }
            Body::SessionChanged(changed) => {
                self.name = Some(changed.name).filter(|name| !name.is_empty());
                Some(SessionEvent::Renamed {
                    name: self.name.clone(),
                })
            }
            Body::ClipboardWrite(write) => Some(SessionEvent::Clipboard(write)),
            Body::Digest(digest) => Some(SessionEvent::Digest {
                generation: digest.generation,
                sequence: digest.sequence,
                agrees: self.replica.agrees_with(&digest),
            }),
            Body::SessionEnded(ended) => {
                self.finish();
                Some(SessionEvent::Ended {
                    exit_code: ended.exit_code,
                    signal: ended.signal,
                    terminated: ended.terminated,
                })
            }
            Body::Detached(_) => {
                self.finish();
                Some(SessionEvent::Detached)
            }
            Body::Error(error) if error.code() == ErrorCode::FellBehind => {
                self.finish();
                Some(SessionEvent::Closed {
                    reason: error.message,
                })
            }
            Body::Error(error) => {
                if self.take_control == Some(request_id) {
                    self.take_control = None;
                }
                Some(SessionEvent::Refused(error))
            }
            // Replies that need no event (a rename's SessionInfo), and
            // messages this Client doesn't use.
            _ => None,
        };
        if let Some(event) = event {
            self.events.push_back(event);
        }
    }

    fn send_presentation(&mut self) -> Result<(), InputError> {
        match self.presentation.clone() {
            Some(facts) => self.send(Envelope::event(Body::PresentationFacts(facts))),
            None => Ok(()),
        }
    }

    fn request_id(&mut self) -> u64 {
        let id = self.next_request;
        self.next_request += 1;
        id
    }

    fn send(&self, envelope: Envelope) -> Result<(), InputError> {
        let stream = self.stream.as_ref().ok_or(InputError::NotAttached)?;
        stream
            .outgoing
            .try_send(envelope)
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => InputError::Congested,
                mpsc::error::TrySendError::Closed(_) => InputError::NotAttached,
            })
    }

    fn send_or_closed(&self, envelope: Envelope) -> Result<(), BridgeError> {
        self.send(envelope).map_err(|error| BridgeError::Closed {
            reason: error.to_string(),
        })
    }

    /// The channel is done with: closing it ends the bridge process.
    fn finish(&mut self) {
        self.stream = None;
        self.control.detached();
        self.take_control = None;
    }
}

fn clamp(cells: u32) -> u16 {
    u16::try_from(cells).unwrap_or(u16::MAX)
}

fn protocol(expected: &str, got: &Body) -> BridgeError {
    BridgeError::Protocol(format!("expected {expected}, got {}", body_name(got)))
}

/// Writes queued frames to the channel; closes it when the session lets go.
async fn write_frames(mut sender: Sender, mut outgoing: mpsc::Receiver<Envelope>) {
    while let Some(envelope) = outgoing.recv().await {
        if sender.send(&envelope).await.is_err() {
            return;
        }
    }
    sender.close().await;
}
