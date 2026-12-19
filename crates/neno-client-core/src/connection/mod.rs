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
//! - **The Local Host.** [`Connection::open_local`] reaches this
//!   computer's own account (ADR 0019) through local `neno-server`
//!   processes ([`LocalChannels`]) instead of SSH: it goes from Connecting
//!   to Connected, through Installing only while the Client's Release is
//!   installed into this account's releases directory (as on any Host),
//!   never logs in, and never asks about an Update
//!   ([`HostSessions::open_local`]). A bridge that dies is started again
//!   by the next heartbeat.
//! - **State.** [`Connection::state`] and [`Connection::states`] (a watch a
//!   GUI awaits to redraw its window) say where the Connection is. Every
//!   connect and reconnect reads ssh_config afresh, logs in, and opens the
//!   Host's Sessions across its Releases ([`HostSessions::open`]: the
//!   Update decision, installing the Client's Release when that needs no
//!   question, the bridge new Sessions use). [`Connection::sessions`] gives
//!   the [`HostSessions`] while connected, for the Update prompt.
//! - **The user's own `ssh`.** With [`ConnectionOptions::system_ssh`]
//!   (`NENO_SYSTEM_SSH=1`), a connect runs `ssh` once
//!   ([`crate::system_ssh`]) instead of the built-in client: Connecting
//!   while it starts, Installing once neno-server's mux said hello
//!   ([`HostSessions::open_installed`] with the Releases it names, and the
//!   bridge new Sessions use), then Connected; every channel travels in
//!   that one run. When `ssh` fails first, the error is its own last
//!   stderr lines. Its failures count as ones retrying may fix.
//! - **Heartbeats.** While connected, the Connection pings the bridge new
//!   Sessions use every [`ReconnectPolicy::heartbeat_interval`]; a `Pong`
//!   that doesn't come within [`ReconnectPolicy::heartbeat_timeout`] means
//!   the link is dead, and the Connection ends it at once. SSH keepalives
//!   (`ServerAliveInterval`) run underneath, and are all there is while the
//!   Host must be Updated (no bridge) or its bridge predates `Ping`.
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
//!   event, then `Control` and `CaughtUp`), through the bridge of the
//!   Session's own Release, catching up with what it missed as any
//!   re-attach does. Meanwhile input is refused
//!   ([`InputError::NotConnected`](crate::bridge::InputError::NotConnected));
//!   input whose delivery was uncertain when the link dropped is never sent
//!   again. A Client that was read-only stays read-only: the attach resumes,
//!   and takes Control only if no other Client holds it.
//! - **Independence.** Each Connection runs in tasks of its own, and nothing
//!   in it blocks the runtime, so one unreachable Host never holds up
//!   another.

mod backoff;
mod relink;

use std::ffi::OsString;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use neno_proto::capability;
use neno_proto::environment::{LOCAL_HOST_MARKER, session_environment};
use tokio::sync::{mpsc, oneshot, watch};

pub use backoff::Backoff;
pub(crate) use relink::{Found, GIVE_UP_AFTER, Links, Relink, Route};

use crate::bridge::{
    AttachOptions, AttachedSession, Bridge, BridgeError, BridgeOptions, ConnectError, Launcher,
    NewSession, RecipeSession, ServerInfo, SessionSummary, StorageReport,
};
use crate::channel::{HostChannels, LocalChannels};
use crate::config::Host;
use crate::install::{InstallError, InstallEvent, InstallOptions};
use crate::releases::{
    ClientRelease, HostSessions, HostSessionsOptions, ReleaseError, UpdateAnswers,
};
use crate::ssh::{ConfigWarning, Passwords, Prompter, SshConfig, SshError};
use crate::system_ssh::{SystemSsh, SystemSshError};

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
    /// The user's ssh_config, read afresh on every connect.
    pub ssh_config: SshConfig,
    /// The Client's Release, installing, bridges and Update answers.
    pub releases: HostSessionsOptions,
    /// How to reconnect.
    pub reconnect: ReconnectPolicy,
    /// Where passwords that worked are remembered for reconnecting.
    /// Default: the Client's one store, [`Passwords::client`].
    pub passwords: Passwords,
    /// Reach the Host through the user's own `ssh` and neno-server's mux
    /// ([`crate::system_ssh`]) instead of the built-in client. Default:
    /// [`SystemSsh::from_env`] (`NENO_SYSTEM_SSH=1`).
    pub system_ssh: Option<SystemSsh>,
}

impl ConnectionOptions {
    /// `ssh_config` and `releases`, with the default reconnect policy and
    /// password store.
    pub fn new(ssh_config: SshConfig, releases: HostSessionsOptions) -> ConnectionOptions {
        ConnectionOptions {
            ssh_config,
            releases,
            reconnect: ReconnectPolicy::default(),
            passwords: Passwords::client(),
            system_ssh: SystemSsh::from_env(),
        }
    }

    /// The current user's ssh_config and Update answers, and the
    /// `neno-server` embedded in this Client, if it was built with one.
    pub fn for_current_user() -> Option<ConnectionOptions> {
        Some(ConnectionOptions::new(
            SshConfig::for_current_user()?,
            HostSessionsOptions {
                client: ClientRelease::current()?,
                install: InstallOptions::default(),
                bridge: BridgeOptions::default(),
                answers: UpdateAnswers::default_path(),
            },
        ))
    }
}

/// How to reach the Local Host (ADR 0019) and stay connected: local
/// `neno-server` processes ([`LocalChannels`]), no SSH.
#[derive(Clone, Debug)]
pub struct LocalHostOptions {
    /// The environment of the neno that reaches the Local Host: the
    /// `neno-server` processes start with it, and its Sessions' shells
    /// start from it without `TERM`, `COLORTERM` and `NENO_*`
    /// ([`Connection::open_local`]).
    pub env: Vec<(OsString, OsString)>,
    /// The Client's Release (installed into this account's releases
    /// directory), installing and bridges. Update answers are never asked
    /// for nor read.
    pub releases: HostSessionsOptions,
    /// How to reconnect.
    pub reconnect: ReconnectPolicy,
}

impl LocalHostOptions {
    /// `releases`, with this process's environment and the default
    /// reconnect policy.
    pub fn new(releases: HostSessionsOptions) -> LocalHostOptions {
        LocalHostOptions {
            env: std::env::vars_os().collect(),
            releases,
            reconnect: ReconnectPolicy::default(),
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
    /// Looking at the Host's `neno-server` Releases, installing the
    /// Client's when that needs no question, and starting a bridge.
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
    /// installing, a Release that isn't what it says). Nothing is tried
    /// until [`Connection::retry`].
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
    served: Option<Served>,
    /// The bridge new Sessions use, as it was when the link came up.
    server: Option<ServerInfo>,
    warnings: Vec<ConfigWarning>,
}

/// What serves the Host's Sessions while the link is up.
#[derive(Clone)]
enum Served {
    /// Over SSH: every Session through the bridge of its own Release.
    Releases {
        sessions: Arc<HostSessions>,
        channels: Arc<dyn HostChannels>,
    },
    /// One bridge, for [`Connection::over`].
    Bridge(Arc<Bridge>),
}

impl Served {
    /// Where Sessions' terminal channels open.
    fn route(&self) -> Route {
        match self {
            Served::Releases { sessions, .. } => Route::Releases(sessions.clone()),
            Served::Bridge(bridge) => Route::Launcher(bridge.launcher().clone()),
        }
    }

    /// The bridge that lists and creates Sessions.
    async fn bridge(&self) -> Result<Arc<Bridge>, ReleaseError> {
        match self {
            Served::Releases { sessions, .. } => sessions.bridge().await,
            Served::Bridge(bridge) => Ok(bridge.clone()),
        }
    }

    /// Waits until the link is known to be gone, and says why.
    async fn closed(&self) -> String {
        match self {
            Served::Releases { channels, .. } => {
                while !channels.is_closed() {
                    tokio::time::sleep(CLOSED_CHECK).await;
                }
                "the link to the Host closed".to_owned()
            }
            Served::Bridge(bridge) => bridge.closed().await,
        }
    }

    /// One heartbeat: Ok if the bridge new Sessions use answered in time,
    /// or there is no bridge to ask.
    async fn heartbeat(&self, timeout: Duration) -> Result<(), ConnectError> {
        let timed_out = || BridgeError::Timeout {
            what: "a heartbeat",
            after: timeout,
        };
        let bridge = match self {
            Served::Releases { sessions, .. } => {
                if sessions.release_for_new_sessions().is_none() {
                    // The Host must be Updated: no bridge to ask.
                    return Ok(());
                }
                // Started again if its control channel closed.
                tokio::time::timeout(timeout, sessions.bridge())
                    .await
                    .map_err(|_| timed_out())??
            }
            Served::Bridge(bridge) => bridge.clone(),
        };
        if bridge.server().has(capability::PING) {
            bridge.ping(timeout).await?;
        }
        Ok(())
    }

    /// Ends the link at once, and every channel on it.
    fn shut_down(&self) {
        match self {
            Served::Releases { channels, .. } => channels.shut_down(),
            Served::Bridge(bridge) => bridge.launcher().shut_down(),
        }
    }
}

enum Command {
    Retry,
    Disconnect(oneshot::Sender<()>),
}

/// How to reach the Host.
enum Dial {
    Ssh(Box<SshDial>),
    /// The Local Host: local processes with this environment.
    Local {
        env: Vec<(OsString, OsString)>,
        releases: Box<HostSessionsOptions>,
    },
    SystemSsh(Box<SystemSshDial>),
    Launcher(Launcher),
}

/// What connecting through the user's own `ssh` needs.
struct SystemSshDial {
    host: Host,
    ssh: SystemSsh,
    releases: HostSessionsOptions,
}

/// What connecting over SSH needs.
struct SshDial {
    host: Host,
    prompter: Arc<dyn Prompter>,
    ssh_config: SshConfig,
    releases: HostSessionsOptions,
    passwords: Passwords,
}

impl Connection {
    /// Starts connecting to `host` in the background, asking `prompter`
    /// whatever needs asking, and keeps the Connection up from then on.
    /// Needs a tokio runtime.
    pub fn open(host: Host, prompter: Arc<dyn Prompter>, options: ConnectionOptions) -> Connection {
        let bridge_options = options.releases.bridge.clone();
        if let Some(ssh) = options.system_ssh {
            let dial = Dial::SystemSsh(Box::new(SystemSshDial {
                host,
                ssh,
                releases: options.releases,
            }));
            return Connection::start(dial, bridge_options, options.reconnect);
        }
        Connection::start(
            Dial::Ssh(Box::new(SshDial {
                host,
                prompter,
                ssh_config: options.ssh_config,
                releases: options.releases,
                passwords: options.passwords,
            })),
            bridge_options,
            options.reconnect,
        )
    }

    /// Starts connecting to the Local Host in the background (ADR 0019),
    /// and keeps the Connection up from then on: no SSH and no login; the
    /// Client's Release is installed into this account's releases
    /// directory if it is missing, and there is never an Update question
    /// ([`HostSessions::open_local`]). Needs a tokio runtime.
    ///
    /// New Sessions start from `options.env` without neno's own variables
    /// ([`session_environment`]), and so do Sessions this Connection
    /// Recovers or Moves: its bridges are told they are the Local Host's
    /// ([`LOCAL_HOST_MARKER`]), and every create, attach and Move carries
    /// that environment ([`BridgeOptions::environment`]).
    pub fn open_local(mut options: LocalHostOptions) -> Connection {
        options.releases.bridge.environment = session_environment(options.env.iter().cloned());
        options
            .env
            .retain(|(name, _)| name.as_os_str() != LOCAL_HOST_MARKER);
        options.env.push((LOCAL_HOST_MARKER.into(), "1".into()));
        let bridge_options = options.releases.bridge.clone();
        Connection::start(
            Dial::Local {
                env: options.env,
                releases: Box::new(options.releases),
            },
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

    /// The Host's Sessions across its Releases while connected over SSH:
    /// the Update decision and the Update itself, Releases and
    /// availability. Sessions attached through it directly don't attach
    /// again by themselves; use [`Connection::attach`] for that.
    pub fn sessions(&self) -> Option<Arc<HostSessions>> {
        match self.current().served.as_ref()? {
            Served::Releases { sessions, .. } => Some(sessions.clone()),
            Served::Bridge(_) => None,
        }
    }

    /// The bridge new Sessions use, as it was when the link came up: its
    /// Release, protocol revision and capabilities. `None` while not
    /// connected, or while the Host must be Updated.
    pub fn server(&self) -> Option<ServerInfo> {
        self.current().server.clone()
    }

    /// The ssh_config directives the last connect couldn't honour; show
    /// them to the user.
    pub fn warnings(&self) -> Vec<ConfigWarning> {
        self.current().warnings.clone()
    }

    /// The bridge new Sessions use, on the current link (started again if
    /// its control channel closed): its launcher opens transfer channels on
    /// the same channels. After a reconnect it is another bridge.
    pub async fn bridge(&self) -> Result<Arc<Bridge>, ReleaseError> {
        self.served()?.bridge().await
    }

    /// How much storage neno uses on the Host: see
    /// [`Bridge::check_storage`].
    pub async fn check_storage(&self) -> Result<StorageReport, ReleaseError> {
        Ok(self.served()?.bridge().await?.check_storage().await?)
    }

    /// The Sessions that didn't survive while the Host kept running, with
    /// what `neno-server doctor` finds there: see
    /// [`HostSessions::logout_report`].
    pub async fn logout_report(
        &self,
    ) -> Result<Option<crate::diagnostics::LogoutReport>, ReleaseError> {
        match self.served()? {
            Served::Releases { sessions, .. } => sessions.logout_report().await,
            Served::Bridge(bridge) => Ok(bridge.logout_report().await?),
        }
    }

    /// Every Session on the Host, whatever its Release: see
    /// [`HostSessions::list_sessions`].
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>, ReleaseError> {
        match self.served()? {
            Served::Releases { sessions, .. } => sessions.list_sessions().await,
            Served::Bridge(bridge) => Ok(bridge.list_sessions().await?),
        }
    }

    /// Starts a Session on the Release new Sessions use.
    pub async fn create_session(&self, new: &NewSession) -> Result<SessionSummary, ReleaseError> {
        match self.served()? {
            Served::Releases { sessions, .. } => sessions.create_session(new).await,
            Served::Bridge(bridge) => Ok(bridge.create_session(new).await?),
        }
    }

    /// The Session of a Recipe's Tab: found, else created on the Release
    /// new Sessions use (see [`Bridge::open_recipe_session`]).
    pub async fn open_recipe_session(
        &self,
        new: &NewSession,
    ) -> Result<RecipeSession, ReleaseError> {
        match self.served()? {
            Served::Releases { sessions, .. } => sessions.open_recipe_session(new).await,
            Served::Bridge(bridge) => Ok(bridge.open_recipe_session(new).await?),
        }
    }

    /// Names a Session, or removes its name (`""`).
    pub async fn rename_session(&self, session_id: &str, name: &str) -> Result<(), ReleaseError> {
        match self.served()? {
            Served::Releases { sessions, .. } => sessions.rename_session(session_id, name).await,
            Served::Bridge(bridge) => Ok(bridge.rename_session(session_id, name).await?),
        }
    }

    /// Terminates a Session.
    pub async fn terminate_session(&self, session_id: &str) -> Result<(), ReleaseError> {
        match self.served()? {
            Served::Releases { sessions, .. } => sessions.terminate_session(session_id).await,
            Served::Bridge(bridge) => Ok(bridge.terminate_session(session_id).await?),
        }
    }

    /// Attaches a Session through the bridge of its own Release (see
    /// [`HostSessions::attach`]); it then attaches again by itself whenever
    /// its channel drops, until it is detached, Ends, or the Connection is
    /// disconnected.
    pub async fn attach(
        &self,
        session_id: &str,
        options: AttachOptions,
    ) -> Result<AttachedSession, ReleaseError> {
        let mut session = match self.served()? {
            Served::Releases { sessions, .. } => sessions.attach(session_id, options).await?,
            Served::Bridge(bridge) => bridge.attach(session_id, options).await?,
        };
        session.set_relink(self.relink());
        Ok(session)
    }

    /// Attaches `session` again after it was detached or closed (see
    /// [`HostSessions::reattach`]); it attaches again by itself from then
    /// on.
    pub async fn reattach(&self, session: &mut AttachedSession) -> Result<(), ReleaseError> {
        let served = self.served()?;
        if !session.has_relink() {
            session.set_relink(self.relink());
        }
        match served {
            Served::Releases { sessions, .. } => sessions.reattach(session).await,
            Served::Bridge(bridge) => Ok(bridge.reattach(session).await?),
        }
    }

    fn relink(&self) -> Relink {
        Relink::new(
            self.shared().links.subscribe(),
            self.shared().policy.clone(),
            self.shared().bridge_options.storage_quota,
        )
    }

    fn current(&self) -> MutexGuard<'_, Current> {
        self.shared().current()
    }

    /// What serves the Sessions, while connected.
    fn served(&self) -> Result<Served, ReleaseError> {
        self.current().served.clone().ok_or_else(|| {
            BridgeError::NotConnected {
                state: self.state().to_string(),
            }
            .into()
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
            current.served = Some(up.served.clone());
            current.server.clone_from(&up.server);
            current.warnings.clone_from(&up.warnings);
        }
        self.set_state(ConnectionState::Connected);
        self.links.send_replace(Links::Up {
            epoch,
            route: up.served.route(),
        });
    }

    /// Forgets what served the Sessions.
    fn forget(&self) {
        let mut current = self.current();
        current.served = None;
        current.server = None;
    }

    /// The link is down; it may come back.
    fn down(&self) {
        self.forget();
        self.links.send_replace(Links::Down);
    }

    /// Closed for good.
    fn stop(&self, done: Option<oneshot::Sender<()>>) {
        self.forget();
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
    served: Served,
    server: Option<ServerInfo>,
    warnings: Vec<ConfigWarning>,
}

/// How a phase of the supervisor ended.
enum Outcome {
    /// Connected, then the link dropped (or a dial failed): why.
    Dropped(Box<ConnectError>),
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
    // Reconnects in a row that reached the Host but failed there.
    let mut failed_on_host = 0;
    loop {
        shared.set_state(ConnectionState::Connecting);
        let error = match dial_phase(&shared, &dial, &mut commands).await {
            Ok(up) => {
                ever_connected = true;
                failed_on_host = 0;
                backoff.reset();
                epoch += 1;
                shared.up(&up, epoch);
                let outcome = connected_phase(&shared, &up.served, &mut commands).await;
                // Whatever is left of the link goes, and every channel on
                // it: Sessions attach again over the next one.
                up.served.shut_down();
                shared.down();
                match outcome {
                    Outcome::Dropped(error) => *error,
                    Outcome::Stop(done) => return shared.stop(done),
                }
            }
            Err(Outcome::Dropped(error)) => {
                if reached_the_host(&error) {
                    failed_on_host += 1;
                } else {
                    failed_on_host = 0;
                }
                *error
            }
            Err(Outcome::Stop(done)) => return shared.stop(done),
        };
        let error = Arc::new(error);
        let waiting = match classify(&error) {
            // The Host answers, but its bridge keeps failing the same way
            // (it hangs, or closes at once): retrying won't help.
            Kind::Transient if failed_on_host >= GIVE_UP_AFTER => {
                shared.set_state(ConnectionState::Failed { error });
                None
            }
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
    shared: &Arc<Shared>,
    dial: &Dial,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> Result<Up, Outcome> {
    let attempt = dial_once(shared, dial);
    tokio::pin!(attempt);
    loop {
        tokio::select! {
            result = &mut attempt => return result.map_err(|error| Outcome::Dropped(Box::new(error))),
            command = commands.recv() => match command {
                Some(Command::Retry) => {}
                Some(Command::Disconnect(done)) => return Err(Outcome::Stop(Some(done))),
                None => return Err(Outcome::Stop(None)),
            },
        }
    }
}

async fn dial_once(shared: &Arc<Shared>, dial: &Dial) -> Result<Up, ConnectError> {
    match dial {
        Dial::Ssh(dial) => {
            let SshDial {
                host,
                prompter,
                ssh_config,
                releases,
                passwords,
            } = &**dial;
            // ssh_config is read afresh every time: the user may have fixed
            // it since.
            let mut resolved = host.resolve(ssh_config)?;
            resolved.target.passwords = passwords.clone();
            let ssh = crate::ssh::connect_reporting(&resolved.target, prompter.clone(), &|| {
                shared.set_state(ConnectionState::Authenticating);
            })
            .await?;
            shared.set_state(ConnectionState::Installing);
            let channels: Arc<dyn HostChannels> = Arc::new(ssh);
            let sessions =
                HostSessions::open(channels.clone(), &host.name, releases.clone()).await?;
            releases_up(sessions, channels, resolved.warnings).await
        }
        Dial::Local { env, releases } => {
            // Installing only once the Release turns out to be missing:
            // otherwise connecting is only starting a bridge.
            let mut releases = (**releases).clone();
            let on_event = releases.install.on_event.take();
            let installing = shared.clone();
            releases.install.on_event = Some(Arc::new(move |event: &InstallEvent| {
                if matches!(
                    event,
                    InstallEvent::WaitingForLock(_) | InstallEvent::Uploading { .. }
                ) {
                    installing.state.send_if_modified(|state| {
                        let connecting = matches!(state, ConnectionState::Connecting);
                        if connecting {
                            *state = ConnectionState::Installing;
                        }
                        connecting
                    });
                }
                if let Some(on_event) = &on_event {
                    on_event(event);
                }
            }));
            // Fresh channels each time: shutting them down is for good.
            let channels: Arc<dyn HostChannels> = Arc::new(LocalChannels::new(env.clone()));
            let sessions = HostSessions::open_local(channels.clone(), releases).await?;
            releases_up(sessions, channels, Vec::new()).await
        }
        Dial::SystemSsh(dial) => {
            let SystemSshDial {
                host,
                ssh,
                releases,
            } = &**dial;
            // Installing is the bootstrap's (ticket 05): here the mux runs
            // from the Client's own Release, so it is installed already.
            let channels = ssh.connect(host, releases.client.release_id()).await?;
            let hello = channels.hello().clone();
            if hello.release_id != releases.client.release_id() {
                return Err(ReleaseError::WrongRelease {
                    expected: releases.client.release_id().to_owned(),
                    reported: hello.release_id,
                }
                .into());
            }
            let channels: Arc<dyn HostChannels> = Arc::new(channels);
            let sessions = HostSessions::open_installed(
                channels.clone(),
                &host.name,
                releases.clone(),
                &hello,
            )
            .await?;
            let server = match sessions.release_for_new_sessions() {
                Some(_) => Some(sessions.bridge().await?.server().clone()),
                None => None,
            };
            Ok(Up {
                served: Served::Releases {
                    sessions: Arc::new(sessions),
                    channels,
                },
                server,
                warnings: Vec::new(),
            })
        }
        Dial::Launcher(launcher) => {
            let bridge = Bridge::start(launcher.clone(), shared.bridge_options.clone()).await?;
            Ok(Up {
                server: Some(bridge.server().clone()),
                served: Served::Bridge(Arc::new(bridge)),
                warnings: Vec::new(),
            })
        }
    }
}

/// The link is up once the Host's Releases are: its Sessions are served
/// through them.
async fn releases_up(
    sessions: HostSessions,
    channels: Arc<dyn HostChannels>,
    warnings: Vec<ConfigWarning>,
) -> Result<Up, ConnectError> {
    let server = match sessions.release_for_new_sessions() {
        Some(_) => Some(sessions.bridge().await?.server().clone()),
        None => None,
    };
    Ok(Up {
        served: Served::Releases {
            sessions: Arc::new(sessions),
            channels,
        },
        server,
        warnings,
    })
}

/// How often a Connection over SSH looks whether the SSH connection
/// closed (its keepalives failed, or the Host closed it).
const CLOSED_CHECK: Duration = Duration::from_millis(500);

/// Watches a connected link: heartbeats, and the link closing.
async fn connected_phase(
    shared: &Shared,
    served: &Served,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> Outcome {
    let policy = &shared.policy;
    let heartbeats = async {
        loop {
            tokio::time::sleep(policy.heartbeat_interval).await;
            if let Err(error) = served.heartbeat(policy.heartbeat_timeout).await {
                return error;
            }
        }
    };
    let closed = served.closed();
    tokio::pin!(heartbeats, closed);
    loop {
        tokio::select! {
            error = &mut heartbeats => return Outcome::Dropped(Box::new(error)),
            reason = &mut closed => {
                return Outcome::Dropped(Box::new(BridgeError::Closed { reason }.into()));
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
        // The network, the Host or a gateway may come back. A login `ssh`
        // refused is retried too for now: telling it apart from a dropped
        // link is ticket 04's (system-ssh), with prompts through askpass.
        // A missing `setsid` or `ssh` won't come back by retrying.
        ConnectError::SystemSsh(SystemSshError::NoSetsid | SystemSshError::Start { .. }) => {
            Kind::Permanent
        }
        ConnectError::SystemSsh(_) => Kind::Transient,
        ConnectError::Install(error) => classify_install(error),
        ConnectError::Bridge(error) => classify_bridge(error),
        ConnectError::Release(error) => match error {
            ReleaseError::Install(error) => classify_install(error),
            ReleaseError::Bridge(error) => classify_bridge(error),
            _ => Kind::Permanent,
        },
    }
}

/// Whether connecting got as far as the Host's `neno-server` before it
/// failed, so the network isn't what failed.
fn reached_the_host(error: &ConnectError) -> bool {
    match error {
        ConnectError::Bridge(_) => true,
        ConnectError::Install(error) | ConnectError::Release(ReleaseError::Install(error)) => {
            !matches!(error, InstallError::Channel(_))
        }
        ConnectError::Release(ReleaseError::Bridge(_)) => true,
        _ => false,
    }
}

fn classify_install(error: &InstallError) -> Kind {
    match error {
        InstallError::Channel(_)
        | InstallError::TimedOut { .. }
        | InstallError::UploadIncomplete { .. }
        | InstallError::InstallBusy { .. } => Kind::Transient,
        _ => Kind::Permanent,
    }
}

fn classify_bridge(error: &BridgeError) -> Kind {
    match error {
        BridgeError::Launch(_) | BridgeError::Closed { .. } | BridgeError::Timeout { .. } => {
            Kind::Transient
        }
        _ => Kind::Permanent,
    }
}

fn classify_ssh(error: &SshError) -> Kind {
    match error {
        SshError::Connect { .. } | SshError::Timeout { .. } | SshError::Ssh(_) => Kind::Transient,
        SshError::AuthenticationFailed { .. } => Kind::Login,
        _ => Kind::Permanent,
    }
}
