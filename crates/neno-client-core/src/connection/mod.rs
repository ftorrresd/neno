//! A Connection: the Client's one link to a Host, which reconnects by
//! itself after the network drops and brings every attached Session back.
//!
//! ```text
//!               ┌──────────── retry() ─────────────┐
//!               ▼                                  │
//!  Connecting ─► Authenticating ─► Installing ─► Connected
//!      │               │                │            │ link dropped / heartbeat missed
//!      │               │ login refused  │            ▼
//!      │               ▼                │      Reconnecting ──(backoff)──► Connecting …
//!      │      AuthenticationRequired    │
//!      └──────────────► Failed ◄────────┘  (anything retrying can't fix)
//!                                           disconnect() ──► Disconnected
//! ```
//!
//! - **State.** [`Connection::state`] and [`Connection::states`] (a watch a
//!   GUI awaits to redraw its window) say where the Connection is. Every
//!   connect and reconnect reads ssh_config afresh, logs in, makes sure the
//!   Client's Release is installed, and starts the bridge, as
//!   [`crate::bridge::connect`] does.
//! - **Heartbeats.** While connected, the Connection pings the bridge every
//!   [`ReconnectPolicy::heartbeat_interval`]; a `Pong` that doesn't come
//!   within [`ReconnectPolicy::heartbeat_timeout`] means the link is dead,
//!   and the Connection ends it at once. SSH keepalives
//!   (`ServerAliveInterval`) run underneath, and the control channel
//!   closing counts too.
//! - **Reconnecting.** After a drop, the Connection tries again and again,
//!   waiting longer each time with jitter ([`Backoff`]), until it is back,
//!   the login needs the user ([`ConnectionState::AuthenticationRequired`],
//!   never retried by itself, so a refused password can't lock the account),
//!   or something retrying won't fix happens ([`ConnectionState::Failed`],
//!   such as a changed host key). [`Connection::retry`] tries again at once.
//!   Passwords are remembered for the Client's lifetime
//!   ([`ConnectionOptions::passwords`]), so a reconnect asks again only for
//!   what changes every time, such as a one-time code. A first connect that
//!   fails settles as Failed: the user just asked, so they hear at once.
//! - **Sessions.** [`Connection::attach`] gives an [`AttachedSession`] that
//!   attaches again by itself whenever its channel drops (a
//!   [`SessionEvent::Reconnecting`](crate::bridge::SessionEvent::Reconnecting)
//!   event, then `Control` and `CaughtUp`), catching up with what it missed
//!   as any re-attach does. Meanwhile input is refused
//!   ([`InputError::NotConnected`](crate::bridge::InputError::NotConnected));
//!   input whose delivery was uncertain when the link dropped is never sent
//!   again. A Client that was read-only stays read-only: the attach resumes,
//!   and takes Control only if no other Client holds it.
//! - **Independence.** Each Connection runs in tasks of its own, and nothing
//!   in it blocks the runtime, so one unreachable Host never holds up
//!   another.

mod backoff;
mod relink;

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use neno_proto::capability;
use tokio::sync::{mpsc, oneshot, watch};

pub use backoff::Backoff;
pub(crate) use relink::{Found, Links, Relink};

use crate::bridge::{
    AttachOptions, AttachedSession, Bridge, BridgeError, BridgeOptions, ConnectError,
    ConnectOptions, ConnectStep, Launcher, NewSession, ServerInfo, SessionSummary, StorageReport,
    connect_with,
};
use crate::config::Host;
use crate::install::{InstallError, InstalledRelease};
use crate::ssh::{ConfigWarning, Passwords, Prompter, SshError};

/// How a Connection reconnects and checks its link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// The longest first wait before reconnecting; each later wait doubles
    /// it. Default: 1 s.
    pub first_delay: Duration,
    /// The longest wait between attempts. Default: 30 s.
    pub max_delay: Duration,
    /// How often a connected Connection pings its bridge. Default: 15 s.
    pub heartbeat_interval: Duration,
    /// How long a ping may wait for its `Pong` before the link counts as
    /// dead. Default: 15 s.
    pub heartbeat_timeout: Duration,
}

impl Default for ReconnectPolicy {
    fn default() -> ReconnectPolicy {
        ReconnectPolicy {
            first_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(30),
            heartbeat_interval: Duration::from_secs(15),
            heartbeat_timeout: Duration::from_secs(15),
        }
    }
}

/// How to connect to a Host and stay connected.
#[derive(Clone, Debug)]
pub struct ConnectionOptions {
    /// How to connect: ssh_config, the Release, installing, the bridge.
    pub connect: ConnectOptions,
    /// How to reconnect.
    pub reconnect: ReconnectPolicy,
    /// Where passwords that worked are remembered for reconnecting.
    /// Default: the Client's one store, [`Passwords::client`].
    pub passwords: Passwords,
}

impl ConnectionOptions {
    /// `connect`, with the default reconnect policy and password store.
    pub fn new(connect: ConnectOptions) -> ConnectionOptions {
        ConnectionOptions {
            connect,
            reconnect: ReconnectPolicy::default(),
            passwords: Passwords::client(),
        }
    }
}

/// Where a Connection is. See the [module docs](self).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ConnectionState {
    /// Not connected and not trying, after [`Connection::disconnect`].
    Disconnected,
    /// Reaching the Host and checking its key.
    Connecting,
    /// Logging in; the Prompter may be asking the user something.
    Authenticating,
    /// Making sure the Client's `neno-server` Release is installed, and
    /// starting its bridge.
    Installing,
    /// Connected: Sessions can be listed, created and attached.
    Connected,
    /// The link dropped, or the last attempt to reconnect failed; the next
    /// attempt starts at `retry_at`.
    Reconnecting {
        /// How many attempts failed since the Connection was last up.
        attempt: u32,
        /// When the next attempt starts.
        retry_at: Instant,
        /// Why the link dropped, or the last attempt failed.
        error: Arc<ConnectError>,
    },
    /// The login needs the user: a password, one-time code or passphrase
    /// was refused or not given, or no key was accepted. Nothing is tried
    /// until [`Connection::retry`].
    AuthenticationRequired {
        /// Why the login failed.
        error: Arc<ConnectError>,
    },
    /// Something retrying won't fix by itself (ssh_config, the host key,
    /// installing). Nothing is tried until [`Connection::retry`].
    Failed {
        /// What went wrong.
        error: Arc<ConnectError>,
    },
}

impl ConnectionState {
    /// The error behind the state, if there is one.
    pub fn error(&self) -> Option<&ConnectError> {
        match self {
            ConnectionState::Reconnecting { error, .. }
            | ConnectionState::AuthenticationRequired { error }
            | ConnectionState::Failed { error } => Some(error),
            _ => None,
        }
    }
}

impl PartialEq for ConnectionState {
    fn eq(&self, other: &ConnectionState) -> bool {
        use ConnectionState::*;
        let same_error = |a: &ConnectError, b: &ConnectError| a.to_string() == b.to_string();
        match (self, other) {
            (Disconnected, Disconnected)
            | (Connecting, Connecting)
            | (Authenticating, Authenticating)
            | (Installing, Installing)
            | (Connected, Connected) => true,
            (
                Reconnecting {
                    attempt: a,
                    retry_at: at,
                    error: e,
                },
                Reconnecting {
                    attempt: b,
                    retry_at: bt,
                    error: f,
                },
            ) => a == b && at == bt && same_error(e, f),
            (AuthenticationRequired { error: e }, AuthenticationRequired { error: f })
            | (Failed { error: e }, Failed { error: f }) => same_error(e, f),
            _ => false,
        }
    }
}

impl fmt::Display for ConnectionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnectionState::Disconnected => f.write_str("disconnected"),
            ConnectionState::Connecting => f.write_str("connecting"),
            ConnectionState::Authenticating => f.write_str("authenticating"),
            ConnectionState::Installing => f.write_str("installing neno-server"),
            ConnectionState::Connected => f.write_str("connected"),
            ConnectionState::Reconnecting { attempt, error, .. } => {
                write!(f, "reconnecting (attempt {attempt}): {error}")
            }
            ConnectionState::AuthenticationRequired { error } => {
                write!(f, "authentication required: {error}")
            }
            ConnectionState::Failed { error } => write!(f, "failed: {error}"),
        }
    }
}

/// The Client's link to one Host. See the [module docs](self). Clones
/// share it; it disconnects once the last clone is dropped.
#[derive(Clone)]
pub struct Connection {
    inner: Arc<Inner>,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

/// What the handles share; the supervisor task ends once they are gone.
struct Inner {
    shared: Arc<Shared>,
    commands: mpsc::UnboundedSender<Command>,
}

/// What the handles and the supervisor task share.
struct Shared {
    state: watch::Sender<ConnectionState>,
    links: watch::Sender<Links>,
    current: Mutex<Current>,
    bridge_options: BridgeOptions,
    policy: ReconnectPolicy,
}

/// What the Connection has while it is up.
#[derive(Default)]
struct Current {
    bridge: Option<Arc<Bridge>>,
    installed: Option<InstalledRelease>,
    warnings: Vec<ConfigWarning>,
}

enum Command {
    Retry,
    Disconnect(oneshot::Sender<()>),
}

/// How to reach the Host.
enum Dial {
    Ssh(Box<SshDial>),
    Launcher(Launcher),
}

/// What connecting over SSH needs.
struct SshDial {
    host: Host,
    prompter: Arc<dyn Prompter>,
    options: ConnectOptions,
    passwords: Passwords,
}

impl Connection {
    /// Starts connecting to `host` in the background, asking `prompter`
    /// whatever needs asking, and keeps the Connection up from then on.
    /// Needs a tokio runtime.
    pub fn open(host: Host, prompter: Arc<dyn Prompter>, options: ConnectionOptions) -> Connection {
        let bridge_options = options.connect.bridge.clone();
        Connection::start(
            Dial::Ssh(Box::new(SshDial {
                host,
                prompter,
                options: options.connect,
                passwords: options.passwords,
            })),
            bridge_options,
            options.reconnect,
        )
    }

    /// A Connection whose bridges run through `launcher`, for tests and
    /// development: connecting is only starting the bridge, and a
    /// heartbeat that fails restarts it.
    pub fn over(launcher: Launcher, bridge: BridgeOptions, policy: ReconnectPolicy) -> Connection {
        Connection::start(Dial::Launcher(launcher), bridge, policy)
    }

    fn start(dial: Dial, bridge_options: BridgeOptions, policy: ReconnectPolicy) -> Connection {
        let (state, _) = watch::channel(ConnectionState::Connecting);
        let (links, _) = watch::channel(Links::Down);
        let shared = Arc::new(Shared {
            state,
            links,
            current: Mutex::new(Current::default()),
            bridge_options,
            policy,
        });
        let (commands, received) = mpsc::unbounded_channel();
        tokio::spawn(supervise(shared.clone(), dial, received));
        Connection {
            inner: Arc::new(Inner { shared, commands }),
        }
    }

    fn shared(&self) -> &Shared {
        &self.inner.shared
    }

    /// Where the Connection is now.
    pub fn state(&self) -> ConnectionState {
        self.shared().state.borrow().clone()
    }

    /// Every change of state, from now on.
    pub fn states(&self) -> watch::Receiver<ConnectionState> {
        self.shared().state.subscribe()
    }

    /// Waits until the Connection is up. `Err` with the state if it
    /// settles where only the user can help (Failed,
    /// AuthenticationRequired) or is disconnected; reconnecting is waited
    /// through.
    pub async fn connected(&self) -> Result<(), ConnectionState> {
        let mut states = self.states();
        let settled = states
            .wait_for(|state| {
                matches!(
                    state,
                    ConnectionState::Connected
                        | ConnectionState::Failed { .. }
                        | ConnectionState::AuthenticationRequired { .. }
                        | ConnectionState::Disconnected
                )
            })
            .await
            .map(|state| state.clone())
            .unwrap_or(ConnectionState::Disconnected);
        match settled {
            ConnectionState::Connected => Ok(()),
            other => Err(other),
        }
    }

    /// Tries to connect again now: after Failed or AuthenticationRequired,
    /// or without waiting out the backoff while Reconnecting. Does nothing
    /// while connecting or connected, or once disconnected.
    pub fn retry(&self) {
        self.shared().state.send_if_modified(|state| {
            let waiting = matches!(
                state,
                ConnectionState::Failed { .. }
                    | ConnectionState::AuthenticationRequired { .. }
                    | ConnectionState::Reconnecting { .. }
            );
            if waiting {
                *state = ConnectionState::Connecting;
            }
            waiting
        });
        let _ = self.inner.commands.send(Command::Retry);
    }

    /// Disconnects for good: the link closes, and Sessions attached through
    /// this Connection close (they keep running on the Host). Open a new
    /// Connection to connect again.
    pub async fn disconnect(&self) {
        let (done, stopped) = oneshot::channel();
        if self.inner.commands.send(Command::Disconnect(done)).is_ok() {
            let _ = stopped.await;
        }
    }

    /// The Release whose bridge the Connection uses, while connected.
    pub fn server(&self) -> Option<ServerInfo> {
        Some(self.current().bridge.as_ref()?.server().clone())
    }

    /// What the last connect installed, if it went that far.
    pub fn installed(&self) -> Option<InstalledRelease> {
        self.current().installed.clone()
    }

    /// The ssh_config directives the last connect couldn't honour; show
    /// them to the user.
    pub fn warnings(&self) -> Vec<ConfigWarning> {
        self.current().warnings.clone()
    }

    /// How much storage neno used on the Host when the bridge started.
    pub fn storage(&self) -> Option<StorageReport> {
        self.current().bridge.as_ref()?.storage()
    }

    /// See [`Bridge::check_storage`].
    pub async fn check_storage(&self) -> Result<StorageReport, BridgeError> {
        self.bridge()?.check_storage().await
    }

    /// See [`Bridge::list_sessions`].
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>, BridgeError> {
        self.bridge()?.list_sessions().await
    }

    /// See [`Bridge::create_session`].
    pub async fn create_session(&self, new: &NewSession) -> Result<SessionSummary, BridgeError> {
        self.bridge()?.create_session(new).await
    }

    /// See [`Bridge::rename_session`].
    pub async fn rename_session(&self, session_id: &str, name: &str) -> Result<(), BridgeError> {
        self.bridge()?.rename_session(session_id, name).await
    }

    /// See [`Bridge::terminate_session`].
    pub async fn terminate_session(&self, session_id: &str) -> Result<(), BridgeError> {
        self.bridge()?.terminate_session(session_id).await
    }

    /// Attaches a Session as [`Bridge::attach`] does; it then attaches
    /// again by itself whenever its channel drops, until it is detached,
    /// Ends, or the Connection is disconnected.
    pub async fn attach(
        &self,
        session_id: &str,
        options: AttachOptions,
    ) -> Result<AttachedSession, BridgeError> {
        let bridge = self.bridge()?;
        let relink = self.relink(&bridge);
        bridge.attach_relinked(session_id, options, relink).await
    }

    /// Attaches `session` again after it was detached or closed, as
    /// [`Bridge::reattach`] does; it attaches again by itself from then
    /// on.
    pub async fn reattach(&self, session: &mut AttachedSession) -> Result<(), BridgeError> {
        let bridge = self.bridge()?;
        if !session.has_relink() {
            session.set_relink(self.relink(&bridge));
        }
        bridge.reattach(session).await
    }

    fn relink(&self, bridge: &Bridge) -> Relink {
        Relink::new(
            self.shared().links.subscribe(),
            self.shared().policy.clone(),
            bridge.options().storage_quota,
        )
    }

    fn current(&self) -> MutexGuard<'_, Current> {
        self.shared().current()
    }

    /// The bridge, while connected.
    fn bridge(&self) -> Result<Arc<Bridge>, BridgeError> {
        self.current()
            .bridge
            .clone()
            .ok_or_else(|| BridgeError::NotConnected {
                state: self.state().to_string(),
            })
    }
}

impl Shared {
    fn current(&self) -> MutexGuard<'_, Current> {
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_state(&self, state: ConnectionState) {
        self.state.send_replace(state);
    }

    /// The link `epoch` is up: Sessions may open channels on it.
    fn up(&self, up: &Up, epoch: u64) {
        {
            let mut current = self.current();
            current.bridge = Some(up.bridge.clone());
            current.installed.clone_from(&up.installed);
            current.warnings.clone_from(&up.warnings);
        }
        self.set_state(ConnectionState::Connected);
        self.links.send_replace(Links::Up {
            epoch,
            launcher: up.bridge.launcher().clone(),
        });
    }

    /// The link is down; it may come back.
    fn down(&self) {
        self.current().bridge = None;
        self.links.send_replace(Links::Down);
    }

    /// Closed for good.
    fn stop(&self, done: Option<oneshot::Sender<()>>) {
        self.current().bridge = None;
        self.links
            .send_replace(Links::Closed("the Connection was closed".to_owned()));
        self.set_state(ConnectionState::Disconnected);
        if let Some(done) = done {
            let _ = done.send(());
        }
    }
}

/// A connected link.
struct Up {
    bridge: Arc<Bridge>,
    installed: Option<InstalledRelease>,
    warnings: Vec<ConfigWarning>,
}

/// How a phase of the supervisor ended.
enum Outcome {
    /// Connected, then the link dropped (or a dial failed): why.
    Dropped(ConnectError),
    /// Disconnect, or every handle is gone.
    Stop(Option<oneshot::Sender<()>>),
}

/// Keeps one Connection up until it is disconnected.
async fn supervise(
    shared: Arc<Shared>,
    dial: Dial,
    mut commands: mpsc::UnboundedReceiver<Command>,
) {
    let mut backoff = Backoff::new(&shared.policy);
    let mut ever_connected = false;
    let mut epoch = 0;
    loop {
        shared.set_state(ConnectionState::Connecting);
        let error = match dial_phase(&shared, &dial, &mut commands).await {
            Ok(up) => {
                ever_connected = true;
                backoff.reset();
                epoch += 1;
                shared.up(&up, epoch);
                let outcome = connected_phase(&shared, &up.bridge, &mut commands).await;
                // Whatever is left of the link goes, and every channel on
                // it: Sessions attach again over the next one.
                up.bridge.launcher().shut_down();
                shared.down();
                match outcome {
                    Outcome::Dropped(error) => error,
                    Outcome::Stop(done) => return shared.stop(done),
                }
            }
            Err(Outcome::Dropped(error)) => error,
            Err(Outcome::Stop(done)) => return shared.stop(done),
        };
        let error = Arc::new(error);
        let waiting = match classify(&error) {
            Kind::Transient if ever_connected => {
                let delay = backoff.next_delay();
                shared.set_state(ConnectionState::Reconnecting {
                    attempt: backoff.attempts(),
                    retry_at: Instant::now() + delay,
                    error,
                });
                Some(delay)
            }
            Kind::Login => {
                shared.set_state(ConnectionState::AuthenticationRequired { error });
                None
            }
            Kind::Transient | Kind::Permanent => {
                shared.set_state(ConnectionState::Failed { error });
                None
            }
        };
        if let Some(done) = wait_phase(waiting, &mut commands).await {
            return shared.stop(done);
        }
    }
}

/// Connects once, answering commands meanwhile.
async fn dial_phase(
    shared: &Shared,
    dial: &Dial,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> Result<Up, Outcome> {
    let attempt = dial_once(shared, dial);
    tokio::pin!(attempt);
    loop {
        tokio::select! {
            result = &mut attempt => return result.map_err(Outcome::Dropped),
            command = commands.recv() => match command {
                Some(Command::Retry) => {}
                Some(Command::Disconnect(done)) => return Err(Outcome::Stop(Some(done))),
                None => return Err(Outcome::Stop(None)),
            },
        }
    }
}

async fn dial_once(shared: &Shared, dial: &Dial) -> Result<Up, ConnectError> {
    match dial {
        Dial::Ssh(ssh) => {
            let SshDial {
                host,
                prompter,
                options,
                passwords,
            } = &**ssh;
            let progress = |step: ConnectStep| {
                shared.set_state(match step {
                    ConnectStep::Authenticating => ConnectionState::Authenticating,
                    ConnectStep::Installing => ConnectionState::Installing,
                });
            };
            let connected =
                connect_with(host, prompter.clone(), options, Some(passwords), &progress).await?;
            Ok(Up {
                bridge: Arc::new(connected.bridge),
                installed: Some(connected.installed),
                warnings: connected.warnings,
            })
        }
        Dial::Launcher(launcher) => {
            let bridge = Bridge::start(launcher.clone(), shared.bridge_options.clone()).await?;
            Ok(Up {
                bridge: Arc::new(bridge),
                installed: None,
                warnings: Vec::new(),
            })
        }
    }
}

/// Watches a connected link: the control channel, and heartbeats.
async fn connected_phase(
    shared: &Shared,
    bridge: &Bridge,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> Outcome {
    let policy = &shared.policy;
    let heartbeats = bridge.server().has(capability::PING);
    loop {
        let heartbeat = async {
            if !heartbeats {
                return std::future::pending().await;
            }
            tokio::time::sleep(policy.heartbeat_interval).await;
            bridge.ping(policy.heartbeat_timeout).await
        };
        tokio::select! {
            result = heartbeat => if let Err(error) = result {
                return Outcome::Dropped(error.into());
            },
            reason = bridge.closed() => {
                return Outcome::Dropped(BridgeError::Closed { reason }.into());
            }
            command = commands.recv() => match command {
                Some(Command::Retry) => {}
                Some(Command::Disconnect(done)) => return Outcome::Stop(Some(done)),
                None => return Outcome::Stop(None),
            },
        }
    }
}

/// Waits `delay` (or, with none, until asked to retry). Returns the reply
/// to send once stopped, if the Connection is to stop.
async fn wait_phase(
    delay: Option<Duration>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> Option<Option<oneshot::Sender<()>>> {
    let timer = async {
        match delay {
            Some(delay) => tokio::time::sleep(delay).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        () = timer => None,
        command = commands.recv() => match command {
            Some(Command::Retry) => None,
            Some(Command::Disconnect(done)) => Some(Some(done)),
            None => Some(None),
        },
    }
}

/// What a failure calls for.
enum Kind {
    /// The network or the Host may come back: try again.
    Transient,
    /// The login needs the user.
    Login,
    /// Retrying won't help until something changes.
    Permanent,
}

fn classify(error: &ConnectError) -> Kind {
    match error {
        ConnectError::Config(_) => Kind::Permanent,
        ConnectError::Ssh(error) => classify_ssh(error),
        ConnectError::Install(error) => match error {
            InstallError::Ssh(error) => classify_ssh(error),
            InstallError::TimedOut { .. }
            | InstallError::UploadIncomplete { .. }
            | InstallError::InstallBusy { .. } => Kind::Transient,
            _ => Kind::Permanent,
        },
        ConnectError::Bridge(error) => match error {
            BridgeError::Launch(_) | BridgeError::Closed { .. } | BridgeError::Timeout { .. } => {
                Kind::Transient
            }
            _ => Kind::Permanent,
        },
    }
}

fn classify_ssh(error: &SshError) -> Kind {
    match error {
        SshError::Connect { .. } | SshError::Timeout { .. } | SshError::Ssh(_) => Kind::Transient,
        SshError::AuthenticationFailed { .. } => Kind::Login,
        _ => Kind::Permanent,
    }
}
