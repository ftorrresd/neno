//! A Host's Connection as the app holds it: one per Host in use, apart
//! from the Windows that show its Tabs.
//!
//! A [`HostConnection`] owns the client core's Connection to the Host
//! (through [`HostLink`]), which logs in, installs, reconnects and brings
//! the Sessions back by itself, and the [`WindowPrompter`] it logs in with.
//! It lives on the event-loop thread behind an [`Rc`]: each Window and each
//! Tab that shows one of the Host's Sessions holds one, and the app
//! ([`super::Client`]) holds them all by the Host's name.
//!
//! What the client core says about the Connection (its state, the login's
//! questions) comes to the Connection's own inbox, not a Window's. The app
//! takes it ([`HostConnection::take_events`]) and hands it to the Windows
//! that show the Host: every state to each of them, each question to one.
//! A Window's own work (attaching, listing, Drops…) comes back to that
//! Window's inbox.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use neno_client_core::config::Host;
use neno_client_core::connection::{Connection as CoreConnection, ConnectionState};
use neno_client_core::ssh::Prompter;

use super::core::{ConnectionEvent, CoreHandle, HostLink, Inbox};
use super::prompts::WindowPrompter;

/// One Host's Connection. Event-loop side only.
pub(crate) struct HostConnection {
    /// The Host.
    pub host: Host,
    /// The client core's Connection to the Host: it logs in, reconnects
    /// and brings the Sessions back by itself.
    pub remote: Arc<HostLink>,
    /// Asks the login's questions in a Window's dialogs.
    prompter: Arc<WindowPrompter>,
    /// Its states and the login's questions, until the app takes them.
    inbox: Arc<Inbox<ConnectionEvent>>,
    /// Whether the Host was reached: from the first time it was, through
    /// reconnects (the state says whether it is connected now).
    reached: Cell<bool>,
}

impl HostConnection {
    /// Starts connecting to `host`. Its first state (connecting) is in its
    /// inbox at once.
    pub fn open(core: &CoreHandle, host: Host) -> Rc<HostConnection> {
        let inbox = Inbox::new(core.wake.clone());
        let prompter = Arc::new(WindowPrompter::new(inbox.clone()));
        let remote = {
            // The client core's Connection runs its tasks on the runtime.
            let _runtime = core.runtime.enter();
            Arc::new(core.connector.open(&host, prompter.clone(), &core.link))
        };
        let connection = HostConnection {
            host,
            remote,
            prompter,
            inbox,
            reached: Cell::new(false),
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

    /// Whether the Host was reached (and still counts as reached while
    /// reconnecting).
    pub fn reached(&self) -> bool {
        self.reached.get()
    }

    /// The link to the Host, once reached.
    pub fn link(&self) -> Option<Arc<HostLink>> {
        self.reached().then(|| self.remote.clone())
    }

    /// The client core's Connection, to disconnect it once no Window
    /// shows the Host any more.
    pub fn core_connection(&self) -> CoreConnection {
        self.remote.connection().clone()
    }

    /// What the client core said about the Connection since the last
    /// call, for the Windows that show the Host. The Connection takes
    /// note of being reached first.
    pub fn take_events(&self) -> Vec<ConnectionEvent> {
        let events = self.inbox.take();
        for event in &events {
            if let ConnectionEvent::State(ConnectionState::Connected) = event {
                self.reached.set(true);
            }
        }
        events
    }

    /// Posts the Connection's state whenever it is somewhere new.
    fn watch_state(&self, core: &CoreHandle) {
        let mut states = self.remote.connection().states();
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
