//! Input from a window to its active Tab's Session: keys (unless neno
//! takes them for a command), the mouse in the modes the program asked
//! for, the wheel, and focus reports.
//!
//! - Keys go through the `[keys]` bindings first. A key bound to a command
//!   never reaches the terminal, nor do its repeats and its release (which
//!   the Kitty keyboard protocol would otherwise report); every other key
//!   is encoded for the terminal's modes (cursor and keypad modes, the
//!   Kitty keyboard protocol) by libghostty-vt's key encoder.
//! - The mouse is reported while the program tracks it, as libghostty-vt's
//!   mouse encoder formats it, except with Shift held (kept for selecting
//!   text) unless the program asked for Shift too (XTSHIFTESCAPE).
//! - The wheel scrolls three lines a notch (touchpads by the pixel): wheel
//!   buttons while the program tracks the mouse, arrow keys for
//!   full-screen programs (alternate scroll mode), else the viewport
//!   through the scrollback.

use neno_client_core::bridge::AttachedSession;
use neno_commands::{KeyBindings, KeyRoute, Registry};
use neno_platform::{MouseButton, PointerAction, PointerEvent, ScrollDelta};
use neno_render::ui::KeyInput;
use neno_vt::{
    Key, KeyAction, KeyEncoder, KeyEvent, Mods, MouseAction, MouseButton as VtButton, MouseEncoder,
    MouseEvent, MouseGeometry, Screen,
};

/// Lines a wheel notch scrolls.
const LINES_PER_NOTCH: f64 = 3.0;

/// xterm's alternate scroll mode: the wheel sends arrow keys on the
/// alternate screen.
const ALTERNATE_SCROLL: u16 = 1007;

/// DECCKM: cursor keys send application sequences.
const CURSOR_KEYS: u16 = 1;

/// What a pointer event did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pointed {
    /// Nothing for the terminal: the program doesn't track the mouse (or
    /// Shift bypasses it). Selection takes these (ticket 24).
    Unreported,
    /// It was sent to the program.
    Reported,
    /// The viewport scrolled: draw again.
    Scrolled,
}

/// A window's input state, for whichever Tab is active.
pub(crate) struct Input {
    bindings: KeyBindings,
    /// Keys whose press neno took: their repeats and release are its too.
    taken: Vec<Key>,
    keys: KeyEncoder,
    mouse: MouseEncoder,
    /// Buttons held, in the order pressed.
    held: Vec<MouseButton>,
    /// Scrolling not yet a whole line, in lines.
    pending: (f64, f64),
    bytes: Vec<u8>,
}

impl Input {
    /// Input with the default key bindings.
    pub fn new() -> Input {
        Input {
            bindings: KeyBindings::defaults(&Registry::builtin()),
            taken: Vec::new(),
            keys: KeyEncoder::new().expect("a key encoder"),
            mouse: MouseEncoder::new().expect("a mouse encoder"),
            held: Vec::new(),
            pending: (0.0, 0.0),
            bytes: Vec::new(),
        }
    }

    /// Uses `bindings` from now on (the config file's `[keys]`).
    #[allow(dead_code)] // The config's `[keys]` reach windows with ticket 31.
    pub fn set_bindings(&mut self, bindings: KeyBindings) {
        self.bindings = bindings;
    }

    /// Where a key goes; `None` when neno took its press, so it goes
    /// nowhere. With the palette open, every key is the palette's.
    pub fn route(&mut self, key: &KeyEvent, palette_open: bool) -> Option<KeyRoute> {
        if key.action == KeyAction::Release {
            let taken = self.taken.iter().position(|k| *k == key.key);
            return match taken {
                Some(i) => {
                    self.taken.swap_remove(i);
                    None
                }
                None => Some(KeyRoute::Terminal),
            };
        }
        let route = KeyInput::from_vt(key)
            .and_then(|input| input.event)
            .map_or(KeyRoute::Terminal, |event| {
                self.bindings.route(&event, palette_open)
            });
        let taken = self.taken.iter().position(|k| *k == key.key);
        match (route, taken) {
            // Held down after its modifiers came up: still neno's.
            (KeyRoute::Terminal, Some(_)) if key.action == KeyAction::Repeat => None,
            // Pressed again (its release went elsewhere): the program's.
            (route @ KeyRoute::Terminal, Some(i)) => {
                self.taken.swap_remove(i);
                Some(route)
            }
            (route @ KeyRoute::Terminal, None) => Some(route),
            (route, taken) => {
                if taken.is_none() {
                    self.taken.push(key.key);
                }
                Some(route)
            }
        }
    }

    /// Forgets keys held when the window loses focus: their releases go
    /// elsewhere.
    pub fn focus_lost(&mut self) {
        self.taken.clear();
        self.held.clear();
    }

    /// Sends a key to the program, encoded for the terminal's modes.
    /// Returns whether the viewport went back to the live screen (draw
    /// again).
    pub fn key(&mut self, key: &KeyEvent, session: &mut AttachedSession) -> bool {
        let Some(terminal) = session.terminal() else {
            return false;
        };
        self.keys.sync(terminal);
        self.bytes.clear();
        if self.keys.encode(key, &mut self.bytes).is_err() || self.bytes.is_empty() {
            return false;
        }
        // Refused while another Client holds Control (ticket 29) or the
        // link is congested: never sent late.
        let _ = session.input(self.bytes.as_slice());
        to_live_screen(session)
    }

    /// Sends text typed or composed. Returns whether the viewport went
    /// back to the live screen.
    pub fn text(&mut self, text: &str, session: &mut AttachedSession) -> bool {
        if text.is_empty() {
            return false;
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

    /// Handles a pointer event over the terminal, whose grid is drawn at
    /// `geometry`.
    pub fn pointer(
        &mut self,
        event: &PointerEvent,
        geometry: &MouseGeometry,
        session: &mut AttachedSession,
    ) -> Pointed {
        match event.action {
            PointerAction::Pressed(button) => {
                if !self.held.contains(&button) {
                    self.held.push(button);
                }
            }
            PointerAction::Released(button) => self.held.retain(|b| *b != button),
            _ => {}
        }
        if let PointerAction::Scrolled(delta) = event.action {
            return self.scroll(event, delta, geometry, session);
        }
        let Some(terminal) = session.terminal() else {
            return Pointed::Unreported;
        };
        let shift_bypasses =
            event.mods.contains(Mods::SHIFT) && terminal.mouse_shift_capture() != Some(true);
        if !terminal.mouse_tracking() || shift_bypasses {
            return Pointed::Unreported;
        }
        let (action, button) = match event.action {
            PointerAction::Pressed(button) => (MouseAction::Press, vt_button(button)),
            PointerAction::Released(button) => (MouseAction::Release, vt_button(button)),
            PointerAction::Moved => (
                MouseAction::Motion,
                // The button a drag reports: the first one held, in
                // terminals' numbering.
                self.held
                    .iter()
                    .filter_map(|b| vt_button(*b))
                    .min_by_key(|b| *b as i32),
            ),
            // Leaving isn't reported.
            _ => return Pointed::Reported,
        };
        if action != MouseAction::Motion && button.is_none() {
            // A button terminals have no number for.
            return Pointed::Reported;
        }
        self.mouse.sync(terminal);
        let _ = self.mouse.set_geometry(geometry);
        let _ = self.mouse.set_any_button_pressed(!self.held.is_empty());
        let report = MouseEvent {
            action,
            button,
            mods: event.mods,
            x: event.x as f32,
            y: event.y as f32,
        };
        self.bytes.clear();
        if self.mouse.encode(&report, &mut self.bytes).is_ok() && !self.bytes.is_empty() {
            let _ = session.input(self.bytes.as_slice());
        }
        Pointed::Reported
    }

    fn scroll(
        &mut self,
        event: &PointerEvent,
        delta: ScrollDelta,
        geometry: &MouseGeometry,
        session: &mut AttachedSession,
    ) -> Pointed {
        let (x, y) = match delta {
            ScrollDelta::Lines { x, y } => (x, y * LINES_PER_NOTCH),
            ScrollDelta::Pixels { x, y } => (
                x / f64::from(geometry.cell_width.max(1)),
                y / f64::from(geometry.cell_height.max(1)),
            ),
        };
        let lines = |pending: &mut f64, delta: f64| {
            *pending += delta;
            let whole = pending.trunc();
            *pending -= whole;
            whole as isize
        };
        let lines_x = lines(&mut self.pending.0, x);
        let lines_y = lines(&mut self.pending.1, y);
        if lines_x == 0 && lines_y == 0 {
            return Pointed::Reported;
        }
        let Some(terminal) = session.terminal() else {
            return Pointed::Unreported;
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
            self.mouse.sync(terminal);
            let _ = self.mouse.set_geometry(geometry);
            let _ = self.mouse.set_any_button_pressed(!self.held.is_empty());
            let wheel = [
                (lines_y, VtButton::Four, VtButton::Five),
                (lines_x, VtButton::Six, VtButton::Seven),
            ];
            for (lines, positive, negative) in wheel {
                let button = if lines > 0 { positive } else { negative };
                for _ in 0..lines.unsigned_abs() {
                    let report = MouseEvent {
                        action: MouseAction::Press,
                        button: Some(button),
                        mods: event.mods,
                        x: event.x as f32,
                        y: event.y as f32,
                    };
                    let _ = self.mouse.encode(&report, &mut self.bytes);
                }
            }
        } else {
            let Some(terminal) = session.terminal_mut() else {
                return Pointed::Unreported;
            };
            terminal.scroll_viewport(-lines_y);
            return Pointed::Scrolled;
        }
        if !self.bytes.is_empty() {
            let _ = session.input(self.bytes.as_slice());
        }
        Pointed::Reported
    }
}

/// Scrolls the viewport back to the live screen, as typing does. Returns
/// whether it moved.
fn to_live_screen(session: &mut AttachedSession) -> bool {
    match session.terminal_mut() {
        Some(terminal) if !terminal.viewport_at_bottom() => {
            terminal.scroll_viewport_to_bottom();
            true
        }
        _ => false,
    }
}

/// A button as terminals number it.
fn vt_button(button: MouseButton) -> Option<VtButton> {
    Some(match button {
        MouseButton::Left => VtButton::Left,
        MouseButton::Middle => VtButton::Middle,
        MouseButton::Right => VtButton::Right,
        MouseButton::Back => VtButton::Eight,
        MouseButton::Forward => VtButton::Nine,
        MouseButton::Other(6) => VtButton::Ten,
        MouseButton::Other(7) => VtButton::Eleven,
        MouseButton::Other(_) => return None,
    })
}
