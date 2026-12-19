//! One attached Session: its terminal channel, its replica, and Control.
//!
//! Attaching is a short exchange on a fresh channel (`Hello`, then
//! `Attach`, then the catch-up), driven by the frames as they arrive. An
//! attach the caller waits for ([`super::Bridge::attach`]) returns its
//! failure; a Session attached through a [`crate::connection::Connection`]
//! also attaches again by itself whenever its channel drops, over whatever
//! link the Connection has then (see [`crate::connection::Relink`]).

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use neno_proto::control::Control;
use neno_proto::environment::EnvVar;
use neno_proto::{
    Body, ClipboardWrite, Detach, Envelope, ErrorCode, GetDigest, PresentationFacts, RecipeLink,
    RenameSession, SyncMethod, TakeControl,
};
use neno_vt::Terminal;
use tokio::sync::mpsc;

use super::link::{self, ActivityHandler, Incoming, Link, Sender};
use super::{BridgeError, BridgeOptions, ClientIdentity, body_name, client_hello};
use crate::connection::{Found, Relink};
use crate::replica::Replica;

/// How often in a row a Session attaching again by itself may be refused
/// because another Release runs it before it closes: one refusal routes it
/// to that Release; more mean this Client can't attach it there.
const OTHER_RELEASE_TRIES: u32 = 3;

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
    /// The Session asks for the user's attention: one of the commands it
    /// was created with failed, say. Every attached Client hears of it;
    /// one raised while nothing was attached comes after the next attach
    /// catches up.
    Alert(neno_proto::Alert),
    /// The worker took the commands of [`AttachedSession::run_commands`]:
    /// it types them at the shell's next prompt that is ready for input. A
    /// refusal comes as [`SessionEvent::Refused`] instead
    /// ([`ErrorCode::NotInControl`], [`ErrorCode::NoRecipe`],
    /// [`ErrorCode::RunInProgress`]).
    CommandsRunning,
    /// The Session's shell reported another working directory
    /// ([`AttachedSession::cwd`]).
    WorkingDirectory,
    /// A program in the Session (`neno get`) asks this Client to download
    /// these files from the Host. Only the Client in Control hears of it.
    DownloadRequested {
        /// The files' absolute paths on the Host.
        paths: Vec<std::path::PathBuf>,
    },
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
    /// The terminal channel dropped (the link went down, or this Client
    /// fell too far behind) and the Session is being attached again by
    /// itself, as soon as its Connection is up. Input is refused meanwhile;
    /// a [`SessionEvent::Control`] and a [`SessionEvent::CaughtUp`] say when
    /// it is back. Only for Sessions attached through a
    /// [`crate::connection::Connection`].
    Reconnecting {
        /// What is known about why.
        reason: String,
    },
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
    /// The Session's channel dropped and it is being attached again by
    /// itself (see [`SessionEvent::Reconnecting`]). Nothing typed meanwhile
    /// is sent, now or later.
    #[error("not connected: the Session is being attached again")]
    NotConnected,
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
    /// The environment every attach carries, for a Recovery: the Local
    /// Host's, else none ([`BridgeOptions::environment`]).
    environment: Vec<EnvVar>,
    replica: Replica,
    control: Control,
    name: Option<String>,
    /// The Recipe and Tab that created the Session, as the last attach
    /// said.
    recipe: Option<RecipeLink>,
    /// The directory the shell works in, as its integration last reported.
    cwd: Option<std::path::PathBuf>,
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
    /// Set while the caller waits for an attach ([`Self::attach_over`]):
    /// its failure goes there instead of becoming an event.
    awaiting: bool,
    /// Why the attach the caller waits for failed.
    failure: Option<BridgeError>,
    /// For a Session attached through a Connection: how it attaches again
    /// by itself.
    relink: Option<Relink>,
    /// The Release whose bridge served the last channel: the one to
    /// attach again through.
    release: Option<String>,
}

/// An open terminal channel.
struct Stream {
    receiver: link::Receiver,
    outgoing: mpsc::Sender<Envelope>,
    phase: Phase,
}

/// How far attaching over a channel has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// `Hello` went out as request `hello`; `Attach` follows its reply.
    Greeting {
        hello: u64,
        /// Whether the `Attach` resumes after a dropped link.
        resume: bool,
    },
    /// `Attach` went out as request `attach`.
    Attaching { attach: u64 },
    /// Attached: catching up, then live.
    Attached,
}

/// A terminal channel ready for an attach: frames come in on `receiver`,
/// and a task writes what is queued on `outgoing`.
pub(crate) struct Channel {
    receiver: link::Receiver,
    outgoing: mpsc::Sender<Envelope>,
}

/// Starts writing to a new channel. Needs a tokio runtime.
pub(crate) fn open_channel(link: Link) -> Channel {
    let Link { sender, receiver } = link;
    let (outgoing, rx) = mpsc::channel(OUTGOING_LIMIT);
    tokio::spawn(write_frames(sender, rx));
    Channel { receiver, outgoing }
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
            environment: bridge.environment.clone(),
            replica: Replica::new(),
            name: None,
            recipe: None,
            cwd: None,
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
            awaiting: false,
            failure: None,
            relink: None,
            release: None,
        }
    }

    /// Lets the Session attach again by itself whenever its channel drops,
    /// from the Connection's current link on.
    pub(crate) fn set_relink(&mut self, mut relink: Relink) {
        relink.restart();
        self.relink = Some(relink);
    }

    /// Whether the Session belongs to a Connection.
    pub(crate) fn has_relink(&self) -> bool {
        self.relink.is_some()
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

    /// The Recipe and Tab that created the Session, if one did: what "Run
    /// Recipe commands again" runs ([`AttachedSession::run_commands`]).
    /// Known once attached; `None` from Releases before Recipes.
    pub fn recipe(&self) -> Option<&RecipeLink> {
        self.recipe.as_ref()
    }

    /// The directory the Session's shell works in, as its shell
    /// integration reported it at the last prompt; `None` until it has
    /// (a shell without an integration never does).
    pub fn cwd(&self) -> Option<&std::path::Path> {
        self.cwd.as_deref()
    }

    /// The Session's size in cells, as the replica has it.
    pub fn size(&self) -> Option<(u16, u16)> {
        self.size
    }

    /// Whether the Session is attached: its terminal channel is open and
    /// the worker took the attach.
    pub fn is_attached(&self) -> bool {
        self.phase() == Some(Phase::Attached)
    }

    /// Whether the Session's channel dropped and it is being attached again
    /// by itself (see [`SessionEvent::Reconnecting`]).
    pub fn is_reconnecting(&self) -> bool {
        let relinking = self.relink.as_ref().is_some_and(|relink| {
            relink.is_active() && (relink.is_waiting() || self.stream.is_some())
        });
        relinking && !self.awaiting && !self.is_attached()
    }

    /// Whether this Client holds Control: what it types is taken.
    pub fn in_control(&self) -> bool {
        self.is_attached() && self.control.in_control()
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
        self.check_attached()?;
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
        self.check_attached()?;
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
        self.check_attached()?;
        let request_id = self.request_id();
        self.send(Envelope::request(
            request_id,
            Body::RenameSession(RenameSession {
                name: name.to_owned(),
                ..RenameSession::default()
            }),
        ))
    }

    /// Asks the worker to run a Recipe Tab's commands again ("Run Recipe
    /// commands again", ADR 0017), as it ran them when the Recipe created
    /// the Session: one at a time, each at a prompt that is ready for
    /// input, stopping with an Alert at the first that fails. A
    /// [`SessionEvent::CommandsRunning`] or [`SessionEvent::Refused`]
    /// answers. The worker takes it only from the Client in Control; it is
    /// sent from a read-only Client too, so that the refusal says why.
    pub fn run_commands(&mut self, commands: Vec<String>) -> Result<(), InputError> {
        self.check_attached()?;
        let request_id = self.request_id();
        let run = self.control.run_commands(commands);
        self.send(Envelope::request(request_id, Body::RunCommands(run)))
    }

    /// Asks the worker for a digest of its terminal; a
    /// [`SessionEvent::Digest`] says whether the replica agrees.
    pub fn request_digest(&mut self) -> Result<(), InputError> {
        self.check_attached()?;
        let request_id = self.request_id();
        self.send(Envelope::request(request_id, Body::GetDigest(GetDigest {})))
    }

    /// Detaches: the Session keeps running, and its channel closes. Waits
    /// up to `timeout` for the worker to confirm. Events still on their way
    /// are dropped. A Session that was being attached again stops trying.
    pub async fn detach(&mut self, timeout: Duration) -> Result<(), BridgeError> {
        if let Some(relink) = &mut self.relink {
            relink.stop();
        }
        if !self.is_attached() {
            self.finish();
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
    /// attached (nor being attached again by itself) and every event has
    /// been taken.
    pub async fn next_event(&mut self) -> Option<SessionEvent> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }
            match (self.stream.as_mut(), self.relink.as_mut()) {
                (Some(stream), Some(relink)) if relink.is_active() => {
                    tokio::select! {
                        incoming = stream.receiver.recv() => self.process(incoming),
                        reason = relink.closed() => self.connection_closed(reason),
                    }
                }
                (Some(stream), _) => {
                    let incoming = stream.receiver.recv().await;
                    self.process(incoming);
                }
                (None, Some(relink)) => {
                    let found = relink.found().await?;
                    self.relinked(found);
                }
                (None, None) => return None,
            }
        }
    }

    /// The next event if one has arrived, without waiting.
    pub fn try_next_event(&mut self) -> Option<SessionEvent> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }
            if self.stream.is_some() {
                let closed = self
                    .relink
                    .as_ref()
                    .filter(|relink| relink.is_active())
                    .and_then(Relink::closed_reason);
                if let Some(reason) = closed {
                    self.connection_closed(reason);
                    continue;
                }
                let incoming = self.stream.as_mut()?.receiver.try_recv()?;
                self.process(incoming);
            } else {
                let found = self.relink.as_mut()?.try_found()?;
                self.relinked(found);
            }
        }
    }

    /// Opens the Session over `link` and waits, up to `timeout`, until the
    /// replica has caught up: `Hello`, `Attach` (which takes Control), and
    /// the catch-up.
    pub(super) async fn attach_over(
        &mut self,
        link: Link,
        timeout: Duration,
    ) -> Result<(), BridgeError> {
        self.events.clear();
        if let Some(relink) = &mut self.relink {
            relink.restart();
        }
        self.awaiting = true;
        self.failure = None;
        self.begin(open_channel(link), false);
        let result = tokio::time::timeout(timeout, self.caught_up()).await;
        let result = result.unwrap_or(Err(BridgeError::Timeout {
            what: "the attach",
            after: timeout,
        }));
        self.awaiting = false;
        if result.is_err() {
            self.finish();
            self.events.clear();
        }
        result
    }

    /// Processes what arrives until the replica has caught up after an
    /// attach, or the attach has failed.
    async fn caught_up(&mut self) -> Result<(), BridgeError> {
        loop {
            if let Some(failure) = self.failure.take() {
                return Err(failure);
            }
            if self.is_attached() && self.replica.is_caught_up() {
                return Ok(());
            }
            let Some(stream) = self.stream.as_mut() else {
                break;
            };
            let incoming = stream.receiver.recv().await;
            self.process(incoming);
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

    /// Starts attaching over a fresh channel: `Hello` first. `resume`: the
    /// attach is this Client coming back after its channel dropped.
    fn begin(&mut self, channel: Channel, resume: bool) {
        self.finish();
        self.detaching = false;
        self.pending_method = None;
        let hello = self.request_id();
        self.stream = Some(Stream {
            receiver: channel.receiver,
            outgoing: channel.outgoing,
            phase: Phase::Greeting { hello, resume },
        });
        let sent = self.send_raw(Envelope::request(hello, Body::Hello(client_hello())));
        if let Err(error) = sent {
            self.finish();
            self.channel_lost(format!("cannot send to the new channel: {error}"), false);
        }
    }

    /// What a Connection found for a Session waiting to attach again.
    fn relinked(&mut self, found: Found) {
        match found {
            Found::Channel { channel, epoch } => {
                if let Some(relink) = &mut self.relink {
                    relink.on_link(epoch);
                }
                self.begin(channel, true);
            }
            Found::Closed(reason) | Found::Failed(reason) => self.connection_closed(reason),
        }
    }

    /// The Session's Connection was closed for good: so is its channel.
    fn connection_closed(&mut self, reason: String) {
        if let Some(relink) = &mut self.relink {
            relink.stop();
        }
        self.finish();
        self.events.push_back(SessionEvent::Closed { reason });
    }

    fn phase(&self) -> Option<Phase> {
        self.stream.as_ref().map(|stream| stream.phase)
    }

    /// Why nothing can be sent now, if nothing can.
    fn check_attached(&self) -> Result<(), InputError> {
        // The Connection may know the link is gone before the channel
        // says so: nothing goes into it then.
        let link_gone = self
            .relink
            .as_ref()
            .is_some_and(|relink| relink.link_is_gone());
        if self.is_attached() && !link_gone {
            Ok(())
        } else if self.is_reconnecting() || (self.is_attached() && link_gone) {
            Err(InputError::NotConnected)
        } else {
            Err(InputError::NotAttached)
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
                let caught_up = self.is_attached() && self.replica.is_caught_up();
                self.finish();
                if self.detaching {
                    self.events.push_back(SessionEvent::Detached);
                } else if self.awaiting {
                    self.failure.get_or_insert(ending.error());
                } else {
                    self.channel_lost(ending.to_string(), caught_up);
                }
            }
        }
    }

    /// The channel is gone though nobody asked: attach again by itself if
    /// the Session belongs to a Connection, else that's it until the
    /// caller attaches again. `caught_up`: whether the last attach had
    /// caught up, so this is no failure of attaching.
    fn channel_lost(&mut self, reason: String, caught_up: bool) {
        if self.awaiting {
            self.failure.get_or_insert(BridgeError::Closed { reason });
            return;
        }
        let Some(relink) = self.relink.as_mut().filter(|relink| relink.is_active()) else {
            self.events.push_back(SessionEvent::Closed { reason });
            return;
        };
        if let Some(closed) = relink.closed_reason() {
            self.connection_closed(closed);
            return;
        }
        if !caught_up {
            relink.failed();
            if relink.should_give_up() {
                let tries = relink.failures();
                self.connection_closed(format!(
                    "attaching the Session failed {tries} times in a row: {reason}"
                ));
                return;
            }
        }
        relink.request(
            self.on_activity.clone(),
            self.session_id.clone(),
            self.release.clone(),
        );
        self.events.push_back(SessionEvent::Reconnecting { reason });
    }

    /// The worker or the bridge refused the attach.
    fn attach_refused(&mut self, error: neno_proto::Error) {
        self.finish();
        if self.awaiting {
            self.failure = Some(BridgeError::Refused(error));
            return;
        }
        let routes_again = self
            .relink
            .as_ref()
            .is_some_and(|relink| relink.is_active() && relink.failures() < OTHER_RELEASE_TRIES);
        if error.code() == ErrorCode::OtherRelease && routes_again {
            // Moved or Recovered onto another Release since the channel
            // dropped: attaching again by itself finds it there (unless
            // that Release is one this Client can't attach).
            self.channel_lost(error.message, false);
            return;
        }
        if let Some(relink) = &mut self.relink {
            relink.stop();
        }
        let event = if error.code() == ErrorCode::NoSuchSession {
            // Gone while the link was down: it Ended meanwhile.
            SessionEvent::Ended {
                exit_code: None,
                signal: None,
                terminated: false,
            }
        } else {
            SessionEvent::Closed {
                reason: error.message,
            }
        };
        self.events.push_back(event);
    }

    /// The other side broke the protocol while attaching.
    fn attach_broken(&mut self, error: BridgeError) {
        self.finish();
        if self.awaiting {
            self.failure = Some(error);
            return;
        }
        self.connection_closed(error.to_string());
    }

    /// Handles a reply during the attach exchange. Returns the body if the
    /// frame belongs to the attached stream.
    fn attaching(&mut self, request_id: u64, body: Body) -> Option<Body> {
        match self.phase()? {
            Phase::Attached => Some(body),
            Phase::Greeting { hello, resume } => {
                if request_id != hello {
                    return None;
                }
                match body {
                    Body::Hello(hello) => {
                        self.release = Some(hello.release_id);
                        self.send_attach(resume);
                    }
                    Body::Error(error) => self.attach_refused(error),
                    other => self.attach_broken(protocol("Hello", &other)),
                }
                None
            }
            Phase::Attaching { attach } => {
                if request_id != attach {
                    return None;
                }
                match body {
                    Body::Attached(attached) => {
                        if let Some(stream) = self.stream.as_mut() {
                            stream.phase = Phase::Attached;
                        }
                        Some(Body::Attached(attached))
                    }
                    Body::Error(error) => {
                        self.attach_refused(error);
                        None
                    }
                    other => {
                        self.attach_broken(protocol("Attached", &other));
                        None
                    }
                }
            }
        }
    }

    fn send_attach(&mut self, resume: bool) {
        let (cols, rows) = self.wanted;
        let mut attach = self
            .replica
            .attach(&self.session_id, cols.into(), rows.into());
        attach.client_name = self.client.name().to_owned();
        attach.client_id = self.client.id();
        attach.resume = resume;
        attach.environment = self.environment.clone();
        let request_id = self.request_id();
        if let Some(stream) = self.stream.as_mut() {
            stream.phase = Phase::Attaching { attach: request_id };
        }
        if let Err(error) = self.send_raw(Envelope::request(request_id, Body::Attach(attach))) {
            self.finish();
            self.channel_lost(format!("cannot send to the channel: {error}"), false);
        }
    }

    fn process_frame(&mut self, request_id: u64, body: Body) {
        let Some(body) = self.attaching(request_id, body) else {
            return;
        };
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
            self.channel_lost(
                format!("the replica lost track of the Session: {error}"),
                false,
            );
            return;
        }
        let event = match body {
            Body::Attached(attached) => {
                let replayed = attached.sync() == SyncMethod::Replay;
                self.control.attached(&attached);
                self.size = Some((clamp(attached.cols), clamp(attached.rows)));
                self.name = Some(attached.name).filter(|name| !name.is_empty());
                self.recipe = attached.recipe;
                let in_control = self.control.in_control();
                if in_control {
                    let _ = self.send_presentation();
                }
                self.events.push_back(SessionEvent::Control {
                    in_control,
                    holder: if in_control {
                        self.client.name().to_owned()
                    } else {
                        self.control.holder().to_owned()
                    },
                });
                replayed.then(|| self.caught_up_by(SyncMethod::Replay))
            }
            Body::SnapshotBegin(begin) => {
                self.size = Some((clamp(begin.cols), clamp(begin.rows)));
                self.pending_method = Some(begin.method());
                None
            }
            Body::SnapshotChunk(_) => None,
            Body::SnapshotEnd(_) => {
                let method = self.pending_method.take().unwrap_or(SyncMethod::Snapshot);
                Some(self.caught_up_by(method))
            }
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
            Body::Alert(alert) => Some(SessionEvent::Alert(alert)),
            Body::CommandsRunning(_) => Some(SessionEvent::CommandsRunning),
            Body::WorkingDirectory(reported) => {
                use std::os::unix::ffi::OsStrExt;
                let cwd = std::path::Path::new(std::ffi::OsStr::from_bytes(&reported.cwd));
                cwd.is_absolute().then(|| {
                    self.cwd = Some(cwd.to_owned());
                    SessionEvent::WorkingDirectory
                })
            }
            Body::DownloadRequest(request) => {
                use std::os::unix::ffi::OsStrExt;
                let paths: Vec<_> = request
                    .paths
                    .iter()
                    .map(|path| std::path::PathBuf::from(std::ffi::OsStr::from_bytes(path)))
                    .filter(|path| path.is_absolute())
                    .collect();
                (!paths.is_empty()).then_some(SessionEvent::DownloadRequested { paths })
            }
            Body::Digest(digest) => Some(SessionEvent::Digest {
                generation: digest.generation,
                sequence: digest.sequence,
                agrees: self.replica.agrees_with(&digest),
            }),
            Body::SessionEnded(ended) => {
                self.finish();
                if let Some(relink) = &mut self.relink {
                    relink.stop();
                }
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
                // The worker dropped this connection; attaching again
                // catches up.
                let caught_up = self.replica.is_caught_up();
                self.finish();
                self.channel_lost(error.message, caught_up);
                None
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

    /// The replica has caught up: attaching worked.
    fn caught_up_by(&mut self, method: SyncMethod) -> SessionEvent {
        if let Some(relink) = &mut self.relink {
            relink.succeeded();
        }
        SessionEvent::CaughtUp { method }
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

    /// Sends on the attached stream.
    fn send(&self, envelope: Envelope) -> Result<(), InputError> {
        self.check_attached()?;
        self.send_raw(envelope)
    }

    /// Sends on the channel, attached or not.
    fn send_raw(&self, envelope: Envelope) -> Result<(), InputError> {
        let stream = self.stream.as_ref().ok_or(InputError::NotAttached)?;
        stream
            .outgoing
            .try_send(envelope)
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => InputError::Congested,
                mpsc::error::TrySendError::Closed(_) => InputError::NotAttached,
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
