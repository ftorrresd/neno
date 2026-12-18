//! The client core's side of the app: a tokio runtime on threads of its
//! own, where SSH, installing, bridges and Sessions' channels run, and the
//! inboxes through which their results come back to the event loop.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use neno_client_core::bridge::{
    AttachOptions, AttachedSession, Bridge, BridgeOptions, Launcher, NewSession, SessionSummary,
};
use neno_client_core::config::Host;
use neno_client_core::releases::{HostSessions, HostSessionsOptions, UpdateDecision};
use neno_client_core::ssh::{self, Prompter, SshConfig, SshError};

use super::notify::{NoNotifier, Notifier};

/// Wakes the event loop from the client core's threads (the platform's
/// `Waker` in the app; anything in tests).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// How the app reaches a Host's Sessions.
pub enum Connector {
    /// Over SSH: resolve the Host through ssh_config (read afresh each
    /// time), log in, then open the Host's Releases
    /// ([`HostSessions`]: installs the Client's Release unless an Update
    /// must be asked about first, and attaches each Session through its own
    /// Release's bridge). What `neno` does.
    Ssh {
        /// The user's ssh_config.
        ssh_config: SshConfig,
        /// The Client's Release, installing, bridges, Update answers.
        options: Box<HostSessionsOptions>,
    },
    /// Start bridges on this computer, without SSH or installing: for tests
    /// and development.
    Local {
        /// Starts the bridge processes.
        launcher: Launcher,
        /// How to run them.
        options: BridgeOptions,
    },
}

/// A Host's Sessions, once reached.
pub(crate) enum HostLink {
    /// Over SSH, each Session through its own Release.
    Releases(Box<HostSessions>),
    /// One local bridge.
    Bridge(Bridge),
}

impl HostLink {
    /// Starts a new Session (on the Release new Sessions use).
    pub async fn create_session(&self, new: &NewSession) -> Result<SessionSummary, String> {
        match self {
            HostLink::Releases(sessions) => sessions.create_session(new).await.map_err(message),
            HostLink::Bridge(bridge) => bridge.create_session(new).await.map_err(message),
        }
    }

    /// The Host's Sessions (through the Release new Sessions use).
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>, String> {
        match self {
            HostLink::Releases(sessions) => sessions.list_sessions().await.map_err(message),
            HostLink::Bridge(bridge) => bridge.list_sessions().await.map_err(message),
        }
    }

    /// Attaches a Session.
    pub async fn attach(
        &self,
        session_id: &str,
        options: AttachOptions,
    ) -> Result<AttachedSession, String> {
        match self {
            HostLink::Releases(sessions) => {
                sessions.attach(session_id, options).await.map_err(message)
            }
            HostLink::Bridge(bridge) => bridge.attach(session_id, options).await.map_err(message),
        }
    }

    /// How to start the Host's transfer channels (for Transfers and
    /// Drops): those of the Release new Sessions use.
    pub async fn transfer_launcher(&self) -> Result<Launcher, String> {
        match self {
            HostLink::Releases(sessions) => {
                let bridge = sessions.bridge().await.map_err(message)?;
                Ok(bridge.launcher().clone())
            }
            HostLink::Bridge(bridge) => Ok(bridge.launcher().clone()),
        }
    }

    /// Closes the control channels; attached Sessions keep theirs.
    pub async fn close(self) {
        match self {
            HostLink::Releases(sessions) => (*sessions).close().await,
            HostLink::Bridge(bridge) => bridge.close().await,
        }
    }
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// A Host the app reached, and what to tell the user about it.
pub(crate) struct Reached {
    pub link: HostLink,
    /// Things to tell the user: ssh_config directives that neno doesn't
    /// honour, an Update to ask about.
    pub warnings: Vec<String>,
}

impl Connector {
    /// Reaches `host`. The error is a message for the user.
    pub(crate) async fn connect(&self, host: &Host) -> Result<Reached, String> {
        match self {
            Connector::Ssh {
                ssh_config,
                options,
            } => {
                let resolved = host.resolve(ssh_config).map_err(message)?;
                let connection = ssh::connect(&resolved.target, Arc::new(NoDialogs))
                    .await
                    .map_err(|error| describe_ssh_error(host, &error))?;
                let sessions =
                    HostSessions::open(Arc::new(connection), &host.name, (**options).clone())
                        .await
                        .map_err(message)?;
                let mut warnings: Vec<String> =
                    resolved.warnings.iter().map(ToString::to_string).collect();
                // The Update prompt comes with ticket 30; until then new
                // Sessions run on the Release already there.
                if let UpdateDecision::Ask {
                    installed,
                    update_to,
                } = sessions.decision()
                {
                    warnings.push(format!(
                        "neno-server {installed} runs there; Updating it to {update_to} \
                         comes with a later version of neno's window"
                    ));
                }
                Ok(Reached {
                    link: HostLink::Releases(Box::new(sessions)),
                    warnings,
                })
            }
            Connector::Local { launcher, options } => {
                let bridge = Bridge::start(launcher.clone(), options.clone())
                    .await
                    .map_err(message)?;
                Ok(Reached {
                    link: HostLink::Bridge(bridge),
                    warnings: Vec::new(),
                })
            }
        }
    }
}

/// Asks the user nothing: new host keys are refused, encrypted keys and
/// password logins skipped. The dialogs come with ticket 27; until then
/// key files without a passphrase and the ssh-agent log in.
struct NoDialogs;

impl Prompter for NoDialogs {}

fn describe_ssh_error(host: &Host, error: &SshError) -> String {
    match error {
        SshError::HostKeyNotTrusted(_) => format!(
            "{error}. neno can't ask you to accept a new host key yet: connect once with \
             `ssh {}` and accept it there, then try again",
            host.name
        ),
        _ => error.to_string(),
    }
}

/// The client core's runtime and how to reach Hosts. One per app.
pub struct Core {
    runtime: tokio::runtime::Runtime,
    connector: Arc<Connector>,
    wake: Wake,
    notifier: Arc<dyn Notifier>,
    downloads: Option<PathBuf>,
}

impl Core {
    /// Starts the runtime. `wake` is called from its threads whenever a
    /// window has something to look at ([`super::Connection::woken`]).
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
            notifier: Arc::new(NoNotifier),
            downloads: None,
        })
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
    pub notifier: Arc<dyn Notifier>,
    /// Where downloads go, if not the Downloads folder.
    pub downloads: Option<PathBuf>,
}

/// What the client core sends a window.
pub(crate) enum Message {
    /// Reaching the Host's bridge finished.
    Connected(Result<Reached, String>),
    /// Starting or attaching the Session of a Tab finished.
    Attached {
        tab: u64,
        result: Result<Box<AttachedSession>, String>,
    },
    /// The Host's Sessions, for the new-tab menu opened `menu`th.
    Sessions {
        menu: u64,
        result: Result<Vec<SessionSummary>, String>,
    },
    /// A Transfer was queued, or the Host's Transfer queue couldn't be
    /// made.
    TransferQueued(Result<super::connection::Queued, String>),
}

/// One window's messages from the client core. Posting wakes the event
/// loop.
pub(crate) struct Inbox {
    messages: Mutex<Vec<Message>>,
    wake: Wake,
}

impl Inbox {
    pub fn new(wake: Wake) -> Arc<Inbox> {
        Arc::new(Inbox {
            messages: Mutex::new(Vec::new()),
            wake,
        })
    }

    pub fn post(&self, message: Message) {
        self.messages
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(message);
        (self.wake)();
    }

    pub fn take(&self) -> Vec<Message> {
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
