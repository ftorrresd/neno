//! Selecting text with the pointer, copying the selection out, and encoding
//! pasted text: what a Client does with its replica terminal.
//!
//! libghostty-vt's selection gesture turns pointer presses and drags into
//! selections the way Ghostty does: a press and drag selects cells, a
//! double click words and a triple click lines (each extended by dragging),
//! with Ghostty's word boundaries. The selection belongs to the terminal's
//! active screen and follows its text as output arrives; the render state
//! marks the selected cells for drawing.

use std::ptr::NonNull;
use std::time::Duration;

use crate::alloc::rust_allocator;
use crate::ffi;
use crate::ffi_selection as sel;
use crate::{Error, Terminal, check, vec_writer};

/// Where the pointer is over a terminal: the cell of the viewport under it,
/// and its position in pixels from the top-left corner of the terminal's
/// surface (padding included).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerAt {
    /// The column under the pointer (clamped to the terminal).
    pub col: u16,
    /// The viewport row under the pointer (clamped to the terminal).
    pub row: u16,
    /// Horizontal position in pixels.
    pub x: f64,
    /// Vertical position in pixels.
    pub y: f64,
}

/// What makes presses a double or triple click.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClickSettings {
    /// The longest time between presses of one multiple click.
    pub repeat_interval: Duration,
    /// The farthest, in pixels, a press of a multiple click may be from the
    /// first (a cell's width is a good choice).
    pub repeat_distance: f64,
}

/// How a terminal is laid out on its surface, for dragging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionLayout {
    /// Columns drawn.
    pub columns: u32,
    /// The width of a cell in pixels.
    pub cell_width: u32,
    /// Pixels left of the first column.
    pub padding_left: u32,
    /// The height of the terminal's surface in pixels.
    pub height: u32,
}

/// A terminal's selection gesture and its reusable events. It lives inside
/// the [`Terminal`] and is freed after it (see `Drop`).
pub(crate) struct Gesture {
    raw: NonNull<sel::GhosttySelectionGestureImpl>,
    press: NonNull<sel::GhosttySelectionGestureEventImpl>,
    drag: NonNull<sel::GhosttySelectionGestureEventImpl>,
    release: NonNull<sel::GhosttySelectionGestureEventImpl>,
}

impl Gesture {
    fn new() -> Result<Gesture, Error> {
        let mut raw: sel::GhosttySelectionGesture = std::ptr::null_mut();
        // SAFETY: the allocator is static and `raw` is a valid place for
        // the handle.
        check(unsafe { sel::ghostty_selection_gesture_new(rust_allocator(), &mut raw) })?;
        let raw = NonNull::new(raw).ok_or(Error::OutOfMemory)?;
        let event = |kind| -> Result<_, Error> {
            let mut event: sel::GhosttySelectionGestureEvent = std::ptr::null_mut();
            // SAFETY: as above, for an event of a valid type.
            check(unsafe {
                sel::ghostty_selection_gesture_event_new(rust_allocator(), &mut event, kind)
            })?;
            NonNull::new(event).ok_or(Error::OutOfMemory)
        };
        // Built one by one so that whatever was made is freed on failure.
        let mut gesture = PartialGesture {
            raw: Some(raw),
            events: Vec::new(),
        };
        for kind in [
            sel::GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_PRESS,
            sel::GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_DRAG,
            sel::GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_RELEASE,
        ] {
            gesture.events.push(event(kind)?);
        }
        let release = gesture.events.pop().expect("three events");
        let drag = gesture.events.pop().expect("three events");
        let press = gesture.events.pop().expect("three events");
        let raw = gesture.raw.take().expect("made above");
        Ok(Gesture {
            raw,
            press,
            drag,
            release,
        })
    }
}

/// A gesture being made: frees what it holds if making the rest fails.
struct PartialGesture {
    raw: Option<NonNull<sel::GhosttySelectionGestureImpl>>,
    events: Vec<NonNull<sel::GhosttySelectionGestureEventImpl>>,
}

impl Drop for PartialGesture {
    fn drop(&mut self) {
        for event in self.events.drain(..) {
            // SAFETY: made by `ghostty_selection_gesture_event_new`, freed once.
            unsafe { sel::ghostty_selection_gesture_event_free(event.as_ptr()) };
        }
        if let Some(raw) = self.raw.take() {
            // SAFETY: a new gesture holds no terminal state, so NULL is fine.
            unsafe { sel::ghostty_selection_gesture_free(raw.as_ptr(), std::ptr::null_mut()) };
        }
    }
}

impl Drop for Gesture {
    fn drop(&mut self) {
        for event in [self.press, self.drag, self.release] {
            // SAFETY: made by `ghostty_selection_gesture_event_new`, freed once.
            unsafe { sel::ghostty_selection_gesture_event_free(event.as_ptr()) };
        }
        // SAFETY: a gesture is only dropped with its terminal, after
        // `Terminal::drop` freed the terminal (fields drop after `drop`),
        // and the header says to pass NULL then: the terminal's pages have
        // released the gesture's tracked references already.
        unsafe { sel::ghostty_selection_gesture_free(self.raw.as_ptr(), std::ptr::null_mut()) };
    }
}

impl Terminal {
    /// A press of the primary button at `at`, at `time` (any monotonic
    /// clock). Returns the click count: 1, 2 for a double click (selects the
    /// word), 3 for a triple click (selects the line). A single click
    /// selects nothing and clears the selection.
    pub fn select_press(
        &mut self,
        at: PointerAt,
        time: Duration,
        clicks: &ClickSettings,
    ) -> Result<u8, Error> {
        let reference = self.grid_ref(at.col, at.row)?;
        let position = position(at);
        let time = duration_ns(time);
        let interval = duration_ns(clicks.repeat_interval);
        let distance = clicks.repeat_distance;
        let gesture = self.gesture()?;
        let event = gesture.press.as_ptr();
        // SAFETY: the event is live, and each value has the type its option
        // documents; the library copies it.
        unsafe {
            set_option(
                event,
                sel::GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REF,
                &reference,
            )?;
            set_option(
                event,
                sel::GHOSTTY_SELECTION_GESTURE_EVENT_OPT_POSITION,
                &position,
            )?;
            set_option(
                event,
                sel::GHOSTTY_SELECTION_GESTURE_EVENT_OPT_TIME_NS,
                &time,
            )?;
            set_option(
                event,
                sel::GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REPEAT_INTERVAL_NS,
                &interval,
            )?;
            set_option(
                event,
                sel::GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REPEAT_DISTANCE,
                &distance,
            )?;
        }
        let selection = self.apply(event)?;
        let count = self.click_count();
        match selection {
            Some(selection) => self.set_selection(Some(&selection))?,
            None if count <= 1 => self.set_selection(None)?,
            None => {}
        }
        Ok(count)
    }

    /// The pointer moved to `at` with the button held: the selection grows
    /// or shrinks from where it was pressed, by cells, words or lines as the
    /// click count says; `rectangle` selects a block instead. Nothing
    /// happens without a press first.
    pub fn select_drag(
        &mut self,
        at: PointerAt,
        layout: &SelectionLayout,
        rectangle: bool,
    ) -> Result<(), Error> {
        if self.click_count() == 0 {
            return Ok(());
        }
        let reference = self.grid_ref(at.col, at.row)?;
        let position = position(at);
        let geometry = sel::GhosttySelectionGestureGeometry {
            columns: layout.columns.max(1),
            cell_width: layout.cell_width.max(1),
            padding_left: layout.padding_left,
            screen_height: layout.height.max(1),
        };
        let event = self.gesture()?.drag.as_ptr();
        // SAFETY: as in `select_press`.
        unsafe {
            set_option(
                event,
                sel::GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REF,
                &reference,
            )?;
            set_option(
                event,
                sel::GHOSTTY_SELECTION_GESTURE_EVENT_OPT_POSITION,
                &position,
            )?;
            set_option(
                event,
                sel::GHOSTTY_SELECTION_GESTURE_EVENT_OPT_GEOMETRY,
                &geometry,
            )?;
            set_option(
                event,
                sel::GHOSTTY_SELECTION_GESTURE_EVENT_OPT_RECTANGLE,
                &rectangle,
            )?;
        }
        let selection = self.apply(event)?;
        self.set_selection(selection.as_ref())
    }

    /// The button came up, over the cell (`col`, `row`) of the viewport, or
    /// outside the terminal (`None`). The selection stays.
    pub fn select_release(&mut self, at: Option<(u16, u16)>) {
        if self.gesture.is_none() {
            return;
        }
        let reference = at.and_then(|(col, row)| self.grid_ref(col, row).ok());
        let Ok(gesture) = self.gesture() else {
            return;
        };
        let event = gesture.release.as_ptr();
        // SAFETY: the event is live; REF takes a `GhosttyGridRef*`, or NULL
        // to say the pointer isn't over a cell.
        let set = unsafe {
            match &reference {
                Some(reference) => set_option(
                    event,
                    sel::GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REF,
                    reference,
                ),
                None => check(sel::ghostty_selection_gesture_event_set(
                    event,
                    sel::GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REF,
                    std::ptr::null(),
                )),
            }
        };
        if set.is_ok() {
            // A release never makes a selection.
            let _ = self.apply(event);
        }
    }

    /// Forgets the press in progress (its button went to a program, say);
    /// the selection stays.
    pub fn cancel_select(&mut self) {
        if let Some(gesture) = &self.gesture {
            // SAFETY: both handles are live; this is the gesture's terminal.
            unsafe { sel::ghostty_selection_gesture_reset(gesture.raw.as_ptr(), self.raw.as_ptr()) }
        }
    }

    /// Clears the selection.
    pub fn clear_selection(&mut self) {
        let _ = self.set_selection(None);
    }

    /// Whether some text is selected.
    pub fn has_selection(&self) -> bool {
        self.selection().is_some()
    }

    /// The selected text, as it goes on the clipboard: rows that wrapped
    /// joined again, trailing spaces trimmed, lines separated by `\n`.
    /// `None` without a selection.
    pub fn selection_text(&self) -> Result<Option<String>, Error> {
        let Some(selection) = self.selection() else {
            return Ok(None);
        };
        self.format_selection(&selection, true).map(Some)
    }

    /// The active screen as plain text, without the scrollback: one line
    /// per row, trailing spaces and trailing blank rows removed.
    pub fn screen_text(&self) -> Result<String, Error> {
        let (cols, rows) = self.size();
        let selection = sel::GhosttySelection {
            start: self.active_ref(0, 0)?,
            end: self.active_ref(cols.saturating_sub(1), rows.saturating_sub(1))?,
            rectangle: false,
        };
        let text = self.format_selection(&selection, false)?;
        Ok(text.trim_end_matches('\n').to_owned())
    }

    /// The text `selection` covers (made from this terminal, unchanged
    /// since), trailing spaces trimmed; rows that wrapped joined again if
    /// `unwrap`.
    fn format_selection(
        &self,
        selection: &sel::GhosttySelection,
        unwrap: bool,
    ) -> Result<String, Error> {
        let selection = *selection;
        let mut formatter: ffi::GhosttyFormatter = std::ptr::null_mut();
        // SAFETY: the terminal outlives the formatter, which is freed below.
        check(unsafe {
            ffi::ghostty_formatter_terminal_new(rust_allocator(), &mut formatter, self.raw.as_ptr())
        })?;
        let result = (|| {
            let emit = ffi::GHOSTTY_FORMATTER_FORMAT_PLAIN;
            let yes = true;
            let unwrap = unwrap;
            // SAFETY: `formatter` is live, each value has its option's
            // documented type and is copied, and `selection` was read from
            // this terminal with nothing changing it since.
            unsafe {
                check(ffi::ghostty_formatter_set(
                    formatter,
                    ffi::GHOSTTY_FORMATTER_OPT_EMIT,
                    (&raw const emit).cast(),
                ))?;
                check(ffi::ghostty_formatter_set(
                    formatter,
                    ffi::GHOSTTY_FORMATTER_OPT_UNWRAP,
                    (&raw const unwrap).cast(),
                ))?;
                check(ffi::ghostty_formatter_set(
                    formatter,
                    ffi::GHOSTTY_FORMATTER_OPT_TRIM,
                    (&raw const yes).cast(),
                ))?;
                check(ffi::ghostty_formatter_set(
                    formatter,
                    sel::GHOSTTY_FORMATTER_OPT_SELECTION,
                    (&raw const selection).cast(),
                ))?;
            }
            let mut out = Vec::new();
            // SAFETY: `formatter` is live and `out` outlives the call.
            check(unsafe { ffi::ghostty_formatter_format(formatter, vec_writer(&mut out)) })?;
            Ok(String::from_utf8_lossy(&out).into_owned())
        })();
        // SAFETY: `formatter` came from `ghostty_formatter_terminal_new` and is freed once.
        unsafe { ffi::ghostty_formatter_free(formatter) };
        result
    }

    /// The cell (`col`, `row`) of the active screen (its rows below the
    /// scrollback).
    fn active_ref(&self, col: u16, row: u16) -> Result<sel::GhosttyGridRef, Error> {
        let point = sel::GhosttyPoint {
            tag: sel::GHOSTTY_POINT_TAG_ACTIVE,
            value: sel::GhosttyPointValue {
                coordinate: sel::GhosttyPointCoordinate {
                    x: col,
                    y: u32::from(row),
                },
            },
        };
        let mut reference = sel::GhosttyGridRef::default();
        // SAFETY: the handle is live and `reference` is a valid place for
        // the result.
        check(unsafe { sel::ghostty_terminal_grid_ref(self.raw.as_ptr(), point, &mut reference) })?;
        Ok(reference)
    }

    fn gesture(&mut self) -> Result<&Gesture, Error> {
        if self.gesture.is_none() {
            self.gesture = Some(Gesture::new()?);
        }
        Ok(self.gesture.as_ref().expect("made above"))
    }

    /// Applies a gesture event; `None` when it makes no selection.
    fn apply(
        &mut self,
        event: sel::GhosttySelectionGestureEvent,
    ) -> Result<Option<sel::GhosttySelection>, Error> {
        let gesture = self.gesture()?.raw.as_ptr();
        let mut selection = sel::GhosttySelection::default();
        // SAFETY: the gesture, terminal and event are live, the event's
        // grid references were made from this terminal with nothing
        // changing it since, and `selection` is a valid place for the
        // result.
        let result = unsafe {
            sel::ghostty_selection_gesture_event(gesture, self.raw.as_ptr(), event, &mut selection)
        };
        if result == ffi::GHOSTTY_NO_VALUE {
            return Ok(None);
        }
        check(result)?;
        Ok(Some(selection))
    }

    fn click_count(&self) -> u8 {
        let Some(gesture) = &self.gesture else {
            return 0;
        };
        let mut count: u8 = 0;
        // SAFETY: both handles are live and CLICK_COUNT writes a `uint8_t`.
        let result = unsafe {
            sel::ghostty_selection_gesture_get(
                gesture.raw.as_ptr(),
                self.raw.as_ptr(),
                sel::GHOSTTY_SELECTION_GESTURE_DATA_CLICK_COUNT,
                (&raw mut count).cast(),
            )
        };
        if result == ffi::GHOSTTY_SUCCESS {
            count
        } else {
            0
        }
    }

    /// The terminal's selection: an untracked snapshot, valid until the
    /// terminal changes.
    fn selection(&self) -> Option<sel::GhosttySelection> {
        let mut selection = sel::GhosttySelection::default();
        // SAFETY: the handle is live and SELECTION writes a
        // `GhosttySelection`.
        let result = unsafe {
            ffi::ghostty_terminal_get(
                self.raw.as_ptr(),
                sel::GHOSTTY_TERMINAL_DATA_SELECTION,
                (&raw mut selection).cast(),
            )
        };
        (result == ffi::GHOSTTY_SUCCESS).then_some(selection)
    }

    /// Installs `selection` (made from this terminal, unchanged since), or
    /// clears it.
    fn set_selection(&mut self, selection: Option<&sel::GhosttySelection>) -> Result<(), Error> {
        let value = selection.map_or(std::ptr::null(), |s| std::ptr::from_ref(s).cast());
        // SAFETY: the handle is live; SELECTION copies the selection, whose
        // references are valid for the active screen, or clears it on NULL.
        check(unsafe {
            ffi::ghostty_terminal_set(
                self.raw.as_ptr(),
                sel::GHOSTTY_TERMINAL_OPT_SELECTION,
                value,
            )
        })
    }

    /// The cell (`col`, `row`) of the viewport, clamped to the terminal.
    fn grid_ref(&self, col: u16, row: u16) -> Result<sel::GhosttyGridRef, Error> {
        let (cols, rows) = self.size();
        let point = sel::GhosttyPoint {
            tag: sel::GHOSTTY_POINT_TAG_VIEWPORT,
            value: sel::GhosttyPointValue {
                coordinate: sel::GhosttyPointCoordinate {
                    x: col.min(cols.saturating_sub(1)),
                    y: u32::from(row.min(rows.saturating_sub(1))),
                },
            },
        };
        let mut reference = sel::GhosttyGridRef::default();
        // SAFETY: the handle is live and `reference` is a valid place for
        // the result.
        check(unsafe { sel::ghostty_terminal_grid_ref(self.raw.as_ptr(), point, &mut reference) })?;
        Ok(reference)
    }
}

/// Encodes pasted text for a program: control characters that could end a
/// bracketed paste or run commands (ESC, NUL, DEL, …) become spaces; with
/// `bracketed` (the program turned on mode 2004) the text is wrapped in
/// `ESC [200~` … `ESC [201~`, else line breaks become carriage returns, as
/// typed.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    // The encoder rewrites its input in place.
    let mut data = text.as_bytes().to_vec();
    let mut needed = 0;
    // SAFETY: `data` is valid for its length (the library only writes
    // within it), a NULL buffer of length 0 asks for the size, and `needed`
    // is a valid place for it.
    let result = unsafe {
        sel::ghostty_paste_encode(
            data.as_mut_ptr().cast(),
            data.len(),
            bracketed,
            std::ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    if result != ffi::GHOSTTY_SUCCESS && result != ffi::GHOSTTY_OUT_OF_SPACE {
        return Vec::new();
    }
    let mut out = vec![0; needed];
    let mut written = 0;
    // SAFETY: as above, with `out` valid for `needed` bytes.
    let result = unsafe {
        sel::ghostty_paste_encode(
            data.as_mut_ptr().cast(),
            data.len(),
            bracketed,
            out.as_mut_ptr(),
            out.len(),
            &mut written,
        )
    };
    if result != ffi::GHOSTTY_SUCCESS {
        return Vec::new();
    }
    out.truncate(written);
    out
}

/// Sets an option of a gesture event.
///
/// # Safety
///
/// `event` must be live and `T` must be the type `option` documents.
unsafe fn set_option<T>(
    event: sel::GhosttySelectionGestureEvent,
    option: sel::GhosttySelectionGestureEventOption,
    value: &T,
) -> Result<(), Error> {
    // SAFETY: the caller's promise; the library copies the value.
    check(unsafe {
        sel::ghostty_selection_gesture_event_set(event, option, std::ptr::from_ref(value).cast())
    })
}

fn position(at: PointerAt) -> sel::GhosttySurfacePosition {
    sel::GhosttySurfacePosition { x: at.x, y: at.y }
}

fn duration_ns(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}
