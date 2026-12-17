//! Input from a window to its active Tab's Session: keys neno didn't take
//! for a command, the mouse in the modes the program asked for, the wheel,
//! and focus reports.
//!
//! - Keys are encoded for the terminal's modes (cursor and keypad modes,
//!   the Kitty keyboard protocol) by libghostty-vt's key encoder; typing
//!   scrolls the viewport back to the live screen.
//! - The program has the pointer while it tracks the mouse, except with
//!   Shift held (kept for selecting text) unless it asked for Shift too
//!   (XTSHIFTESCAPE): then buttons and motion are reported to it, as
//!   libghostty-vt's mouse encoder formats them. Otherwise the pointer
//!   selects (`connection/clipboard.rs`).
//! - The wheel scrolls three lines a notch (touchpads by the pixel): wheel
//!   buttons while the program tracks the mouse, arrow keys for
//!   full-screen programs (alternate scroll mode), else the viewport
//!   through the scrollback.

use neno_client_core::bridge::AttachedSession;
use neno_platform::ScrollDelta;
use neno_render::ui::{PointerButton, PointerEvent};
use neno_vt::{
    KeyEncoder, KeyEvent, Mods, MouseAction, MouseButton, MouseEncoder, MouseEvent, MouseGeometry,
    Screen, Terminal,
};

/// Lines a wheel notch scrolls.
const LINES_PER_NOTCH: f64 = 3.0;

/// xterm's alternate scroll mode: the wheel sends arrow keys on the
/// alternate screen.
const ALTERNATE_SCROLL: u16 = 1007;

/// DECCKM: cursor keys send application sequences.
const CURSOR_KEYS: u16 = 1;

/// What sending input to the program did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sent {
    /// Nothing was sent.
    Nothing,
    /// Bytes were sent.
    Bytes,
    /// Bytes were sent, and the viewport went back to the live screen:
    /// draw again.
    BytesAndScrolled,
}

/// What the wheel did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wheeled {
    /// Less than a line, or sent to the program.
    Sent,
    /// The viewport scrolled: draw again.
    Scrolled,
}

/// A window's input state, for whichever Tab is active.
pub(crate) struct Input {
    keys: KeyEncoder,
    mouse: MouseEncoder,
    /// Buttons held, in the order pressed.
    held: Vec<PointerButton>,
    /// Scrolling not yet a whole line, in lines.
    pending: (f64, f64),
    bytes: Vec<u8>,
}

impl Input {
    pub fn new() -> Input {
        Input {
            keys: KeyEncoder::new().expect("a key encoder"),
            mouse: MouseEncoder::new().expect("a mouse encoder"),
            held: Vec::new(),
            pending: (0.0, 0.0),
            bytes: Vec::new(),
        }
    }

    /// Forgets the buttons held when the window loses focus: their
    /// releases go elsewhere.
    pub fn focus_lost(&mut self) {
        self.held.clear();
    }

    /// Sends a key to the program, encoded for the terminal's modes.
    pub fn key(&mut self, key: &KeyEvent, session: &mut AttachedSession) -> Sent {
        let Some(terminal) = session.terminal() else {
            return Sent::Nothing;
        };
        self.keys.sync(terminal);
        self.bytes.clear();
        if self.keys.encode(key, &mut self.bytes).is_err() || self.bytes.is_empty() {
            return Sent::Nothing;
        }
        // Refused while another Client holds Control (ticket 29) or the
        // link is congested: never sent late.
        let _ = session.input(self.bytes.as_slice());
        to_live_screen(session)
    }

    /// Sends text typed or composed.
    pub fn text(&mut self, text: &str, session: &mut AttachedSession) -> Sent {
        if text.is_empty() {
            return Sent::Nothing;
        }
        let _ = session.input(text.as_bytes());
        to_live_screen(session)
    }

    /// Reports focus to the program, if it asked (mode 1004).
    pub fn focus(&mut self, focused: bool, session: &mut AttachedSession) {
        let report = session.terminal().and_then(|t| t.focus_report(focused));
        if let Some(report) = report {
            let _ = session.input(report);
        }
    }

    /// Whether the program takes pointer events: it tracks the mouse, and
    /// Shift isn't held unless it asked for Shift too.
    pub fn program_has_pointer(terminal: &Terminal, mods: Mods) -> bool {
        terminal.mouse_tracking()
            && (!mods.contains(Mods::SHIFT) || terminal.mouse_shift_capture() == Some(true))
    }

    /// Follows the buttons held, whoever takes the event.
    pub fn track(&mut self, event: &PointerEvent) {
        match *event {
            PointerEvent::Pressed { button, .. } if !self.held.contains(&button) => {
                self.held.push(button);
            }
            PointerEvent::Released { button, .. } => self.held.retain(|b| *b != button),
            _ => {}
        }
    }

    /// Reports a button or motion to the program, for the grid drawn at
    /// `geometry` (when [`Input::program_has_pointer`]).
    pub fn report(
        &mut self,
        event: &PointerEvent,
        mods: Mods,
        geometry: &MouseGeometry,
        session: &mut AttachedSession,
    ) {
        self.bytes.clear();
        let (action, button, x, y) = match *event {
            PointerEvent::Pressed { x, y, button, .. } => {
                (MouseAction::Press, Some(vt_button(button)), x, y)
            }
            PointerEvent::Released { x, y, button } => {
                (MouseAction::Release, Some(vt_button(button)), x, y)
            }
            // A drag reports the first button held, in terminals'
            // numbering.
            PointerEvent::Moved { x, y } => (
                MouseAction::Motion,
                self.held
                    .iter()
                    .map(|b| vt_button(*b))
                    .min_by_key(|b| *b as i32),
                x,
                y,
            ),
            // Leaving isn't reported; the wheel is `scroll`'s.
            _ => return,
        };
        self.encode(
            &MouseEvent {
                action,
                button,
                mods,
                x: x as f32,
                y: y as f32,
            },
            geometry,
            session,
        );
        self.send(session);
    }

    /// The wheel or touchpad scrolled `delta` at `(x, y)`.
    pub fn scroll(
        &mut self,
        (x, y): (f64, f64),
        delta: ScrollDelta,
        mods: Mods,
        geometry: &MouseGeometry,
        session: &mut AttachedSession,
    ) -> Wheeled {
        let (dx, dy) = match delta {
            ScrollDelta::Lines { x, y } => (x, y * LINES_PER_NOTCH),
            ScrollDelta::Pixels { x, y } => (
                x / f64::from(geometry.cell_width.max(1)),
                y / f64::from(geometry.cell_height.max(1)),
            ),
        };
        let whole = |pending: &mut f64, delta: f64| {
            *pending += delta;
            let lines = pending.trunc();
            *pending -= lines;
            lines as isize
        };
        let lines_x = whole(&mut self.pending.0, dx);
        let lines_y = whole(&mut self.pending.1, dy);
        if lines_x == 0 && lines_y == 0 {
            return Wheeled::Sent;
        }
        let Some(terminal) = session.terminal() else {
            return Wheeled::Sent;
        };
        let tracking = terminal.mouse_tracking();
        self.bytes.clear();
        if !tracking
            && terminal.active_screen() == Screen::Alternate
            && terminal.dec_mode(ALTERNATE_SCROLL)
        {
            let application = terminal.dec_mode(CURSOR_KEYS);
            let arrow: &[u8] = match (lines_y > 0, application) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            for _ in 0..lines_y.unsigned_abs() {
                self.bytes.extend_from_slice(arrow);
            }
        } else if tracking {
            let wheel = [
                (lines_y, MouseButton::Four, MouseButton::Five),
                (lines_x, MouseButton::Six, MouseButton::Seven),
            ];
            for (lines, positive, negative) in wheel {
                let button = if lines > 0 { positive } else { negative };
                for _ in 0..lines.unsigned_abs() {
                    let report = MouseEvent {
                        action: MouseAction::Press,
                        button: Some(button),
                        mods,
                        x: x as f32,
                        y: y as f32,
                    };
                    self.encode(&report, geometry, session);
                }
            }
        } else {
            if let Some(terminal) = session.terminal_mut() {
                terminal.scroll_viewport(-lines_y);
            }
            return Wheeled::Scrolled;
        }
        self.send(session);
        Wheeled::Sent
    }

    /// Adds a mouse report to the bytes to send.
    fn encode(&mut self, report: &MouseEvent, geometry: &MouseGeometry, session: &AttachedSession) {
        let Some(terminal) = session.terminal() else {
            return;
        };
        self.mouse.sync(terminal);
        let _ = self.mouse.set_geometry(geometry);
        let _ = self.mouse.set_any_button_pressed(!self.held.is_empty());
        let _ = self.mouse.encode(report, &mut self.bytes);
    }

    fn send(&mut self, session: &mut AttachedSession) {
        if !self.bytes.is_empty() {
            let _ = session.input(self.bytes.as_slice());
            self.bytes.clear();
        }
    }
}

/// Scrolls the viewport back to the live screen, as typing does.
fn to_live_screen(session: &mut AttachedSession) -> Sent {
    match session.terminal_mut() {
        Some(terminal) if !terminal.viewport_at_bottom() => {
            terminal.scroll_viewport_to_bottom();
            Sent::BytesAndScrolled
        }
        _ => Sent::Bytes,
    }
}

/// A button as terminals number it.
fn vt_button(button: PointerButton) -> MouseButton {
    match button {
        PointerButton::Left => MouseButton::Left,
        PointerButton::Middle => MouseButton::Middle,
        PointerButton::Right => MouseButton::Right,
    }
}
