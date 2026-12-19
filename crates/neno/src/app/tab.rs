//! A Tab: one Session shown in a Window.

use std::rc::Rc;
use std::time::Instant;

use neno_client_core::bridge::{AttachedSession, SessionEvent};
use neno_proto::{Alert, ClipboardWrite, Error, ErrorCode, PresentationFacts};
use neno_render::GridSize;
use neno_vt::DefaultColors;

use super::host_connection::HostConnection;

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
    /// Tab may have become read-only, or stopped being so.
    pub control: bool,
    /// The Session's Alerts, in order.
    pub alerts: Vec<Alert>,
    /// The worker's answer to "Run Recipe commands again": `Ok` if the run
    /// started, else why not.
    pub ran_again: Option<Result<(), Error>>,
    /// Files on the Host a program asked to download (`neno get`).
    pub downloads: Vec<std::path::PathBuf>,
}

/// One Tab. Its Session is `None` while it is being started or attached.
pub(crate) struct Tab {
    pub id: u64,
    /// The Connection of the Host the Session runs on.
    connection: Rc<HostConnection>,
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
    /// The Session raised an Alert the user hasn't seen: the Tab is marked.
    pub alert: bool,
    /// "Run Recipe commands again" was asked and the worker hasn't
    /// answered yet.
    pub running_again: bool,
}

impl Tab {
    /// A Tab whose Session is starting or attaching (`notice` says which).
    pub fn new(
        id: u64,
        connection: Rc<HostConnection>,
        session_id: Option<String>,
        name: Option<String>,
        notice: String,
    ) -> Tab {
        Tab {
            id,
            connection,
            session: None,
            session_id,
            name,
            title: None,
            notice,
            alert: false,
            running_again: false,
        }
    }

    /// The Connection of the Host the Tab's Session runs on.
    pub fn connection(&self) -> &Rc<HostConnection> {
        &self.connection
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

    /// The Session while it can be shown: attached, or attaching again
    /// by itself after the link dropped (its last screen stays up).
    pub fn shown(&mut self) -> Option<&mut AttachedSession> {
        self.session
            .as_deref_mut()
            .filter(|session| session.is_attached() || session.is_reconnecting())
    }

    /// While another Client holds Control of the Tab's attached Session
    /// (the Tab is read-only): the name of that Client's computer.
    pub fn controlled_from(&self) -> Option<&str> {
        self.session()
            .filter(|session| session.is_attached() && !session.in_control())
            .map(AttachedSession::holder)
    }

    /// Whether another Client holds Control of the Tab's Session.
    pub fn read_only(&self) -> bool {
        self.controlled_from().is_some()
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
                    // After a relink, too: a resumed attach may have left
                    // Control with another Client.
                    changes.control = true;
                }
                SessionEvent::Renamed { name } => {
                    changes.label |= name != self.name;
                    self.name = name;
                }
                SessionEvent::Ended { .. } => changes.ended = true,
                SessionEvent::Closed { reason } => {
                    changes.control = true;
                    changes.lost = Some(reason);
                }
                SessionEvent::Clipboard(write) => changes.clipboard.push(write),
                SessionEvent::Alert(alert) => changes.alerts.push(alert),
                SessionEvent::CommandsRunning if self.running_again => {
                    self.running_again = false;
                    changes.ran_again = Some(Ok(()));
                }
                SessionEvent::Refused(error) if self.running_again && refuses_run(&error) => {
                    self.running_again = false;
                    changes.ran_again = Some(Err(error));
                }
                SessionEvent::Control { .. } | SessionEvent::Reconnecting { .. } => {
                    changes.control = true;
                }
                SessionEvent::DownloadRequested { paths } => changes.downloads.extend(paths),
                // Other refusals (typing while read-only) have no view:
                // the Control bar says why.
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

/// Whether `error` can be the worker's refusal of a run of commands.
fn refuses_run(error: &Error) -> bool {
    matches!(
        error.code(),
        ErrorCode::RunInProgress
            | ErrorCode::NoRecipe
            | ErrorCode::NotInControl
            | ErrorCode::InvalidArgument
            | ErrorCode::Unspecified
    )
}
