//! The client core's side of the app: a tokio runtime on threads of its
//! own, where SSH, installing, bridges and Sessions' channels run, and the
//! inboxes through which their results come back to the event loop.

use std::sync::{Arc, Mutex};

use neno_client_core::bridge::{
    self, AttachedSession, Bridge, BridgeOptions, ConnectError, ConnectOptions, Launcher,
};
use neno_client_core::config::Host;
use neno_client_core::ssh::{Prompter, SshError};

/// Wakes the event loop from the client core's threads (the platform's
/// `Waker` in the app; anything in tests).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// How the app reaches a Host's `neno-server` bridge.
pub enum Connector {
    /// Over SSH: resolve the Host through ssh_config, log in, install the
    /// Client's Release if needed, start its bridge. What `neno` does.
    Ssh(Box<ConnectOptions>),
    /// Start bridges on this computer, without SSH or installing: for tests
    /// and development.
    Local {
        /// Starts the bridge processes.
        launcher: Launcher,
        /// How to run them.
        options: BridgeOptions,
    },
}

/// A bridge the app reached, and what to tell the user about it.
pub(crate) struct Reached {
    pub bridge: Bridge,
    /// ssh_config directives that neno doesn't honour.
    pub warnings: Vec<String>,
}

impl Connector {
    /// Reaches `host`'s bridge. The error is a message for the user.
    pub(crate) async fn connect(&self, host: &Host) -> Result<Reached, String> {
        match self {
            Connector::Ssh(options) => {
                let connected = bridge::connect(host, Arc::new(NoDialogs), options)
                    .await
                    .map_err(|error| describe_connect_error(host, &error))?;
                Ok(Reached {
                    bridge: connected.bridge,
                    warnings: connected.warnings.iter().map(ToString::to_string).collect(),
                })
            }
            Connector::Local { launcher, options } => {
                let bridge = Bridge::start(launcher.clone(), options.clone())
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(Reached {
                    bridge,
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

fn describe_connect_error(host: &Host, error: &ConnectError) -> String {
    match error {
        ConnectError::Ssh(SshError::HostKeyNotTrusted(_)) => format!(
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
        })
    }

    pub(crate) fn handle(&self) -> CoreHandle {
        CoreHandle {
            runtime: self.runtime.handle().clone(),
            connector: self.connector.clone(),
            wake: self.wake.clone(),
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
