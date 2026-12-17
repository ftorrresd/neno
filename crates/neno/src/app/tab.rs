//! A Tab: one Session shown in a Host's window.

use std::time::Instant;

use neno_client_core::bridge::{AttachedSession, SessionEvent};
use neno_proto::{ClipboardWrite, PresentationFacts};
use neno_render::GridSize;
use neno_vt::{DefaultColors, KeyEncoder, KeyEvent};

/// What happened to a Tab's Session while its events were read.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// The screen changed.
    pub screen: bool,
    /// The replica was replaced or caught up: draw everything.
    pub caught_up: bool,
    /// The Session Ended.
    pub ended: bool,
    /// The terminal channel closed while the Session goes on.
    pub lost: Option<String>,
    /// Events are left for the next time: the time budget ran out.
    pub more: bool,
    /// Programs' clipboard writes (OSC 52), in order.
    pub clipboard: Vec<ClipboardWrite>,
}

/// One Tab. Its Session is `None` while it is being started and attached.
pub(crate) struct Tab {
    pub id: u64,
    session: Option<Box<AttachedSession>>,
}

impl Tab {
    pub fn new(id: u64) -> Tab {
        Tab { id, session: None }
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

    /// The Session, attached or not.
    pub fn take_session(&mut self) -> Option<Box<AttachedSession>> {
        self.session.take()
    }

    /// Text typed or composed: sent as is.
    pub fn input(&mut self, bytes: &[u8]) {
        if let Some(session) = self.attached() {
            // Refused while another Client holds Control (ticket 29 shows
            // it) or while the link is congested: never sent late.
            let _ = session.input(bytes);
        }
    }

    /// A key, encoded for the terminal's current modes. Returns whether it
    /// typed something.
    pub fn key(&mut self, key: &KeyEvent, encoder: &mut KeyEncoder, scratch: &mut Vec<u8>) -> bool {
        let Some(session) = self.attached() else {
            return false;
        };
        let Some(terminal) = session.terminal() else {
            return false;
        };
        encoder.sync(terminal);
        scratch.clear();
        if encoder.encode(key, scratch).is_ok() && !scratch.is_empty() {
            let _ = session.input(scratch.as_slice());
            return true;
        }
        false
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
                }
                SessionEvent::Ended { .. } => changes.ended = true,
                SessionEvent::Closed { reason } => changes.lost = Some(reason),
                SessionEvent::Clipboard(write) => changes.clipboard.push(write),
                // Control (ticket 29), names (25) and refusals have no view
                // yet.
                _ => {}
            }
        }
        changes
    }
}
