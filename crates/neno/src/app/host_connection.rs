//! A Host's Connection as the app holds it: one per Host in use, apart
//! from the Windows that show its Tabs.
//!
//! A [`HostConnection`] owns the client core's Connection to the Host
//! (through [`HostLink`]), which logs in, installs, reconnects and brings
//! the Sessions back by itself, and the [`WindowPrompter`] it logs in with.
//! It lives on the event-loop thread behind an [`Rc`]: each Window that
//! shows the Host and each Tab that shows one of its Sessions holds one,
//! and the app ([`super::Client`]) holds them all by the Host's name
//! ([`HostName`], how the app tells Hosts apart everywhere).
//!
//! What the client core says about the Connection (its state, the login's
//! questions) comes to the Connection's own inbox, not a Window's. The app
//! takes it ([`HostConnection::take_events`]) and hands it to the Windows
//! that show the Host: every state to each of them, each question to one.
//! A Window's own work (attaching, listing, Drops…) comes back to that
//! Window's inbox. A Window that opens on a Connection starts from its
//! state as it is then ([`HostConnection::state`]), so it needn't have
//! heard the events before it.
//!
//! Whether the Host was reached is kept here; a Window keeps where the
//! Connection is as it last heard, for each Host it shows.
//!
//! The app closes the Connection once no Window shows any of its Tabs
//! ([`HostConnection::close`]), after the Sessions of the Tabs closed
//! meanwhile have detached: each Tab's Session detaches through its
//! Connection ([`HostConnection::detach_later`]), which counts them.

use std::cell::Cell;
use std::fmt;
use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use neno_client_core::bridge::AttachedSession;
use neno_client_core::config::Host;
use neno_client_core::connection::{Connection as CoreConnection, ConnectionState};
use neno_client_core::ssh::Prompter;

use super::core::{ConnectionEvent, CoreHandle, HostLink, Inbox, connected_warnings};
use super::prompts::WindowPrompter;

/// How long closing a Tab waits for its Session to confirm it detached.
pub(crate) const DETACH_TIMEOUT: Duration = Duration::from_secs(2);

/// How the app tells Hosts apart: by their names ([`Host::name`]), the
/// same in the config file, the Workspace and the command line. A
/// Connection, a Window's group of Tabs and the messages about them all
/// name their Host so.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct HostName(String);

impl HostName {
    pub fn new(name: impl Into<String>) -> HostName {
        HostName(name.into())
    }
}

impl Deref for HostName {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl PartialEq<str> for HostName {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<HostName> for String {
    fn eq(&self, other: &HostName) -> bool {
        *self == other.0
    }
}

impl fmt::Display for HostName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One Host's Connection. Event-loop side only.
pub(crate) struct HostConnection {
    host: Host,
    name: HostName,
    /// The client core's Connection to the Host: it logs in, reconnects
    /// and brings the Sessions back by itself.
    core: Arc<HostLink>,
    /// Asks the login's questions in a Window's dialogs.
    prompter: Arc<WindowPrompter>,
    /// Its states and the login's questions, until the app takes them.
    inbox: Arc<Inbox<ConnectionEvent>>,
    /// Whether the Host was reached: from the first time it was, through
    /// reconnects (the state says whether it is connected now).
    reached: Cell<bool>,
    /// How many of its Sessions are detaching: closing the Connection
    /// waits for them.
    detaching: Arc<tokio::sync::watch::Sender<usize>>,
}

impl HostConnection {
    /// Starts connecting to `host`. Its first state (connecting) is in its
    /// inbox at once.
    pub fn open(core: &CoreHandle, host: Host) -> Rc<HostConnection> {
        let inbox = Inbox::new(core.wake.clone());
        let prompter = Arc::new(WindowPrompter::new(inbox.clone()));
        let core_link = {
            // The client core's Connection runs its tasks on the runtime.
            let _runtime = core.runtime.enter();
            Arc::new(core.connector.open(&host, prompter.clone(), &core.link))
        };
        let connection = HostConnection {
            name: HostName::new(host.name.clone()),
            host,
            core: core_link,
            prompter,
            inbox,
            reached: Cell::new(false),
            detaching: Arc::new(tokio::sync::watch::Sender::new(0)),
        };
        connection.watch_state(core);
        Rc::new(connection)
    }

    /// The Prompter the Connection logs in with: what the SSH layer asks
    /// (a new host key, a passphrase, the password, one-time codes) goes to
    /// a Window's dialogs, and the user's answer comes back.
    pub fn prompter(&self) -> Arc<dyn Prompter> {
        self.prompter.clone()
    }

    /// The Host.
    pub fn host(&self) -> &Host {
        &self.host
    }

    /// The Host's name: what tells it apart.
    pub fn name(&self) -> &HostName {
        &self.name
    }

    /// What the user sees for the Host ([`Host::display_name`]): its name,
    /// or for the Local Host this computer's name marked "(local)".
    pub fn display_name(&self) -> String {
        self.host.display_name()
    }

    /// Where the Connection is now (what a Window opening on it starts
    /// from).
    pub fn state(&self) -> ConnectionState {
        let state = self.core.connection().state();
        self.note(&state);
        state
    }

    /// Whether the Host was reached (and still counts as reached while
    /// reconnecting).
    pub fn reached(&self) -> bool {
        self.reached.get()
    }

    /// The link to the Host, once reached.
    pub fn link(&self) -> Option<Arc<HostLink>> {
        self.reached().then(|| self.core.clone())
    }

    /// Tries to connect again now (after a failure, or to log in again).
    pub fn retry(&self) {
        self.core.connection().retry();
    }

    /// The ssh_config directives the Connection doesn't honour.
    pub fn warnings(&self) -> Vec<String> {
        connected_warnings(self.core.connection())
    }

    /// The client core's Connection.
    pub fn core_connection(&self) -> CoreConnection {
        self.core.connection().clone()
    }

    /// Detaches one of the Host's Sessions on the client core (its Tab
    /// closed): it keeps running on the Host. Closing the Connection
    /// waits for it.
    pub fn detach_later(&self, core: &CoreHandle, mut session: Box<AttachedSession>) {
        let detaching = self.detaching.clone();
        detaching.send_modify(|n| *n += 1);
        core.runtime.spawn(async move {
            let _ = session.detach(DETACH_TIMEOUT).await;
            detaching.send_modify(|n| *n -= 1);
        });
    }

    /// Closes the Connection once the Sessions detaching through it have
    /// (no Window shows any of the Host's Tabs any more). The Closing says
    /// when it is done.
    pub fn close(&self, core: &CoreHandle) -> Closing {
        let mut detaching = self.detaching.subscribe();
        let link = self.core_connection();
        let done = Arc::new(AtomicBool::new(false));
        let finished = done.clone();
        let wake = core.wake.clone();
        core.runtime.spawn(async move {
            let _ = detaching.wait_for(|n| *n == 0).await;
            link.disconnect().await;
            finished.store(true, Ordering::Release);
            wake();
        });
        Closing::new(done)
    }

    /// What the client core said about the Connection since the last
    /// call, for the Windows that show the Host. The Connection takes
    /// note of being reached first.
    pub fn take_events(&self) -> Vec<ConnectionEvent> {
        let events = self.inbox.take();
        for event in &events {
            if let ConnectionEvent::State(state) = event {
                self.note(state);
            }
        }
        events
    }

    /// Takes note of the Host being reached.
    fn note(&self, state: &ConnectionState) {
        if *state == ConnectionState::Connected {
            self.reached.set(true);
        }
    }

    /// Posts the Connection's state whenever it is somewhere new.
    fn watch_state(&self, core: &CoreHandle) {
        let mut states = self.core.connection().states();
        let inbox = self.inbox.clone();
        core.runtime.spawn(async move {
            loop {
                let state = states.borrow_and_update().clone();
                inbox.post(ConnectionEvent::State(state));
                if states.changed().await.is_err() {
                    break;
                }
            }
        });
    }
}

/// A Host's Connection being closed once its Sessions have detached.
#[derive(Debug)]
pub struct Closing {
    done: Arc<AtomicBool>,
}

impl Closing {
    /// Done when `done` is set.
    fn new(done: Arc<AtomicBool>) -> Closing {
        Closing { done }
    }

    /// Already done: nothing to wait for.
    pub(crate) fn done() -> Closing {
        Closing::new(Arc::new(AtomicBool::new(true)))
    }

    /// Whether every Session has detached (or given up waiting).
    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }
}
