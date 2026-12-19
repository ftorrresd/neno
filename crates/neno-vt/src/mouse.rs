//! Mouse input: libghostty-vt's mouse encoder turns pointer events into the
//! reports a program asked for (X10, normal, button-event or any-event
//! tracking, in the X10, UTF-8, SGR, URxvt or SGR-pixels format), and the
//! terminal modes a Client needs to decide where a mouse event goes.

use std::ptr::NonNull;

use crate::alloc::rust_allocator;
use crate::ffi::{self as term_ffi, GHOSTTY_OUT_OF_SPACE};
use crate::ffi_mouse as ffi;
use crate::{Error, Mods, Terminal, check};

/// `GHOSTTY_TERMINAL_DATA_MOUSE_TRACKING`.
const DATA_MOUSE_TRACKING: term_ffi::GhosttyTerminalData = 11;
/// `GHOSTTY_TERMINAL_DATA_MOUSE_SHIFT_CAPTURE`.
const DATA_MOUSE_SHIFT_CAPTURE: term_ffi::GhosttyTerminalData = 43;
/// `GHOSTTY_TERMINAL_DATA_VIEWPORT_ACTIVE`.
const DATA_VIEWPORT_ACTIVE: term_ffi::GhosttyTerminalData = 32;
/// `GHOSTTY_TERMINAL_DATA_SCROLLBAR`.
const DATA_SCROLLBAR: term_ffi::GhosttyTerminalData = 9;

/// What the mouse did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseAction {
    /// A button went down (also one wheel step: buttons 4 to 7).
    Press,
    /// A button came up.
    Release,
    /// The pointer moved.
    Motion,
}

/// A mouse button as terminals number them. The wheel is buttons 4 (up),
/// 5 (down), 6 (left) and 7 (right); 8 and up are extra buttons (back,
/// forward).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum MouseButton {
    /// The primary button.
    Left = 1,
    /// The secondary button.
    Right = 2,
    /// The wheel button.
    Middle = 3,
    /// Wheel up.
    Four = 4,
    /// Wheel down.
    Five = 5,
    /// Wheel left.
    Six = 6,
    /// Wheel right.
    Seven = 7,
    /// The first extra button (usually back).
    Eight = 8,
    /// The second extra button (usually forward).
    Nine = 9,
    /// Another extra button.
    Ten = 10,
    /// Another extra button.
    Eleven = 11,
}

/// One mouse event, in pixels from the frame's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseEvent {
    /// Press, release or motion.
    pub action: MouseAction,
    /// The button; `None` for motion with no button held.
    pub button: Option<MouseButton>,
    /// Modifiers held (Shift, Alt and Ctrl are reported).
    pub mods: Mods,
    /// Position.
    pub x: f32,
    /// Position.
    pub y: f32,
}

/// Where the grid is drawn, in physical pixels, so the encoder can turn
/// positions into cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseGeometry {
    /// The frame's width.
    pub width: u32,
    /// The frame's height.
    pub height: u32,
    /// One cell's width (not zero).
    pub cell_width: u32,
    /// One cell's height (not zero).
    pub cell_height: u32,
    /// Space left of the grid.
    pub padding_left: u32,
    /// Space above the grid.
    pub padding_top: u32,
    /// Space right of the grid.
    pub padding_right: u32,
    /// Space below the grid.
    pub padding_bottom: u32,
}

/// Encodes mouse events for one terminal. Motion is reported only when the
/// pointer reaches another cell (as in xterm), except in the SGR-pixels
/// format.
pub struct MouseEncoder {
    raw: NonNull<ffi::GhosttyMouseEncoderImpl>,
    event: NonNull<ffi::GhosttyMouseEventImpl>,
}

// SAFETY: the handles have no thread affinity; `&mut self` on every call
// and `!Sync` keep them on one thread at a time.
unsafe impl Send for MouseEncoder {}

impl MouseEncoder {
    /// Creates an encoder that reports nothing until it is synced with a
    /// terminal whose program turned tracking on.
    pub fn new() -> Result<MouseEncoder, Error> {
        let mut raw: ffi::GhosttyMouseEncoder = std::ptr::null_mut();
        // SAFETY: the allocator is static and `raw` is a valid out pointer.
        check(unsafe { ffi::ghostty_mouse_encoder_new(rust_allocator(), &mut raw) })?;
        let raw = NonNull::new(raw).ok_or(Error::OutOfMemory)?;
        let mut event: ffi::GhosttyMouseEvent = std::ptr::null_mut();
        // SAFETY: as above.
        let result = check(unsafe { ffi::ghostty_mouse_event_new(rust_allocator(), &mut event) });
        let event = match result.and_then(|()| NonNull::new(event).ok_or(Error::OutOfMemory)) {
            Ok(event) => event,
            Err(error) => {
                // SAFETY: `raw` was created above and is freed once.
                unsafe { ffi::ghostty_mouse_encoder_free(raw.as_ptr()) };
                return Err(error);
            }
        };
        let encoder = MouseEncoder { raw, event };
        let on = true;
        // SAFETY: TRACK_LAST_CELL takes a `bool*`, copied before returning.
        check(unsafe {
            ffi::ghostty_mouse_encoder_set(
                encoder.raw.as_ptr(),
                ffi::GHOSTTY_MOUSE_ENCODER_OPT_TRACK_LAST_CELL,
                (&raw const on).cast(),
            )
        })?;
        Ok(encoder)
    }

    /// Copies the terminal's tracking mode and report format into the
    /// encoder. Call it before encoding, since any output can change them.
    pub fn sync(&mut self, terminal: &Terminal) {
        // SAFETY: both handles are live. The only failure is a NULL handle.
        unsafe {
            ffi::ghostty_mouse_encoder_set_from_terminal(self.raw.as_ptr(), terminal.raw.as_ptr())
        };
    }

    /// Where the grid is drawn. Setting the same geometry again does
    /// nothing, so it can be set before every event.
    pub fn set_geometry(&mut self, geometry: &MouseGeometry) -> Result<(), Error> {
        let size = ffi::GhosttyMouseEncoderSize {
            size: std::mem::size_of::<ffi::GhosttyMouseEncoderSize>(),
            screen_width: geometry.width,
            screen_height: geometry.height,
            cell_width: geometry.cell_width,
            cell_height: geometry.cell_height,
            padding_top: geometry.padding_top,
            padding_bottom: geometry.padding_bottom,
            padding_right: geometry.padding_right,
            padding_left: geometry.padding_left,
        };
        // SAFETY: SIZE takes a `GhosttyMouseEncoderSize*`, copied before
        // returning.
        check(unsafe {
            ffi::ghostty_mouse_encoder_set(
                self.raw.as_ptr(),
                ffi::GHOSTTY_MOUSE_ENCODER_OPT_SIZE,
                (&raw const size).cast(),
            )
        })
    }

    /// Says whether a button is held, which decides whether button-event
    /// tracking (mode 1002) reports motion.
    pub fn set_any_button_pressed(&mut self, pressed: bool) -> Result<(), Error> {
        // SAFETY: ANY_BUTTON_PRESSED takes a `bool*`, copied before
        // returning.
        check(unsafe {
            ffi::ghostty_mouse_encoder_set(
                self.raw.as_ptr(),
                ffi::GHOSTTY_MOUSE_ENCODER_OPT_ANY_BUTTON_PRESSED,
                (&raw const pressed).cast(),
            )
        })
    }

    /// Forgets the cell of the last motion reported, so the next motion is
    /// reported even in that cell.
    pub fn reset(&mut self) {
        // SAFETY: the handle is live.
        unsafe { ffi::ghostty_mouse_encoder_reset(self.raw.as_ptr()) };
    }

    /// Appends the report for `event` to `out`: nothing when the program
    /// doesn't track this kind of event.
    pub fn encode(&mut self, event: &MouseEvent, out: &mut Vec<u8>) -> Result<(), Error> {
        let raw_event = self.event.as_ptr();
        let action = match event.action {
            MouseAction::Press => ffi::GHOSTTY_MOUSE_ACTION_PRESS,
            MouseAction::Release => ffi::GHOSTTY_MOUSE_ACTION_RELEASE,
            MouseAction::Motion => ffi::GHOSTTY_MOUSE_ACTION_MOTION,
        };
        let position = ffi::GhosttyMousePosition {
            x: event.x,
            y: event.y,
        };
        // SAFETY: the event handle is live and owns no borrowed data.
        unsafe {
            check(ffi::ghostty_mouse_event_set_action(raw_event, action))?;
            match event.button {
                Some(button) => check(ffi::ghostty_mouse_event_set_button(
                    raw_event,
                    button as i32,
                ))?,
                None => check(ffi::ghostty_mouse_event_clear_button(raw_event))?,
            }
            check(ffi::ghostty_mouse_event_set_mods(
                raw_event,
                event.mods.bits(),
            ))?;
            check(ffi::ghostty_mouse_event_set_position(raw_event, position))?;
        }
        let mut buf = [0u8; 128];
        let mut written = 0usize;
        // SAFETY: `buf` is writable for its length.
        let result = unsafe {
            ffi::ghostty_mouse_encoder_encode(
                self.raw.as_ptr(),
                raw_event,
                buf.as_mut_ptr(),
                buf.len(),
                &mut written,
            )
        };
        if result == GHOSTTY_OUT_OF_SPACE {
            let mut big = vec![0u8; written];
            // SAFETY: `big` has the size the encoder asked for.
            check(unsafe {
                ffi::ghostty_mouse_encoder_encode(
                    self.raw.as_ptr(),
                    raw_event,
                    big.as_mut_ptr(),
                    big.len(),
                    &mut written,
                )
            })?;
            out.extend_from_slice(&big[..written]);
            return Ok(());
        }
        check(result)?;
        out.extend_from_slice(&buf[..written]);
        Ok(())
    }
}

impl Drop for MouseEncoder {
    fn drop(&mut self) {
        // SAFETY: each handle is live and freed exactly once.
        unsafe {
            ffi::ghostty_mouse_event_free(self.event.as_ptr());
            ffi::ghostty_mouse_encoder_free(self.raw.as_ptr());
        }
    }
}

impl Terminal {
    /// Scrolls the viewport `lines` rows back through the scrollback
    /// (negative) or forward towards the live screen (positive), as far as
    /// there is to go.
    pub fn scroll_viewport(&mut self, lines: isize) {
        self.scroll_viewport_with(
            ffi::GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA,
            ffi::GhosttyTerminalScrollViewportValue::delta(lines),
        );
    }

    /// Scrolls the viewport down to the live screen.
    pub fn scroll_viewport_to_bottom(&mut self) {
        self.scroll_viewport_with(
            ffi::GHOSTTY_TERMINAL_SCROLL_VIEWPORT_BOTTOM,
            ffi::GhosttyTerminalScrollViewportValue::delta(0),
        );
    }

    /// Scrolls the viewport so that its top is `row` rows below the oldest
    /// row of the scrollback: 0 is the top, and a row at or below the top
    /// of the live screen shows the live screen.
    fn scroll_viewport_to_row(&mut self, row: usize) {
        self.scroll_viewport_with(
            ffi::GHOSTTY_TERMINAL_SCROLL_VIEWPORT_ROW,
            ffi::GhosttyTerminalScrollViewportValue::row(row),
        );
    }

    fn scroll_viewport_with(
        &mut self,
        tag: ffi::GhosttyTerminalScrollViewportTag,
        value: ffi::GhosttyTerminalScrollViewportValue,
    ) {
        let behavior = ffi::GhosttyTerminalScrollViewport { tag, value };
        // SAFETY: the handle is live; the value is passed by copy.
        unsafe { ffi::ghostty_terminal_scroll_viewport(self.raw.as_ptr(), behavior) };
    }

    /// The viewport's top row, counted from the oldest row of the
    /// scrollback, and the rows of scrollback and screen together.
    fn viewport_position(&self) -> Option<(usize, usize)> {
        let mut scrollbar = ffi::GhosttyTerminalScrollbar::default();
        // SAFETY: the handle is live and SCROLLBAR writes a
        // `GhosttyTerminalScrollbar`.
        let result = unsafe {
            term_ffi::ghostty_terminal_get(
                self.raw.as_ptr(),
                DATA_SCROLLBAR,
                (&raw mut scrollbar).cast(),
            )
        };
        (result == term_ffi::GHOSTTY_SUCCESS).then(|| {
            (
                usize::try_from(scrollbar.offset).unwrap_or(usize::MAX),
                usize::try_from(scrollbar.total).unwrap_or(usize::MAX),
            )
        })
    }

    /// Runs `resize` with libghostty-vt's viewport pin parked (see
    /// [`Terminal::park_viewport_pin`]). A viewport scrolled back is
    /// scrolled back again afterwards: to the same row when the width stays
    /// (the rows of the scrollback keep their places), else to the same
    /// share of the scrollback and screen, since rows rewrap.
    pub(crate) fn resize_with_parked_viewport_pin<T>(
        &mut self,
        resize: impl FnOnce(&mut Terminal) -> T,
    ) -> T {
        let scrolled_back = if self.viewport_at_bottom() {
            None
        } else {
            self.viewport_position()
        };
        let cols = self.size().0;
        let parked = self.park_viewport_pin();
        let result = resize(self);
        if parked && let Some((row, total)) = scrolled_back {
            let row = if self.size().0 == cols {
                row
            } else {
                let new_total = self.viewport_position().map_or(total, |(_, total)| total);
                row.saturating_mul(new_total) / total.max(1)
            };
            self.scroll_viewport_to_row(row);
        }
        result
    }

    /// Puts libghostty-vt's viewport pin on the oldest row of the
    /// scrollback, where it stays in a terminal whose viewport never moved,
    /// such as a Session worker's, and shows the live screen. Returns
    /// whether it could; see below.
    ///
    /// The pin is state no digest or snapshot shows, yet it changes what a
    /// resize does: a terminal that loses rows drops blank rows at the
    /// bottom of the screen instead of pushing them into the scrollback,
    /// but never a row that holds a pin. A restored snapshot leaves the pin
    /// on the top row of its screen (the history is prepended above it),
    /// and scrolling back leaves it on the row at the top of the viewport,
    /// also after scrolling down again; once the screen grows over that
    /// row, a later shrink puts blank rows into the scrollback that the
    /// worker's terminal trimmed. So every restore and resize parks it
    /// first.
    ///
    /// libghostty-vt has no call that moves the pin itself: scrolling to row
    /// 1 pins the viewport there, one row up moves that pin onto row 0
    /// (scrolling straight to row 0 or to the top doesn't move it), and
    /// scrolling to the bottom leaves it there. With fewer than two rows of
    /// scrollback this can't be done. A restored snapshot with exactly one
    /// keeps the pin on the top row of the screen, which a shrink reaches
    /// only once the screen grew over the row of scrollback and then
    /// shrinks to a single row (neno-vt's ignored test
    /// `a_restored_terminal_with_one_row_of_scrollback_trims_like_the_original`).
    /// Only the active screen's pin moves: the primary screen's, restored
    /// while the alternate screen was active, is parked by the first resize
    /// after the program leaves it.
    pub(crate) fn park_viewport_pin(&mut self) -> bool {
        if self.scrollback_rows() < 2 {
            return false;
        }
        self.scroll_viewport_to_row(1);
        self.scroll_viewport(-1);
        self.scroll_viewport_to_bottom();
        true
    }

    /// Whether the viewport shows the live screen (it isn't scrolled back).
    pub fn viewport_at_bottom(&self) -> bool {
        let mut at_bottom = true;
        // SAFETY: the handle is live and VIEWPORT_ACTIVE writes a `bool`.
        let result = unsafe {
            term_ffi::ghostty_terminal_get(
                self.raw.as_ptr(),
                DATA_VIEWPORT_ACTIVE,
                (&raw mut at_bottom).cast(),
            )
        };
        result != term_ffi::GHOSTTY_SUCCESS || at_bottom
    }

    /// Whether the program turned on any mouse tracking mode (X10, normal,
    /// button-event or any-event): then mouse events are reported to it
    /// instead of selecting text.
    pub fn mouse_tracking(&self) -> bool {
        let mut on = false;
        // SAFETY: the handle is live and MOUSE_TRACKING writes a `bool`.
        let result = unsafe {
            term_ffi::ghostty_terminal_get(
                self.raw.as_ptr(),
                DATA_MOUSE_TRACKING,
                (&raw mut on).cast(),
            )
        };
        result == term_ffi::GHOSTTY_SUCCESS && on
    }

    /// Whether the program wants mouse reports with Shift held (xterm's
    /// XTSHIFTESCAPE, `CSI > Ps s`); `None` if it never said. Unless it
    /// said yes, Shift bypasses mouse tracking so text can be selected.
    pub fn mouse_shift_capture(&self) -> Option<bool> {
        let mut capture = false;
        // SAFETY: the handle is live and MOUSE_SHIFT_CAPTURE writes a
        // `bool` (or nothing, with GHOSTTY_NO_VALUE).
        let result = unsafe {
            term_ffi::ghostty_terminal_get(
                self.raw.as_ptr(),
                DATA_MOUSE_SHIFT_CAPTURE,
                (&raw mut capture).cast(),
            )
        };
        (result == term_ffi::GHOSTTY_SUCCESS).then_some(capture)
    }

    /// The report for the window gaining (`true`) or losing keyboard focus
    /// (`CSI I`, `CSI O`), if the program asked for them (mode 1004).
    pub fn focus_report(&self, focused: bool) -> Option<&'static [u8]> {
        self.dec_mode(1004)
            .then_some(if focused { b"\x1b[I" } else { b"\x1b[O" })
    }
}
