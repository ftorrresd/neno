//! Selection and the clipboard in a Host's window (ticket 24).
//!
//! - The left button selects: drag over cells, two clicks select a word,
//!   three a line, Ctrl+Alt drags a block. Letting go puts the selection on
//!   the primary selection, as other terminals on Linux do. While a program
//!   has asked for mouse reports only a Shift drag selects; the rest is the
//!   program's (ticket 23). Typing clears the selection.
//! - Ctrl+Shift+C copies the selection. Ctrl+Shift+V pastes the clipboard,
//!   the middle button the primary selection: the window asks the platform
//!   for the text and sends it when it comes, encoded for the program
//!   (bracketed when it turned on mode 2004, with the control characters
//!   that could break out of the bracket removed). Only with Control.
//! - Programs write the clipboard with OSC 52. A Session's worker passes
//!   writes on only to the Client in Control; the window takes them while
//!   it holds Control, unless its Host's `clipboard-write` is off.
//!   Programs never read the clipboard: the worker answers no OSC 52
//!   query, and the window reads the clipboard only to paste.
//!
//! The keys are the defaults of `clipboard.copy` and `clipboard.paste`
//! (neno-commands); the `[keys]` table and the other commands come with
//! the window's command routing (tickets 25 and 29).

use std::time::Duration;

use neno_commands::{KeyBindings, Registry, ids};
use neno_platform::Clipboard;
use neno_proto::{ClipboardLocation, ClipboardWrite};
use neno_render::ui::{KeyInput, PointerButton, PointerEvent};
use neno_vt::{
    ClickSettings, KeyAction, KeyEvent, Mods, PointerAt, SelectionLayout, Terminal, encode_paste,
};

use super::Connection;
use crate::app::surface::Surface;
use crate::app::tab::Tab;

/// Presses at most this far apart in time make a double or triple click.
const MULTI_CLICK: Duration = Duration::from_millis(500);

/// The largest paste sent, in bytes after encoding. A Session's worker
/// drops input that doesn't fit its 256 KiB queue to the shell whole, so
/// a larger paste would vanish without a word; it is refused instead.
const PASTE_MAX: usize = 192 * 1024;

/// The DEC modes in which a program takes the pointer: X10, normal,
/// button-event and any-event mouse tracking.
const MOUSE_MODES: [u16; 4] = [9, 1000, 1002, 1003];

/// MIME types of clipboard text, in the order a program's OSC 52 write is
/// read.
const TEXT_TYPES: [&str; 2] = ["text/plain;charset=utf-8", "text/plain"];

/// The window's selection and clipboard state.
pub(super) struct ClipboardState {
    bindings: KeyBindings,
    /// The left button went down over the terminal for a selection.
    selecting: bool,
    /// A paste waiting for the clipboard's text.
    paste: Option<Paste>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Paste {
    tab: u64,
    clipboard: Clipboard,
}

/// What a key does here.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClipboardKey {
    Copy,
    Paste,
}

impl ClipboardState {
    pub fn new() -> ClipboardState {
        ClipboardState {
            bindings: KeyBindings::defaults(&Registry::builtin()),
            selecting: false,
            paste: None,
        }
    }

    fn command(&self, key: &KeyEvent) -> Option<ClipboardKey> {
        // A release belongs to whatever its press did.
        let press = KeyEvent {
            action: KeyAction::Press,
            ..key.clone()
        };
        let event = KeyInput::from_vt(&press)?.event?;
        match self.bindings.command_for(&event)?.as_str() {
            ids::CLIPBOARD_COPY => Some(ClipboardKey::Copy),
            ids::CLIPBOARD_PASTE => Some(ClipboardKey::Paste),
            _ => None,
        }
    }
}

impl Connection {
    /// Takes `key` if it copies or pastes; `false` leaves it to the
    /// terminal.
    pub(super) fn clipboard_key(&mut self, key: &KeyEvent, surface: &mut dyn Surface) -> bool {
        let Some(command) = self.clipboard.command(key) else {
            return false;
        };
        if key.action == KeyAction::Release {
            return true;
        }
        match command {
            ClipboardKey::Copy => self.copy(surface),
            ClipboardKey::Paste => self.paste(Clipboard::Standard, surface),
        }
        true
    }

    /// A key or text went to the active Tab's program: the selection goes.
    pub(super) fn typed(&mut self, surface: &mut dyn Surface) {
        if let Some(terminal) = self.active_terminal()
            && terminal.has_selection()
        {
            terminal.clear_selection();
            surface.request_redraw();
        }
    }

    /// The pointer over the window.
    pub(super) fn pointer(&mut self, event: PointerEvent, mods: Mods, surface: &mut dyn Surface) {
        let (pad, _, cell_width, cell_height) = self.view.first_cell();
        let (grid, height) = (self.grid, surface.size().1);
        let at = |x: f64, y: f64| PointerAt {
            col: cell_index(x, pad, cell_width, grid.cols),
            row: cell_index(y, pad, cell_height, grid.rows),
            x,
            y,
        };
        let Connection {
            tabs,
            active,
            clipboard: state,
            ..
        } = self;
        let Some(terminal) = terminal_of(tabs, *active) else {
            return;
        };
        let program_has_pointer =
            MOUSE_MODES.iter().any(|mode| terminal.dec_mode(*mode)) && !mods.contains(Mods::SHIFT);
        match event {
            PointerEvent::Pressed {
                x,
                y,
                button: PointerButton::Left,
                time,
            } => {
                if program_has_pointer {
                    terminal.cancel_select();
                    state.selecting = false;
                    return;
                }
                let settings = ClickSettings {
                    repeat_interval: MULTI_CLICK,
                    repeat_distance: f64::from(cell_width),
                };
                if let Err(error) = terminal.select_press(at(x, y), time, &settings) {
                    eprintln!("neno: cannot select: {error}");
                }
                state.selecting = true;
                surface.request_redraw();
            }
            PointerEvent::Moved { x, y } if state.selecting => {
                let layout = SelectionLayout {
                    columns: u32::from(grid.cols),
                    cell_width,
                    padding_left: pad,
                    height,
                };
                let block = mods.contains(Mods::CTRL | Mods::ALT);
                if let Err(error) = terminal.select_drag(at(x, y), &layout, block) {
                    eprintln!("neno: cannot select: {error}");
                }
                surface.request_redraw();
            }
            PointerEvent::Released {
                x,
                y,
                button: PointerButton::Left,
            } if state.selecting => {
                let at = at(x, y);
                terminal.select_release(Some((at.col, at.row)));
                state.selecting = false;
                if let Ok(Some(text)) = terminal.selection_text()
                    && !text.is_empty()
                {
                    surface.set_clipboard(Clipboard::Primary, text);
                }
            }
            PointerEvent::Pressed {
                button: PointerButton::Middle,
                ..
            } if !program_has_pointer => self.paste(Clipboard::Primary, surface),
            _ => {}
        }
    }

    /// Text from a clipboard, as asked for to paste.
    pub(super) fn clipboard_text(
        &mut self,
        clipboard: Clipboard,
        text: Option<String>,
        surface: &mut dyn Surface,
    ) {
        // Only the answer to the paste asked for last: nothing else reads
        // the clipboard.
        let Some(paste) = self.clipboard.paste.take_if(|p| p.clipboard == clipboard) else {
            return;
        };
        let Some(text) = text.filter(|text| !text.is_empty()) else {
            return;
        };
        let Some(session) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == paste.tab)
            .and_then(|tab| tab.attached())
            .filter(|session| session.in_control())
        else {
            return;
        };
        let Some(terminal) = session.terminal_mut() else {
            return;
        };
        let bytes = encode_paste(&text, terminal.dec_mode(2004));
        if bytes.len() > PASTE_MAX {
            eprintln!(
                "neno: not pasted: {} KiB is more than a paste can be ({} KiB)",
                bytes.len() / 1024,
                PASTE_MAX / 1024
            );
            return;
        }
        let selected = terminal.has_selection();
        terminal.clear_selection();
        if let Err(error) = session.input(bytes) {
            eprintln!("neno: not pasted: {error}");
        }
        if selected {
            surface.request_redraw();
        }
    }

    /// Programs' clipboard writes from a Tab's Session (OSC 52).
    pub(super) fn clipboard_writes(
        &mut self,
        tab: u64,
        writes: Vec<ClipboardWrite>,
        surface: &mut dyn Surface,
    ) {
        if writes.is_empty() || !self.host.clipboard_write {
            return;
        }
        let in_control = self
            .tabs
            .iter_mut()
            .find(|t| t.id == tab)
            .and_then(|t| t.attached())
            .is_some_and(|session| session.in_control());
        if !in_control {
            return;
        }
        for write in writes {
            let clipboard = match ClipboardLocation::try_from(write.location) {
                Ok(ClipboardLocation::Standard) => Clipboard::Standard,
                Ok(ClipboardLocation::Selection | ClipboardLocation::Primary) => Clipboard::Primary,
                Err(_) => continue,
            };
            // No contents clears the clipboard.
            let text = if write.contents.is_empty() {
                String::new()
            } else {
                let content = TEXT_TYPES.iter().find_map(|mime| {
                    write
                        .contents
                        .iter()
                        .find(|content| content.mime.eq_ignore_ascii_case(mime))
                });
                match content {
                    Some(content) => String::from_utf8_lossy(&content.data).into_owned(),
                    None => continue,
                }
            };
            surface.set_clipboard(clipboard, text);
        }
    }

    fn copy(&mut self, surface: &mut dyn Surface) {
        let Some(terminal) = self.active_terminal() else {
            return;
        };
        match terminal.selection_text() {
            Ok(Some(text)) if !text.is_empty() => surface.set_clipboard(Clipboard::Standard, text),
            Ok(_) => {}
            Err(error) => eprintln!("neno: cannot copy: {error}"),
        }
    }

    fn paste(&mut self, clipboard: Clipboard, surface: &mut dyn Surface) {
        let Some(tab) = self.active else {
            return;
        };
        let in_control = self
            .active_tab_mut()
            .and_then(|t| t.attached())
            .is_some_and(|session| session.in_control());
        // A window without Control can't type (ticket 29 says so).
        if in_control {
            self.clipboard.paste = Some(Paste { tab, clipboard });
            surface.read_clipboard(clipboard);
        }
    }

    fn active_terminal(&mut self) -> Option<&mut Terminal> {
        terminal_of(&mut self.tabs, self.active)
    }
}

/// The terminal of Tab `id`, while its Session is attached.
fn terminal_of(tabs: &mut [Tab], id: Option<u64>) -> Option<&mut Terminal> {
    let tab = tabs.iter_mut().find(|tab| Some(tab.id) == id)?;
    tab.attached()?.terminal_mut()
}

/// The cell under `position` along one axis: cells of `size` pixels after
/// `padding`, clamped to the `count` there are.
fn cell_index(position: f64, padding: u32, size: u32, count: u16) -> u16 {
    let index = ((position - f64::from(padding)) / f64::from(size.max(1))).floor();
    if index.is_nan() || index < 0.0 {
        0
    } else {
        (index as u64).min(u64::from(count.saturating_sub(1))) as u16
    }
}
