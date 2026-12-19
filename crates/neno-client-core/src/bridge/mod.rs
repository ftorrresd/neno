//! Sessions on a Host, through `neno-server bridge`: the API the GUI, and
//! everything else above the client core, drives.
//!
//! ```text
//! connect(host) ──► Bridge ──► list_sessions / create_session / rename / terminate
//!   ssh_config,       │
//!   SSH login,        └──► attach(session) ──► AttachedSession
//!   install                                    replica terminal, Control,
//!                                              input, resize, presentation
//!                                              facts, events, detach
//! ```
//!
//! - [`connect`] resolves a [`Host`] through ssh_config, logs in over SSH,
//!   makes sure the Client's own `neno-server` Release is installed, and
//!   starts a [`Bridge`] on it.
//! - A [`Bridge`] holds a [`Launcher`] over the Host's
//!   [`crate::channel::HostChannels`] and a **control channel**: a
//!   channel running `neno-server bridge --stdio`, which
//!   lists, creates, renames and terminates Sessions and reports storage.
//!   Requests may run concurrently. When it starts, it exchanges `Hello`
//!   (Release identity and capabilities, see [`ServerInfo`]) and asks how
//!   much storage neno uses on the Host ([`Bridge::storage`]).
//! - [`Bridge::attach`] opens a **terminal channel** for one Session: a
//!   channel of its own on the same `HostChannels`, with its own bridge
//!   process, so a busy Session never delays the control channel or other
//!   Sessions. An Interrupted Session is Recovered on the way. The
//!   [`AttachedSession`] keeps a libghostty-vt replica of the Session's
//!   terminal, fed the same bytes as the worker's, and the Client's side of
//!   Control.
//!
//! Every call needs a tokio runtime with the time and I/O drivers: the
//! channels run in tasks of their own. Nothing here reconnects; a dropped
//! link closes the Bridge and every terminal channel, and attaching again
//! over a new Bridge catches up ([`Bridge::reattach`]).
//! [`crate::connection::Connection`] does that by itself.
//!
//! The protocol is described in `neno_proto` ("The bridge"); the server
//! side is `neno-server`'s `bridge` module.

mod client;
mod error;
pub(crate) mod link;
mod session;

use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use neno_proto::environment::EnvVar;
use neno_proto::{
    Body, CreateSession, Diagnose, Envelope, GetStorage, Hello, ListSessions, MoveSession,
    OpenRecipeSession, PROTOCOL_REVISION, Ping, RemoveUnusedReleases, RenameSession, Terminate,
    capability,
};
use tokio::sync::{mpsc, oneshot, watch};

pub use client::ClientIdentity;
pub use error::{BridgeError, ConnectError};
pub use link::{ActivityHandler, Launcher};
pub use neno_proto::{Alert, CommandFailed, RecipeLink};
pub use session::{AttachOptions, AttachedSession, InputError, SessionEvent};
pub(crate) use session::{Channel, open_channel};

use crate::config::Host;
use crate::diagnostics::{self, Finding, LogoutReport};
use crate::install::{InstallOptions, InstalledRelease, ServerRelease, ensure_installed};
use crate::ssh::{ConfigWarning, Prompter, SshConfig};
use link::{Incoming, Link};

/// The total storage quota a bridge enforces unless told otherwise: 2 GiB.
pub const DEFAULT_STORAGE_QUOTA: u64 = 2 * 1024 * 1024 * 1024;

/// How to run bridges.
#[derive(Clone, Debug)]
pub struct BridgeOptions {
    /// Who this Client is. Default: [`ClientIdentity::process`].
    pub client: ClientIdentity,
    /// The total storage quota on the Host: the bridge refuses new Sessions
    /// while neno's saved state there takes more. Default:
    /// [`DEFAULT_STORAGE_QUOTA`].
    pub storage_quota: u64,
    /// How long any request may wait for its answer. Recovering a Session
    /// and terminating one take a few seconds. Default: 60 s.
    pub request_timeout: Duration,
    /// The environment new, Recovered and Moved Sessions' shells start
    /// from: the Local Host's
    /// ([`neno_proto::environment::session_environment`]); empty for any
    /// other Host, whose Sessions keep the environment sshd gives them.
    /// Every attach carries it, since the Client can't tell whether the
    /// Session's worker still runs (a running worker ignores it; ADR
    /// 0019). Default: empty.
    pub environment: Vec<EnvVar>,
}

impl Default for BridgeOptions {
    fn default() -> BridgeOptions {
        BridgeOptions {
            client: ClientIdentity::process(),
            storage_quota: DEFAULT_STORAGE_QUOTA,
            request_timeout: Duration::from_secs(60),
            environment: Vec::new(),
        }
    }
}

/// The `neno-server` Release a bridge belongs to, from its `Hello`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerInfo {
    /// Its Release ID.
    pub release_id: String,
    /// The bridge protocol revision it speaks.
    pub protocol_revision: u32,
    /// What it offers (`neno_proto::capability`).
    pub capabilities: Vec<String>,
    /// The libghostty-vt snapshot format its workers write.
    pub snapshot_format: String,
}

impl ServerInfo {
    /// Whether it offers `capability`.
    pub fn has(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }
}

/// How much storage neno's saved state takes on the Host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageReport {
    /// Bytes used by every Session's saved state and by Drops.
    pub used: u64,
    /// The total quota in bytes.
    pub quota: u64,
}

impl StorageReport {
    /// Whether the Host is over its quota, so new Sessions are refused.
    pub fn is_full(&self) -> bool {
        self.used > self.quota
    }
}

/// A Session's lifecycle state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionState {
    /// Its shell runs. With nothing attached it is detached, not Ended.
    Running,
    /// Its shell is gone but its saved state is there; attaching Recovers
    /// it.
    Interrupted,
    /// A state this Client doesn't know (from a newer `neno-server`).
    Unknown,
}

/// One Session on the Host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    /// Its ID.
    pub session_id: String,
    /// Its name, if it has one.
    pub name: Option<String>,
    /// Its lifecycle state.
    pub state: SessionState,
    /// The Release that runs (or ran) it.
    pub release_id: String,
    /// The shell's working directory on the Host, as last known.
    pub cwd: Option<PathBuf>,
    /// How many connections are attached, when its worker said.
    pub attachers: Option<u32>,
    /// When it was created, in seconds since the Unix epoch.
    pub created_at: u64,
    /// What Interrupted it, when it is Interrupted and the Host's
    /// `neno-server` says (capability `doctor`).
    pub interruption: Option<Interruption>,
    /// The Recipe and Tab that created it, if one did.
    pub recipe: Option<RecipeLink>,
    /// The Alerts it raised while nothing was attached, oldest first. The
    /// next attach gets them as [`SessionEvent::Alert`]s.
    pub alerts: Vec<Alert>,
    /// When something last attached to it, in seconds since the Unix
    /// epoch; `None` if nothing ever did.
    pub attached_at: Option<u64>,
    /// Whether its shell waits at its prompt now, as its shell integration
    /// reported and with nothing it started in the terminal's foreground.
    /// `false` while a program runs, and also when the Host can't tell: a
    /// shell without an integration, an Interrupted Session, an older
    /// `neno-server`.
    pub at_prompt: bool,
}

/// What Interrupted a Session: how its worker stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interruption {
    /// The Host rebooted.
    Reboot,
    /// SIGTERM stopped its worker while the Host kept running: someone did,
    /// or a host policy that ends processes at logout. `at` is when, in
    /// seconds since the Unix epoch.
    Stopped {
        /// When, if the server said.
        at: Option<u64>,
    },
    /// Its worker died without a word while the Host kept running (SIGKILL,
    /// running out of memory, or a crash).
    Killed,
}

impl Interruption {
    /// Whether the Host kept running: the Session didn't survive something
    /// other than a reboot, such as a logout.
    pub fn host_kept_running(self) -> bool {
        !matches!(self, Interruption::Reboot)
    }
}

impl From<Box<neno_proto::SessionSummary>> for SessionSummary {
    fn from(summary: Box<neno_proto::SessionSummary>) -> SessionSummary {
        (*summary).into()
    }
}

impl From<neno_proto::SessionSummary> for SessionSummary {
    fn from(summary: neno_proto::SessionSummary) -> SessionSummary {
        let state = match summary.state() {
            neno_proto::SessionState::Running => SessionState::Running,
            neno_proto::SessionState::Interrupted => SessionState::Interrupted,
            neno_proto::SessionState::Unspecified => SessionState::Unknown,
        };
        let interruption = match summary.interruption() {
            neno_proto::Interruption::Unspecified => None,
            neno_proto::Interruption::Reboot => Some(Interruption::Reboot),
            neno_proto::Interruption::Stopped => Some(Interruption::Stopped {
                at: summary.stopped_at,
            }),
            neno_proto::Interruption::Killed => Some(Interruption::Killed),
        };
        SessionSummary {
            interruption,
            session_id: summary.session_id,
            name: Some(summary.name).filter(|name| !name.is_empty()),
            state,
            release_id: summary.release_id,
            cwd: Some(PathBuf::from(OsStr::from_bytes(&summary.cwd)))
                .filter(|cwd| !cwd.as_os_str().is_empty()),
            attachers: summary.attachers,
            created_at: summary.created_at,
            recipe: summary.recipe,
            alerts: summary.alerts,
            attached_at: summary.attached_at,
            at_prompt: summary.at_prompt,
        }
    }
}

/// A new Session's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSession {
    /// Width in cells until something attaches.
    pub cols: u16,
    /// Height in cells until something attaches.
    pub rows: u16,
    /// Its name, if it has one.
    pub name: Option<String>,
    /// Where its shell starts, as written: `~` is the home directory on the
    /// Host, and a relative path starts there. `None`: the home directory.
    /// If the Host has no such directory, the shell starts in the home
    /// directory, the Session's screen says so, and no command is typed.
    pub directory: Option<PathBuf>,
    /// Commands the Host types into the new shell, one at a time, each at
    /// a prompt once the one before it succeeded; a command that fails
    /// stops the rest and raises an [`Alert`]. They run whether or not
    /// anything is attached. None may be blank or hold a control
    /// character. A shell other than bash or zsh gets them listed on its
    /// screen instead.
    pub commands: Vec<String>,
    /// The Recipe and Tab that create the Session, recorded in its
    /// metadata ([`SessionSummary::recipe`]).
    pub recipe: Option<RecipeLink>,
}

impl Default for NewSession {
    fn default() -> NewSession {
        NewSession {
            cols: 80,
            rows: 24,
            name: None,
            directory: None,
            commands: Vec::new(),
            recipe: None,
        }
    }
}

/// The Session of a Recipe's Tab: see [`Bridge::open_recipe_session`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeSession {
    /// The Session: running, or Interrupted (attaching Recovers it).
    pub session: SessionSummary,
    /// Whether it was created now, so that the Host types its commands;
    /// `false` when it was there already, and nothing runs in it.
    pub created: bool,
}

/// A request for the control channel's task, and where its reply goes.
struct Request {
    body: Body,
    reply: oneshot::Sender<Result<Body, BridgeError>>,
}

/// The Host's bridge: its control channel, and the means to open terminal
/// channels. See the [module docs](self).
pub struct Bridge {
    launcher: Launcher,
    options: BridgeOptions,
    server: ServerInfo,
    storage: Option<StorageReport>,
    requests: mpsc::Sender<Request>,
    /// Set once the control channel has ended.
    ended: watch::Receiver<Option<String>>,
}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bridge")
            .field("launcher", &self.launcher)
            .field("server", &self.server)
            .field("storage", &self.storage)
            .finish_non_exhaustive()
    }
}

/// What [`connect`] set up.
#[derive(Debug)]
pub struct Connected {
    /// The running bridge.
    pub bridge: Bridge,
    /// The Release it runs, and what installing it did.
    pub installed: InstalledRelease,
    /// ssh_config directives that apply to the Host but that neno doesn't
    /// honour; show them to the user.
    pub warnings: Vec<ConfigWarning>,
}

/// How to connect to a Host.
#[derive(Clone, Debug)]
pub struct ConnectOptions {
    /// The user's ssh_config, read afresh on every connect.
    pub ssh_config: SshConfig,
    /// The Release to install and run: the Client's own.
    pub release: ServerRelease,
    /// How to install it.
    pub install: InstallOptions,
    /// How to run the bridge.
    pub bridge: BridgeOptions,
}

impl ConnectOptions {
    /// The current user's ssh_config and the `neno-server` embedded in this
    /// Client, if it was built with one.
    pub fn for_current_user() -> Option<ConnectOptions> {
        Some(ConnectOptions {
            ssh_config: SshConfig::for_current_user()?,
            release: ServerRelease::embedded()?,
            install: InstallOptions::default(),
            bridge: BridgeOptions::default(),
        })
    }
}

/// Connects to `host`: resolves it through ssh_config, logs in (asking
/// `prompter` whatever needs asking), installs the Client's `neno-server`
/// Release if needed, and starts its bridge.
pub async fn connect(
    host: &Host,
    prompter: Arc<dyn Prompter>,
    options: &ConnectOptions,
) -> Result<Connected, ConnectError> {
    let resolved = host.resolve(&options.ssh_config)?;
    let connection = crate::ssh::connect(&resolved.target, prompter).await?;
    let installed = ensure_installed(&connection, &options.release, &options.install).await?;
    let launcher = Launcher::Host {
        channels: Arc::new(connection),
        release_id: installed.release_id.clone(),
        server_path: installed.server_path.clone(),
    };
    let bridge = Bridge::start(launcher, options.bridge.clone()).await?;
    Ok(Connected {
        bridge,
        installed,
        warnings: resolved.warnings,
    })
}

impl Bridge {
    /// Starts a bridge through `launcher` and opens its control channel:
    /// `Hello`, then a storage check.
    pub async fn start(launcher: Launcher, options: BridgeOptions) -> Result<Bridge, BridgeError> {
        let link = launcher.launch(options.storage_quota, None).await?;
        let (requests, requests_rx) = mpsc::channel(64);
        let (ended_tx, ended) = watch::channel(None);
        tokio::spawn(serve_control(link, requests_rx, ended_tx));
        let mut bridge = Bridge {
            launcher,
            server: ServerInfo {
                release_id: String::new(),
                protocol_revision: 0,
                capabilities: Vec::new(),
                snapshot_format: String::new(),
            },
            options,
            storage: None,
            requests,
            ended,
        };
        let hello = match bridge.request("hello", Body::Hello(client_hello())).await? {
            Body::Hello(hello) => hello,
            other => return Err(unexpected("Hello", &other)),
        };
        bridge.server = ServerInfo {
            release_id: hello.release_id,
            protocol_revision: hello.protocol_revision,
            capabilities: hello.capabilities,
            snapshot_format: hello.snapshot_format,
        };
        let missing: Vec<String> = [capability::SESSIONS, capability::ATTACH]
            .into_iter()
            .filter(|capability| !bridge.server.has(capability))
            .map(str::to_owned)
            .collect();
        if !missing.is_empty() {
            return Err(BridgeError::Unsupported {
                release_id: bridge.server.release_id.clone(),
                missing,
            });
        }
        if bridge.server.has(capability::STORAGE) {
            bridge.storage = Some(bridge.check_storage().await?);
        }
        Ok(bridge)
    }

    /// The Release this bridge belongs to.
    pub fn server(&self) -> &ServerInfo {
        &self.server
    }

    /// How much storage neno used on the Host when the bridge started.
    /// `None` if the server doesn't report it.
    pub fn storage(&self) -> Option<StorageReport> {
        self.storage
    }

    /// How this bridge starts processes on the Host: give it to
    /// [`crate::transfer::Transfers::new`] for the Host's Transfer queue.
    pub fn launcher(&self) -> &Launcher {
        &self.launcher
    }

    /// The options this bridge runs with.
    pub fn options(&self) -> &BridgeOptions {
        &self.options
    }

    /// The Client's heartbeat: sends `Ping` and waits up to `timeout` for
    /// the `Pong`. Only for bridges that offer `capability::PING`.
    pub async fn ping(&self, timeout: Duration) -> Result<(), BridgeError> {
        let timed_out = BridgeError::Timeout {
            what: "a heartbeat",
            after: timeout,
        };
        match tokio::time::timeout(timeout, self.request("a heartbeat", Body::Ping(Ping {}))).await
        {
            Err(_) => Err(timed_out),
            Ok(Ok(Body::Pong(_))) => Ok(()),
            Ok(Ok(other)) => Err(unexpected("Pong", &other)),
            Ok(Err(error)) => Err(error),
        }
    }

    /// Whether the control channel has closed: the link dropped or the
    /// bridge failed. Nothing more can be asked; start a new Bridge.
    pub fn is_closed(&self) -> bool {
        self.ended.borrow().is_some()
    }

    /// Waits until the control channel closes, and says why.
    pub async fn closed(&self) -> String {
        let mut ended = self.ended.clone();
        match ended.wait_for(Option::is_some).await {
            Ok(reason) => reason.clone().unwrap_or_default(),
            Err(_) => "the bridge is gone".to_owned(),
        }
    }

    /// Asks again how much storage neno uses on the Host.
    pub async fn check_storage(&self) -> Result<StorageReport, BridgeError> {
        match self
            .request("a storage check", Body::GetStorage(GetStorage {}))
            .await?
        {
            Body::Storage(storage) => Ok(StorageReport {
                used: storage.used,
                quota: storage.quota,
            }),
            other => Err(unexpected("Storage", &other)),
        }
    }

    /// What this bridge is asked to create for `new`, with the environment
    /// of [`BridgeOptions::environment`].
    fn create_request(&self, new: &NewSession) -> CreateSession {
        CreateSession {
            environment: self.options.environment.clone(),
            ..create_message(new)
        }
    }

    /// Every Session on the Host (on the machine the Host's SSH login
    /// reaches), oldest first.
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>, BridgeError> {
        match self
            .request("the Session list", Body::ListSessions(ListSessions {}))
            .await?
        {
            Body::SessionList(list) => Ok(list.sessions.into_iter().map(Into::into).collect()),
            other => Err(unexpected("SessionList", &other)),
        }
    }

    /// Starts a new Session running the user's login shell, in its starting
    /// directory, and has the Host type its commands (see [`NewSession`]).
    /// It runs detached until something attaches. Refused with
    /// `StorageFull` while the Host is over its storage quota, and with
    /// `InvalidArgument` for a blank command or one with a control
    /// character, or invalid Recipe or Tab names.
    pub async fn create_session(&self, new: &NewSession) -> Result<SessionSummary, BridgeError> {
        let body = Body::CreateSession(self.create_request(new));
        match self.request("a new Session", body).await? {
            Body::SessionCreated(created) => created
                .session
                .map(Into::into)
                .ok_or_else(|| BridgeError::Protocol("SessionCreated without a Session".into())),
            other => Err(unexpected("SessionCreated", &other)),
        }
    }

    /// The Session of the Recipe Tab `new.recipe` names (ADR 0017): the one
    /// on the Host that records that Recipe and Tab (the most recently
    /// attached, if there are several), else a Session created as `new`
    /// says. The Host decides under a lock for that Recipe and Tab, so two
    /// Clients asking at once get one Session. Refused with
    /// `InvalidArgument` without `new.recipe`.
    pub async fn open_recipe_session(
        &self,
        new: &NewSession,
    ) -> Result<RecipeSession, BridgeError> {
        let body = Body::OpenRecipeSession(OpenRecipeSession {
            create: Some(self.create_request(new)),
        });
        match self.request("a Recipe's Session", body).await? {
            Body::RecipeSessionOpened(opened) => Ok(RecipeSession {
                session: opened.session.map(Into::into).ok_or_else(|| {
                    BridgeError::Protocol("RecipeSessionOpened without a Session".into())
                })?,
                created: opened.created,
            }),
            other => Err(unexpected("RecipeSessionOpened", &other)),
        }
    }

    /// Names a Session, or removes its name (`""`). Every Client attached
    /// to it hears of the new name. Only a running Session can be renamed.
    pub async fn rename_session(&self, session_id: &str, name: &str) -> Result<(), BridgeError> {
        let body = Body::RenameSession(RenameSession {
            name: name.to_owned(),
            session_id: session_id.to_owned(),
        });
        match self.request("a rename", body).await? {
            Body::SessionInfo(_) => Ok(()),
            other => Err(unexpected("SessionInfo", &other)),
        }
    }

    /// Terminates a Session: its shell and every program in it are ended,
    /// and its saved state is deleted. Returns once it has Ended.
    pub async fn terminate_session(&self, session_id: &str) -> Result<(), BridgeError> {
        let body = Body::Terminate(Terminate {
            session_id: session_id.to_owned(),
        });
        match self.request("Terminate", body).await? {
            Body::SessionEnded(_) => Ok(()),
            other => Err(unexpected("SessionEnded", &other)),
        }
    }

    /// Deletes the installed Releases older than this bridge's that no
    /// Session uses any more (ADR 0009), and returns their IDs. A server
    /// without the `releases` capability deletes nothing: `Ok` and empty.
    pub async fn remove_unused_releases(&self) -> Result<Vec<String>, BridgeError> {
        if !self.server.has(capability::RELEASES) {
            return Ok(Vec::new());
        }
        let body = Body::RemoveUnusedReleases(RemoveUnusedReleases {});
        match self.request("a clean-up of Releases", body).await? {
            Body::ReleasesRemoved(removed) => Ok(removed.release_ids),
            other => Err(unexpected("ReleasesRemoved", &other)),
        }
    }

    /// Moves a Session of an older Release onto this bridge's Release
    /// (ADR 0009): ends the programs running in it and Recovers it here
    /// with its screen, scrollback, working directory and history. Only
    /// call this once the user has confirmed (see
    /// [`crate::releases::HostSessions::move_session`]). Returns the Session
    /// as it is now. Clients attached to it see their connection close, as
    /// after a shutdown. Refused with `InvalidArgument` if it runs on this
    /// Release already, or a newer one; [`BridgeError::Unsupported`] if the
    /// bridge can't Move Sessions (Releases before this one).
    pub async fn move_session(&self, session_id: &str) -> Result<SessionSummary, BridgeError> {
        if !self.server.has(capability::MOVE) {
            return Err(BridgeError::Unsupported {
                release_id: self.server.release_id.clone(),
                missing: vec![capability::MOVE.to_owned()],
            });
        }
        let body = Body::MoveSession(MoveSession {
            session_id: session_id.to_owned(),
            environment: self.options.environment.clone(),
        });
        match self.request("a Move", body).await? {
            Body::SessionMoved(moved) => moved
                .session
                .map(Into::into)
                .ok_or_else(|| BridgeError::Protocol("SessionMoved without a Session".into())),
            other => Err(unexpected("SessionMoved", &other)),
        }
    }

    /// What `neno-server doctor` finds on the Host: a noexec or full home,
    /// a missing `XDG_RUNTIME_DIR`, host policies that end processes at
    /// logout, and so on (see [`diagnostics`]). Refused with
    /// [`BridgeError::Unsupported`] by a server without the `doctor`
    /// capability.
    pub async fn diagnose(&self) -> Result<Vec<Finding>, BridgeError> {
        if !self.server.has(capability::DOCTOR) {
            return Err(BridgeError::Unsupported {
                release_id: self.server.release_id.clone(),
                missing: vec![capability::DOCTOR.to_owned()],
            });
        }
        match self
            .request("a diagnosis", Body::Diagnose(Diagnose {}))
            .await?
        {
            Body::Diagnosis(diagnosis) => {
                Ok(diagnosis.findings.into_iter().map(Into::into).collect())
            }
            other => Err(unexpected("Diagnosis", &other)),
        }
    }

    /// The Sessions that didn't survive while the Host kept running (at a
    /// logout, typically), with the doctor's findings that explain it; see
    /// [`LogoutReport`]. `None` when there are none, which is always the
    /// case with a server older than the `doctor` capability.
    pub async fn logout_report(&self) -> Result<Option<LogoutReport>, BridgeError> {
        diagnostics::logout_report(self).await
    }

    /// Attaches a Session on a terminal channel of its own, Recovering it
    /// first if it is Interrupted. The latest attach takes Control. Returns
    /// once the replica shows the Session.
    pub async fn attach(
        &self,
        session_id: &str,
        options: AttachOptions,
    ) -> Result<AttachedSession, BridgeError> {
        let mut session = AttachedSession::new(session_id, options, &self.options);
        self.reattach(&mut session).await?;
        Ok(session)
    }

    /// Attaches `session` again, on a new terminal channel of this bridge,
    /// after it was detached or its channel closed (also over a new Bridge
    /// after the link dropped). Its replica presents what it has, so the
    /// worker sends only what it missed when it can.
    pub async fn reattach(&self, session: &mut AttachedSession) -> Result<(), BridgeError> {
        let link = self
            .launcher
            .launch(self.options.storage_quota, session.on_activity())
            .await?;
        session
            .attach_over(link, self.options.request_timeout)
            .await
    }

    /// Closes the control channel, and returns once the bridge's program
    /// has exited (or [`CLOSE_WAIT`] has passed): until then it keeps its
    /// Release in use. Attached Sessions keep their channels; the SSH
    /// connection closes when the last user lets go of it.
    pub async fn close(self) {
        drop(self.requests);
        let mut ended = self.ended;
        let _ = tokio::time::timeout(
            CLOSE_WAIT + Duration::from_secs(1),
            ended.wait_for(Option::is_some),
        )
        .await;
    }

    async fn request(&self, what: &'static str, body: Body) -> Result<Body, BridgeError> {
        let (reply, answer) = oneshot::channel();
        let closed = || BridgeError::Closed {
            reason: self
                .ended
                .borrow()
                .clone()
                .unwrap_or_else(|| "the bridge is gone".to_owned()),
        };
        // The deadline covers the wait for room in the queue, too.
        let deadline = tokio::time::Instant::now() + self.options.request_timeout;
        match tokio::time::timeout_at(deadline, self.requests.send(Request { body, reply })).await {
            Err(_) => {
                return Err(BridgeError::Timeout {
                    what,
                    after: self.options.request_timeout,
                });
            }
            Ok(sent) => sent.map_err(|_| closed())?,
        }
        match tokio::time::timeout_at(deadline, answer).await {
            Err(_) => Err(BridgeError::Timeout {
                what,
                after: self.options.request_timeout,
            }),
            Ok(Err(_)) => Err(closed()),
            Ok(Ok(result)) => result,
        }
    }
}

/// What this Client says about itself in `Hello`.
pub(crate) fn client_hello() -> Hello {
    Hello {
        release_id: env!("NENO_CLIENT_RELEASE_ID").to_owned(),
        protocol_revision: PROTOCOL_REVISION,
        capabilities: neno_proto::capability::ATTACHER
            .iter()
            .map(|c| (*c).to_owned())
            .collect(),
        snapshot_format: neno_vt::snapshot_format().to_owned(),
        build_sha256: String::new(),
    }
}

fn unexpected(expected: &str, got: &Body) -> BridgeError {
    BridgeError::Protocol(format!("expected {expected}, got {}", body_name(got)))
}

/// A message's kind, for error messages (never its contents).
pub(crate) fn body_name(body: &Body) -> String {
    let debug = format!("{body:?}");
    debug
        .split(['(', ' ', '{'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// How long the control channel waits for its end after a write to it
/// failed, for what the bridge said as it went.
const ENDING_WAIT: Duration = Duration::from_secs(5);

/// How long closing the control channel waits for the bridge's program to
/// exit.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

type Pending = HashMap<u64, oneshot::Sender<Result<Body, BridgeError>>>;

/// The control channel's task: sends requests with fresh IDs and routes
/// replies back to them.
async fn serve_control(
    link: Link,
    mut requests: mpsc::Receiver<Request>,
    ended: watch::Sender<Option<String>>,
) {
    let Link {
        mut sender,
        mut receiver,
    } = link;
    let mut pending: Pending = HashMap::new();
    let mut next_id: u64 = 1;
    let reason = loop {
        tokio::select! {
            request = requests.recv() => {
                let Some(Request { body, reply }) = request else {
                    // The bridge's program keeps its Release in use until
                    // it exits: wait for that, so that a clean-up right
                    // after the close can delete the Release (ADR 0009).
                    sender.finish().await;
                    let _ = tokio::time::timeout(CLOSE_WAIT, async {
                        loop {
                            match receiver.recv().await {
                                Incoming::Frame(envelope) => reply_to(&mut pending, envelope),
                                Incoming::Ended(_) => return,
                            }
                        }
                    })
                    .await;
                    sender.close().await;
                    break "the Client closed the bridge".to_owned();
                };
                let request_id = next_id;
                next_id += 1;
                pending.insert(request_id, reply);
                if let Err(error) = sender.send(&Envelope::request(request_id, body)).await {
                    // The bridge is gone (a bridge that fails at once can
                    // exit before its Hello is written): why it went is in
                    // the channel's end, which comes next.
                    break wait_for_the_end(&mut receiver, &mut pending, error).await;
                }
            }
            incoming = receiver.recv() => match incoming {
                Incoming::Frame(envelope) => reply_to(&mut pending, envelope),
                Incoming::Ended(ending) => break end(&mut pending, || ending.error()),
            },
        }
    };
    let _ = ended.send(Some(reason));
}

/// After a write failed: the channel's end, or `error` if it doesn't come.
async fn wait_for_the_end(
    receiver: &mut link::Receiver,
    pending: &mut Pending,
    error: BridgeError,
) -> String {
    let waited = tokio::time::timeout(ENDING_WAIT, async {
        loop {
            match receiver.recv().await {
                Incoming::Frame(envelope) => reply_to(pending, envelope),
                Incoming::Ended(ending) => return ending,
            }
        }
    })
    .await;
    match waited {
        Ok(ending) => end(pending, || ending.error()),
        Err(_) => {
            let reason = match error {
                BridgeError::Closed { reason } => reason,
                other => other.to_string(),
            };
            end(pending, || BridgeError::Closed {
                reason: reason.clone(),
            })
        }
    }
}

fn reply_to(pending: &mut Pending, envelope: Envelope) {
    // Events on the control channel: none yet.
    let Some(reply) = pending.remove(&envelope.request_id) else {
        return;
    };
    let result = match envelope.body {
        Some(Body::Error(error)) => Err(BridgeError::Refused(error)),
        Some(body) => Ok(body),
        None => Err(BridgeError::Protocol("an empty reply".into())),
    };
    let _ = reply.send(result);
}

/// Fails every pending request with `error`; why the channel ended.
fn end(pending: &mut Pending, error: impl Fn() -> BridgeError) -> String {
    for (_, reply) in pending.drain() {
        let _ = reply.send(Err(error()));
    }
    error().to_string()
}

/// What a bridge is asked to create, with no environment.
fn create_message(new: &NewSession) -> CreateSession {
    let recipe = new.recipe.clone().unwrap_or_default();
    CreateSession {
        cols: new.cols.into(),
        rows: new.rows.into(),
        name: new.name.clone().unwrap_or_default(),
        directory: new
            .directory
            .as_ref()
            .map(|directory| directory.as_os_str().as_bytes().to_vec())
            .unwrap_or_default(),
        commands: new.commands.clone(),
        recipe: recipe.recipe,
        tab: recipe.tab,
        environment: Vec::new(),
    }
}
