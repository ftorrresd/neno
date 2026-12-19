//! The client core's side of the app: a tokio runtime on threads of its
//! own, where SSH, installing, bridges and Sessions' channels run, and the
//! inboxes through which their results come back to the event loop.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use neno_client_core::bridge::{
    AttachOptions, AttachedSession, BridgeOptions, Launcher, NewSession, RecipeSession,
    SessionSummary,
};
use neno_client_core::config::Host;
use neno_client_core::connection::{
    Connection as CoreConnection, ConnectionOptions, ConnectionState, LocalHostOptions,
    ReconnectPolicy,
};
use neno_client_core::diagnostics::LogoutReport;
use neno_client_core::releases::{
    Availability, ConfirmedMove, HostSessionsOptions, MoveOffer, UpdateDecision,
};
use neno_client_core::ssh::{ChangedHostKey, KnownHosts, Passwords, Prompter, SshConfig};

use super::host_connection::HostName;
use super::prompts::Prompt;

use super::notify::{NoNotifier, Notifier};

/// Wakes the event loop from the client core's threads (the platform's
/// `Waker` in the app; anything in tests).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// How the app reaches a Host's Sessions.
pub enum Connector {
    /// What `neno` does. The Local Host (ADR 0019) is reached through
    /// local `neno-server` processes of the Client's Release, installed
    /// in this account's releases directory, without SSH and without an
    /// Update question. Any other Host is reached over SSH: resolve it
    /// through ssh_config (read afresh each time), log in, then open the
    /// Host's Releases
    /// ([`HostSessions`](neno_client_core::releases::HostSessions):
    /// installs the Client's Release unless an Update must be asked about
    /// first, and attaches each Session through its own Release's bridge).
    Hosts {
        /// The user's ssh_config.
        ssh_config: SshConfig,
        /// The environment the Local Host's `neno-server` processes start
        /// with: neno's own.
        local_env: Vec<(OsString, OsString)>,
        /// The Client's Release, installing, bridges, Update answers.
        options: Box<HostSessionsOptions>,
    },
    /// Start bridges on this computer, without SSH, logging in or
    /// installing: for tests and development.
    Local {
        /// Starts the bridge processes.
        launcher: Launcher,
        /// How to run them.
        options: BridgeOptions,
    },
}

/// A Host's Sessions: the client core's Connection to it, which logs in
/// (asking the window's dialogs whatever needs asking), installs, and
/// reconnects by itself after the network drops. Its Sessions attach
/// again by themselves too.
pub(crate) struct HostLink {
    connection: CoreConnection,
}

impl HostLink {
    /// The client core's Connection.
    pub fn connection(&self) -> &CoreConnection {
        &self.connection
    }

    /// Starts a new Session (on the Release new Sessions use).
    pub async fn create_session(&self, new: &NewSession) -> Result<SessionSummary, String> {
        self.connection.create_session(new).await.map_err(message)
    }

    /// Finds the Session a Recipe's Tab opened before (by the Recipe and
    /// Tab `new` records), or creates it, under the Host's lock for that
    /// Recipe and Tab.
    pub async fn open_recipe_session(&self, new: &NewSession) -> Result<RecipeSession, String> {
        self.connection
            .open_recipe_session(new)
            .await
            .map_err(message)
    }

    /// The Host's Sessions (every Release's).
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>, String> {
        self.connection.list_sessions().await.map_err(message)
    }

    /// Attaches a Session; it attaches again by itself after the link
    /// drops.
    pub async fn attach(
        &self,
        session_id: &str,
        options: AttachOptions,
    ) -> Result<AttachedSession, String> {
        self.connection
            .attach(session_id, options)
            .await
            .map_err(message)
    }

    /// Whether the user has an Update to decide about. Bridges started on
    /// this computer have no Releases to Update.
    pub fn decision(&self) -> UpdateDecision {
        match self.connection.sessions() {
            Some(sessions) => sessions.decision(),
            None => UpdateDecision::UpToDate,
        }
    }

    /// Updates the Host to the Client's Release (asked or not) and returns
    /// that Release's ID.
    pub async fn update(&self) -> Result<String, String> {
        match self.connection.sessions() {
            Some(sessions) => sessions
                .update()
                .await
                .map(|installed| installed.release_id)
                .map_err(message),
            None => Err("this Host's bridge runs without installed Releases, \
                 so there is nothing to Update"
                .to_owned()),
        }
    }

    /// Records that the user declined the Update offered.
    pub async fn decline_update(&self, never_ask: bool) -> Result<(), String> {
        match self.connection.sessions() {
            Some(sessions) => sessions.decline_update(never_ask).await.map_err(message),
            None => Ok(()),
        }
    }

    /// Whether this Client can attach a Session that runs on `release`.
    pub fn availability(&self, release: &str) -> Availability {
        match self.connection.sessions() {
            Some(sessions) => sessions.availability(release),
            None => Availability::Attachable,
        }
    }

    /// The Move to offer for a listed Session.
    pub fn move_offer(&self, session: &SessionSummary) -> Option<MoveOffer> {
        self.connection.sessions()?.move_offer(session)
    }

    /// The Move to offer for the Session of a Tab (attached through here).
    pub fn known_move_offer(&self, session_id: &str) -> Option<MoveOffer> {
        self.connection.sessions()?.known_move_offer(session_id)
    }

    /// Moves a Session onto the Release new Sessions use.
    pub async fn move_session(&self, confirmed: ConfirmedMove) -> Result<SessionSummary, String> {
        match self.connection.sessions() {
            Some(sessions) => sessions.move_session(confirmed).await.map_err(message),
            None => Err("this Host has no other Release to Move to".to_owned()),
        }
    }

    /// The Sessions lost while the Host kept running, and why.
    pub async fn logout_report(&self) -> Result<Option<LogoutReport>, String> {
        self.connection.logout_report().await.map_err(message)
    }

    /// How to start the Host's transfer channels (for Drops and
    /// Transfers): those of the Release new Sessions use, on this
    /// Connection's SSH connection. And whether that `neno-server` can Drop
    /// folders whole.
    pub async fn transfer_launcher(&self) -> Result<(Launcher, bool), String> {
        let bridge = self.connection.bridge().await.map_err(message)?;
        Ok((
            bridge.launcher().clone(),
            bridge.server().has(neno_proto::capability::DROP_FOLDERS),
        ))
    }

    /// Terminates a Session (through its own Release): its programs and
    /// shell end, and so does the Session.
    pub async fn terminate_session(&self, session_id: &str) -> Result<(), String> {
        self.connection
            .terminate_session(session_id)
            .await
            .map_err(message)
    }
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

impl Connector {
    /// Starts connecting to `host`, asking `prompter` whatever the login
    /// needs, and keeps the link up from then on. Needs the runtime.
    pub(crate) fn open(
        &self,
        host: &Host,
        prompter: Arc<dyn Prompter>,
        settings: &LinkSettings,
    ) -> HostLink {
        let connection = match self {
            // The Local Host: local processes, no SSH (ADR 0019).
            Connector::Hosts {
                options, local_env, ..
            } if host.is_local() => CoreConnection::open_local(LocalHostOptions {
                env: local_env.clone(),
                releases: (**options).clone(),
                reconnect: settings.reconnect.clone(),
            }),
            Connector::Hosts {
                ssh_config,
                options,
                ..
            } => CoreConnection::open(
                host.clone(),
                prompter,
                ConnectionOptions {
                    ssh_config: ssh_config.clone(),
                    releases: (**options).clone(),
                    reconnect: settings.reconnect.clone(),
                    passwords: settings.passwords.clone(),
                    system_ssh: neno_client_core::system_ssh::SystemSsh::from_env(),
                },
            ),
            Connector::Local { launcher, options } => CoreConnection::over(
                launcher.clone(),
                options.clone(),
                settings.reconnect.clone(),
            ),
        };
        HostLink { connection }
    }

    /// Trusts the key a Host now presents in place of the one known_hosts
    /// held: it is recorded in neno's own known_hosts file (the OpenSSH
    /// files are left alone). Only when the user said so.
    pub(crate) fn trust_changed_key(
        &self,
        host: &Host,
        changed: &ChangedHostKey,
    ) -> Result<(), String> {
        match self {
            Connector::Hosts { ssh_config, .. } => {
                let resolved = host.resolve(ssh_config).map_err(message)?;
                KnownHosts::new(resolved.target.known_hosts)
                    .trust(&changed.host, changed.port, &changed.key)
                    .map_err(|error| {
                        format!("cannot record the new host key in neno's known_hosts: {error}")
                    })
            }
            Connector::Local { .. } => Ok(()),
        }
    }
}

/// What a link needs besides the [`Connector`]: how to reconnect, and
/// where passwords that worked are kept (in memory only).
#[derive(Clone)]
pub(crate) struct LinkSettings {
    pub reconnect: ReconnectPolicy,
    pub passwords: Passwords,
}

/// What the user is told when a Host is reached: ssh_config directives
/// neno doesn't honour (an Update is the window's to ask about).
pub(crate) fn connected_warnings(connection: &CoreConnection) -> Vec<String> {
    connection
        .warnings()
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// The client core's runtime and how to reach Hosts. One per app.
pub struct Core {
    runtime: tokio::runtime::Runtime,
    connector: Arc<Connector>,
    wake: Wake,
    link: LinkSettings,
    notifier: Arc<dyn Notifier>,
    downloads: Option<PathBuf>,
}

impl Core {
    /// Starts the runtime. `wake` is called from its threads whenever a
    /// window has something to look at ([`super::Window::woken`]).
    pub fn new(connector: Connector, wake: Wake) -> std::io::Result<Core> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("neno-core")
            .enable_all()
            .build()?;
        Ok(Core {
            runtime,
            connector: Arc::new(connector),
            wake,
            link: LinkSettings {
                reconnect: ReconnectPolicy::default(),
                passwords: Passwords::client(),
            },
            notifier: Arc::new(NoNotifier),
            downloads: None,
        })
    }

    /// Reconnects after a dropped link by `policy` instead of the default
    /// (tests use short waits and heartbeats).
    pub fn with_reconnect_policy(mut self, policy: ReconnectPolicy) -> Core {
        self.link.reconnect = policy;
        self
    }

    /// Remembers passwords that worked in `passwords` instead of the
    /// Client's one store (tests keep one per window). Passwords live in
    /// memory only.
    pub fn with_passwords(mut self, passwords: Passwords) -> Core {
        self.link.passwords = passwords;
        self
    }

    /// Sends windows' desktop notifications (for Alerts) to `notifier`;
    /// without one, none are shown.
    pub fn with_notifier(mut self, notifier: Arc<dyn Notifier>) -> Core {
        self.notifier = notifier;
        self
    }

    /// Downloads (`neno get`, Download…) go into `dir` instead of the
    /// computer's Downloads folder.
    pub fn with_downloads_dir(mut self, dir: PathBuf) -> Core {
        self.downloads = Some(dir);
        self
    }

    pub(crate) fn handle(&self) -> CoreHandle {
        CoreHandle {
            runtime: self.runtime.handle().clone(),
            connector: self.connector.clone(),
            wake: self.wake.clone(),
            link: self.link.clone(),
            notifier: self.notifier.clone(),
            downloads: self.downloads.clone(),
        }
    }
}

/// What a window keeps of the [`Core`]: where to run its work and how to
/// reach its Host.
#[derive(Clone)]
pub(crate) struct CoreHandle {
    pub runtime: tokio::runtime::Handle,
    pub connector: Arc<Connector>,
    pub wake: Wake,
    pub link: LinkSettings,
    pub notifier: Arc<dyn Notifier>,
    /// Where downloads go, if not the Downloads folder.
    pub downloads: Option<PathBuf>,
}

/// What the client core sends a Host's Connection: what the Windows
/// showing its Tabs hear of it ([`super::host_connection`]).
pub(crate) enum ConnectionEvent {
    /// The Connection to the Host is somewhere new (connecting, logging
    /// in, installing, connected, reconnecting, …).
    State(ConnectionState),
    /// The SSH layer asks the user something: a Window's dialog answers it.
    Prompt(Prompt),
}

/// What the client core sends a Window: the results of the work it
/// started.
pub(crate) enum Message {
    /// The Window just opened: it starts from its Connection's state as it
    /// is now.
    Joined,
    /// Trusting a changed host key of the Host called `host` finished.
    Trusted {
        host: HostName,
        result: Result<(), String>,
    },
    /// Starting or attaching the Session of a Tab on the Host called
    /// `host` finished.
    Attached {
        tab: u64,
        host: HostName,
        result: Result<Box<AttachedSession>, String>,
    },
    /// Updating the Host finished: the Release new Sessions use now.
    Updated {
        host: HostName,
        result: Result<String, String>,
    },
    /// A Move didn't happen (the Tab attaches the Session where it is).
    MoveFailed { offer: MoveOffer, error: String },
    /// Sessions were lost while the Host kept running.
    LogoutReport { host: String, report: LogoutReport },
    /// A Recipe's part on this Host found out whether opening it would
    /// create a Session with commands to run.
    RecipeChecked { part: u64, runs_commands: bool },
    /// A Recipe's part on this Host found or created its Tabs' Sessions,
    /// in Recipe order: all of them, or those before `error`.
    RecipeSessions {
        part: u64,
        sessions: Vec<SessionSummary>,
        error: Option<String>,
        /// The Tabs created without the commands they have, though
        /// nobody chose "Open without running": their Sessions ended
        /// after the listing said nothing would run.
        unrun: Vec<String>,
    },
    /// The Host's Sessions, for the Tabs the Workspace restores.
    Restorable(Result<Vec<SessionSummary>, String>),
    /// The Host's Sessions, for the new-tab menu opened `menu`th.
    Sessions {
        menu: u64,
        result: Result<Vec<SessionSummary>, String>,
    },
    /// The Host's Sessions, for the command palette opened `palette`th.
    PaletteSessions {
        palette: u64,
        result: Result<Vec<SessionSummary>, String>,
    },
    /// A Drop finished copying (or failed): its path on the Host goes to
    /// the Session it was dropped on, if that is still safe.
    Dropped(super::window::DropDone),
    /// Whether Tab `tab`'s Session waits at its shell's prompt, asked
    /// before terminating it.
    TerminateChecked {
        tab: u64,
        session_id: String,
        result: Result<bool, String>,
    },
    /// Terminating Tab `tab`'s Session finished.
    Terminated {
        tab: u64,
        result: Result<(), String>,
    },
    /// A Transfer was queued, or the Host's Transfer queue couldn't be
    /// made.
    TransferQueued(Result<super::window::Queued, String>),
}

/// A Window's messages from the client core (or a Connection's events).
/// Posting wakes the event loop.
pub(crate) struct Inbox<M = Message> {
    messages: Mutex<Vec<M>>,
    wake: Wake,
}

impl<M> Inbox<M> {
    pub fn new(wake: Wake) -> Arc<Inbox<M>> {
        Arc::new(Inbox {
            messages: Mutex::new(Vec::new()),
            wake,
        })
    }

    pub fn post(&self, message: M) {
        self.messages
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(message);
        (self.wake)();
    }

    pub fn take(&self) -> Vec<M> {
        std::mem::take(
            &mut *self
                .messages
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    pub fn wake(&self) -> Wake {
        self.wake.clone()
    }
}
