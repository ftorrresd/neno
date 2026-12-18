//! A Tab: one Session shown in a Host's window.

use std::time::Instant;

use neno_client_core::bridge::{AttachedSession, SessionEvent};
use neno_proto::{Alert, ClipboardWrite, PresentationFacts};
use neno_render::GridSize;
use neno_vt::DefaultColors;

/// What a Tab shows when its Session has no name and its programs set no
/// terminal title.
const UNTITLED: &str = "Session";

/// What happened to a Tab's Session while its events were read.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// The screen changed.
    pub screen: bool,
    /// The replica was replaced or caught up: draw everything.
    pub caught_up: bool,
    /// The Tab's label changed: the Session was renamed, or a program set
    /// the terminal title.
    pub label: bool,
    /// The Session Ended.
    pub ended: bool,
    /// The terminal channel closed while the Session goes on.
    pub lost: Option<String>,
    /// Events are left for the next time: the time budget ran out.
    pub more: bool,
    /// Programs' clipboard writes (OSC 52), in order.
    pub clipboard: Vec<ClipboardWrite>,
    /// Control moved, or the Session's link dropped or came back: the
    /// Tab's bar may change.
    pub control: bool,
    /// The Session's Alerts, in order.
    pub alerts: Vec<Alert>,
}

/// The bar a Tab shows above its terminal, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TabBar {
    /// Another Client holds Control: the Tab is read-only.
    ReadOnly {
        /// The name of the computer that holds it.
        holder: String,
    },
    /// The link to the Host dropped: typing is off until it is back.
    Reconnecting,
    /// The terminal channel closed for good (the Session goes on on the
    /// Host): typing is off.
    Disconnected,
}

/// One Tab. Its Session is `None` while it is being started or attached.
pub(crate) struct Tab {
    pub id: u64,
    session: Option<Box<AttachedSession>>,
    /// The Session's ID: known at once for a Session attached from the
    /// new-tab menu, once it has started for a new one.
    session_id: Option<String>,
    /// The Session's name on the Host.
    name: Option<String>,
    /// The terminal title the Session's programs set.
    title: Option<String>,
    /// What the window shows while the Tab has no attached Session to show.
    pub notice: String,
    /// The terminal channel closed while the Session goes on.
    lost: bool,
    /// The Session raised an Alert the user hasn't seen: the Tab is marked.
    pub alert: bool,
}

impl Tab {
    /// A Tab whose Session is starting or attaching (`notice` says which).
    pub fn new(id: u64, session_id: Option<String>, name: Option<String>, notice: String) -> Tab {
        Tab {
            id,
            session: None,
            session_id,
            name,
            title: None,
            notice,
            lost: false,
            alert: false,
        }
    }

    /// What the Tab is labelled with: the Session's name, else the
    /// terminal title, else a placeholder.
    pub fn label(&self) -> String {
        self.name
            .as_deref()
            .or(self.title.as_deref())
            .unwrap_or(UNTITLED)
            .to_owned()
    }

    /// The Session's ID, once known.
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// The Session's name.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The terminal title.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Takes the attached Session, at the window's grid, in the window's
    /// colours.
    pub fn adopt(
        &mut self,
        mut session: Box<AttachedSession>,
        grid: GridSize,
        colors: &DefaultColors,
    ) {
        if let Some(terminal) = session.terminal_mut() {
            let _ = terminal.set_default_colors(colors);
        }
        // The window may have changed size while the Session was starting.
        if session.size() != Some((grid.cols, grid.rows)) {
            let _ = session.resize(grid.cols, grid.rows);
        }
        self.session_id = Some(session.session_id().to_owned());
        self.name = session.name().map(str::to_owned);
        self.title = session.terminal().and_then(|terminal| terminal.title());
        self.session = Some(session);
    }

    /// The Session, attached or not.
    pub fn session(&self) -> Option<&AttachedSession> {
        self.session.as_deref()
    }

    /// The Session, while it is attached.
    pub fn attached(&mut self) -> Option<&mut AttachedSession> {
        self.session
            .as_deref_mut()
            .filter(|session| session.is_attached())
    }

    /// The terminal the Tab shows: its Session's replica while attached,
    /// and also, frozen at the last screen, while its link is down.
    pub fn shown_terminal(&mut self) -> Option<&mut neno_vt::Terminal> {
        if !self.shows_screen() {
            return None;
        }
        self.session
            .as_deref_mut()
            .and_then(AttachedSession::terminal_mut)
    }

    /// Whether the Tab shows its Session's screen (else its notice).
    pub fn shows_screen(&self) -> bool {
        self.session().is_some_and(|session| {
            (self.lost || session.is_attached() || session.is_reconnecting())
                && session.terminal().is_some()
        })
    }

    /// The Tab's bar: why typing is off, if it is.
    pub fn bar(&self) -> Option<TabBar> {
        let session = self.session()?;
        if self.lost {
            Some(TabBar::Disconnected)
        } else if session.is_reconnecting() {
            Some(TabBar::Reconnecting)
        } else if session.is_attached() && !session.in_control() {
            Some(TabBar::ReadOnly {
                holder: session.holder().to_owned(),
            })
        } else {
            None
        }
    }

    /// Whether another Client holds Control of the Tab's Session.
    pub fn read_only(&self) -> bool {
        matches!(self.bar(), Some(TabBar::ReadOnly { .. }))
    }

    /// Takes Control back from the Client that holds it.
    pub fn take_control(&mut self) {
        if let Some(session) = self.attached()
            && let Err(error) = session.take_control()
        {
            eprintln!("neno: cannot take back Control: {error}");
        }
    }

    /// Whether the Session is attached.
    pub fn is_attached(&self) -> bool {
        self.session().is_some_and(AttachedSession::is_attached)
    }

    /// The Session, attached or not.
    pub fn take_session(&mut self) -> Option<Box<AttachedSession>> {
        self.session.take()
    }

    pub fn resize(&mut self, grid: GridSize) {
        if let Some(session) = self.attached() {
            let _ = session.resize(grid.cols, grid.rows);
        }
    }

    /// Gives the replica a new Theme's colours as its defaults: every row,
    /// scrollback included, is drawn in them from now on, and colours
    /// programs set stay on top. The Session isn't reattached.
    pub fn set_colors(&mut self, colors: &DefaultColors) {
        if let Some(terminal) = self
            .session
            .as_deref_mut()
            .and_then(AttachedSession::terminal_mut)
        {
            let _ = terminal.set_default_colors(colors);
        }
    }

    pub fn set_presentation(&mut self, facts: &PresentationFacts) {
        if let Some(session) = self.attached() {
            let _ = session.set_presentation(facts.clone());
        }
    }

    /// Reads the Session's events until none are left or `deadline`,
    /// which applies its output to the replica.
    pub fn read_events(&mut self, deadline: Instant, colors: &DefaultColors) -> Changes {
        let mut changes = Changes::default();
        let Some(session) = self.session.as_deref_mut() else {
            return changes;
        };
        loop {
            if Instant::now() >= deadline {
                changes.more = true;
                break;
            }
            let Some(event) = session.try_next_event() else {
                break;
            };
            match event {
                SessionEvent::Output | SessionEvent::Resized { .. } => changes.screen = true,
                SessionEvent::CaughtUp { .. } => {
                    // A snapshot brings a new terminal: give it the
                    // window's colours.
                    if let Some(terminal) = session.terminal_mut() {
                        let _ = terminal.set_default_colors(colors);
                    }
                    changes.caught_up = true;
                    // After a relink, too: the Tab's bar may go.
                    changes.control = true;
                }
                SessionEvent::Renamed { name } => {
                    changes.label |= name != self.name;
                    self.name = name;
                }
                SessionEvent::Ended { .. } => changes.ended = true,
                SessionEvent::Closed { reason } => {
                    self.lost = true;
                    changes.control = true;
                    changes.lost = Some(reason);
                }
                SessionEvent::Clipboard(write) => changes.clipboard.push(write),
                SessionEvent::Alert(alert) => changes.alerts.push(alert),
                SessionEvent::Control { .. } | SessionEvent::Reconnecting { .. } => {
                    changes.control = true;
                }
                // Refusals (typing while read-only) have no view: the
                // Tab's bar says why.
                _ => {}
            }
        }
        if changes.screen || changes.caught_up {
            let title = session.terminal().and_then(|terminal| terminal.title());
            changes.label |= title != self.title;
            self.title = title;
        }
        changes
    }
}
