//! Selection and the clipboard in a Host's window.
//!
//! - The left button selects: drag over cells, two clicks select a word,
//!   three a line, Ctrl+Alt drags a block. Letting go puts the selection on
//!   the primary selection, as other terminals on Linux do. While a program
//!   has asked for mouse reports only a Shift drag selects (unless it asked
//!   for Shift too); the rest is reported to it (`Input`), and
//!   so is the wheel. Typing clears the selection.
//! - `clipboard.copy` (Ctrl+Shift+C) copies the selection;
//!   `clipboard.paste` (Ctrl+Shift+V) pastes the clipboard (an image
//!   alone on it is Dropped instead: `image_paste.rs`), the middle
//!   button the primary selection: the window asks the platform
//!   for the text and sends it when it comes, encoded for the program
//!   (bracketed when it turned on mode 2004, with the control characters
//!   that could break out of the bracket removed). Only with Control.
//!   Ctrl+V is never taken: it is a key for the program (vim's
//!   visual-block mode).
//! - Programs write the clipboard with OSC 52. A Session's worker passes
//!   writes on only to the Client in Control; the window takes them while
//!   it holds Control, unless its Host's `clipboard-write` is off.
//!   Programs never read the clipboard: the worker answers no OSC 52
//!   query, and the window reads the clipboard only to paste.

use std::time::Duration;

use neno_platform::{Clipboard, ScrollDelta};
use neno_proto::{ClipboardLocation, ClipboardWrite};
use neno_render::ui::{PointerButton, PointerEvent};
use neno_vt::{ClickSettings, Mods, PointerAt, SelectionLayout, Terminal, encode_paste};

use super::{Window, active_session};
use crate::app::input::{Input, Wheeled};
use crate::app::surface::Surface;
use crate::app::tab::Tab;

/// Presses at most this far apart in time make a double or triple click.
const MULTI_CLICK: Duration = Duration::from_millis(500);

/// The largest paste sent, in bytes after encoding. A Session's worker
/// drops input that doesn't fit its 256 KiB queue to the shell whole, so
/// a larger paste would vanish without a word; it is refused instead.
const PASTE_MAX: usize = 192 * 1024;

/// MIME types of clipboard text, in the order a program's OSC 52 write is
/// read.
const TEXT_TYPES: [&str; 2] = ["text/plain;charset=utf-8", "text/plain"];

/// The window's selection and clipboard state.
#[derive(Default)]
pub(super) struct ClipboardState {
    /// The left button went down over the terminal for a selection.
    selecting: bool,
    /// A paste waiting for the clipboard's text (or image).
    pub(super) paste: Option<Paste>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Paste {
    /// The Tab it goes to.
    pub tab: u64,
    pub clipboard: Clipboard,
}

impl Window {
    /// A key or text went to the active Tab's program: the selection goes.
    pub(super) fn typed(&mut self, surface: &mut dyn Surface) {
        if let Some(terminal) = self.active_terminal()
            && terminal.has_selection()
        {
            terminal.clear_selection();
            surface.request_redraw();
        }
    }

    /// The pointer over the terminal, in the terminal area's coordinates
    /// (the title bar's widgets had it first): the program's while it has
    /// the pointer (mouse reports), else selection. The wheel
    /// goes to the program or scrolls (`Input::scroll`).
    pub(super) fn terminal_pointer(
        &mut self,
        event: PointerEvent,
        mods: Mods,
        scroll: Option<ScrollDelta>,
        surface: &mut dyn Surface,
    ) {
        let (_, _, cell_width, cell_height) = self.view.first_cell();
        let pad = self.view.padding();
        let (grid, height) = (self.grid, self.view.ui().terminal_area().height);
        let geometry = self.view.mouse_geometry(grid);
        let at = |x: f64, y: f64| PointerAt {
            col: cell_index(x, pad, cell_width, grid.cols),
            row: cell_index(y, pad, cell_height, grid.rows),
            x,
            y,
        };
        let Window {
            tabs,
            active,
            clipboard: state,
            input,
            ..
        } = self;
        input.track(&event);
        let Some(session) = active_session(tabs, *active) else {
            return;
        };
        if let PointerEvent::Scrolled { x, y, lines } = event {
            let delta = scroll.unwrap_or(ScrollDelta::Lines { x: 0.0, y: lines });
            if input.scroll((x, y), delta, mods, &geometry, session) == Wheeled::Scrolled {
                surface.request_redraw();
            }
            return;
        }
        let Some(terminal) = session.terminal() else {
            return;
        };
        let program_has_pointer = Input::program_has_pointer(terminal, mods);
        // A selection started before keeps the drag that makes it.
        let selection_drag = state.selecting
            && matches!(
                event,
                PointerEvent::Moved { .. }
                    | PointerEvent::Released {
                        button: PointerButton::Left,
                        ..
                    }
            );
        if program_has_pointer && !selection_drag {
            if let PointerEvent::Pressed {
                button: PointerButton::Left,
                ..
            } = event
                && let Some(terminal) = session.terminal_mut()
            {
                terminal.cancel_select();
                state.selecting = false;
            }
            input.report(&event, mods, &geometry, session);
            return;
        }
        let Some(terminal) = session.terminal_mut() else {
            return;
        };
        match event {
            PointerEvent::Pressed {
                x,
                y,
                button: PointerButton::Left,
                time,
            } => {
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
            } => self.paste(Clipboard::Primary, surface),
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
        let allowed = (self.tabs.iter())
            .find(|t| t.id == tab)
            .is_some_and(|t| t.connection().host().clipboard_write);
        if writes.is_empty() || !allowed {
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

    /// Puts the selection on the clipboard.
    pub(super) fn copy(&mut self, surface: &mut dyn Surface) {
        let Some(terminal) = self.active_terminal() else {
            return;
        };
        match terminal.selection_text() {
            Ok(Some(text)) if !text.is_empty() => surface.set_clipboard(Clipboard::Standard, text),
            Ok(_) => {}
            Err(error) => eprintln!("neno: cannot copy: {error}"),
        }
    }

    /// Pastes the text on `clipboard` into the active Tab, once the
    /// platform brings it.
    pub(super) fn paste(&mut self, clipboard: Clipboard, surface: &mut dyn Surface) {
        let Some(tab) = self.active else {
            return;
        };
        let in_control = self
            .active_tab_mut()
            .and_then(|t| t.attached())
            .is_some_and(|session| session.in_control());
        // A window without Control can't type.
        if in_control {
            self.clipboard.paste = Some(Paste { tab, clipboard });
            match clipboard {
                // Text, else an image to Drop.
                Clipboard::Standard => surface.read_paste(),
                Clipboard::Primary => surface.read_clipboard(clipboard),
            }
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
