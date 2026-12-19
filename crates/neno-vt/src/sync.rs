//! Carrying a terminal's state to another terminal, and telling whether two
//! terminals agree.
//!
//! A Client's replica of a Session catches up in one of two ways:
//!
//! - a libghostty-vt snapshot ([`Terminal::snapshot`] on the worker,
//!   [`Terminal::from_snapshot`] on the Client), exact but only readable by
//!   the same snapshot format ([`crate::snapshot_format`]);
//! - plain terminal output ([`Terminal::plain_terminal_output`]): bytes that
//!   recreate the active screen and its scrollback when written to an empty
//!   terminal of the same size. Any terminal understands them, which is why
//!   this path has to keep working across Releases (ADR 0009). What sits
//!   behind a full-screen program is lost, and so are inline images.
//!
//! [`Terminal::semantic_digest`] summarises what a terminal shows, so tests
//! can check that a replica converged on the worker's terminal without
//! comparing snapshot bytes.

use std::ffi::c_void;
use std::fmt;

use sha2::{Digest as _, Sha256};

use crate::alloc::rust_allocator;
use crate::{Error, Terminal, TerminalOptions, check, ffi, ffi_mouse, vec_writer};

/// A SHA-256 digest of what a terminal shows: its size, the active screen
/// with its scrollback, text, styles, hyperlinks and wrapped lines, the
/// cursor, modes, title, working directory, colours that programs changed,
/// and any half-received escape sequence.
///
/// Two terminals with equal digests look and behave the same to the next
/// byte written to them. The digest leaves out how libghostty-vt stores the
/// state, the colours a terminal starts with (each Client has its own
/// Theme), and the screen that is not active.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SemanticDigest([u8; 32]);

impl SemanticDigest {
    /// The digest's 32 bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// A digest from its 32 bytes, as sent over the wire.
    pub fn from_bytes(bytes: &[u8]) -> Option<SemanticDigest> {
        bytes.try_into().ok().map(SemanticDigest)
    }
}

impl fmt::Display for SemanticDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for SemanticDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SemanticDigest({self})")
    }
}

/// What the formatter adds to screen contents, for both the plain terminal
/// output and the digest. Colours are written separately (only those that
/// programs changed) and so is the working directory (the formatter's OSC 7
/// carries a stray NUL).
const FORMATTER_EXTRAS: ffi::GhosttyFormatterExtras = ffi::GHOSTTY_FORMATTER_EXTRAS_ALL
    & !ffi::GHOSTTY_FORMATTER_EXTRA_PALETTE
    & !ffi::GHOSTTY_FORMATTER_EXTRA_PWD;

impl Terminal {
    /// Restores a terminal from a libghostty-vt snapshot written by a build
    /// with the same [`crate::snapshot_format`]. An unfinished escape
    /// sequence in the snapshot continues with the next byte written.
    ///
    /// Snapshots are checked as they are read: truncated or damaged ones,
    /// ones of a terminal larger than [`crate::MAX_CELLS`], and ones whose
    /// unfinished sequence is longer than `options.continuation_max_bytes`,
    /// fail with an error.
    pub fn from_snapshot(snapshot: &[u8], options: &TerminalOptions) -> Result<Terminal, Error> {
        let mut decoder: ffi::GhosttySnapshotDecoder = std::ptr::null_mut();
        // SAFETY: the allocator is static, `snapshot` outlives the decoder
        // (freed below, before returning), and `decoder` is a valid place for
        // the handle.
        check(unsafe {
            ffi::ghostty_snapshot_decoder_new_buf(
                rust_allocator(),
                &mut decoder,
                snapshot.as_ptr(),
                snapshot.len(),
            )
        })?;
        let result = (|| {
            let max_continuation: usize = options.continuation_max_bytes;
            let retain = max_continuation > 0;
            // SAFETY: `decoder` is live and has not started decoding; the
            // options take `size_t*` and `bool*`, copied before returning.
            check(unsafe {
                ffi::ghostty_snapshot_decoder_set(
                    decoder,
                    ffi::GHOSTTY_SNAPSHOT_DECODER_OPT_MAX_CONTINUATION_BYTES,
                    (&raw const max_continuation).cast(),
                )
            })?;
            // SAFETY: as above.
            check(unsafe {
                ffi::ghostty_snapshot_decoder_set(
                    decoder,
                    ffi::GHOSTTY_SNAPSHOT_DECODER_OPT_RETAIN_CONTINUATION,
                    (&raw const retain).cast(),
                )
            })?;
            let mut raw: ffi::GhosttyTerminal = std::ptr::null_mut();
            // SAFETY: `decoder` is live; on success `raw` receives a terminal
            // we own, allocated with the static allocator.
            check(unsafe { ffi::ghostty_snapshot_decoder_decode(decoder, &mut raw) })?;
            let raw = std::ptr::NonNull::new(raw).ok_or(Error::OutOfMemory)?;
            Terminal::adopt(raw)
        })();
        // SAFETY: `decoder` came from `ghostty_snapshot_decoder_new_buf` and
        // is freed once. A decoded terminal stays ours.
        unsafe { ffi::ghostty_snapshot_decoder_free(decoder) };
        let mut terminal = result?;
        terminal.park_viewport_pin();
        let (cols, rows) = terminal.size();
        crate::check_size(cols, rows)?;
        // The scrollback limits are not part of a snapshot.
        terminal.set_size_option(ffi::GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES, usize::MAX)?;
        terminal.set_size_option(
            ffi::GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES,
            options.scrollback_lines,
        )?;
        Ok(terminal)
    }

    /// Puts libghostty-vt's viewport pin back on the oldest row of the
    /// scrollback, where it stays in a terminal whose viewport never moved,
    /// such as a Session worker's. Does nothing while the viewport is
    /// scrolled back, when the pin is the row at the top of the window.
    ///
    /// The pin is state no digest or snapshot shows, yet it changes what a
    /// resize does: a terminal that loses rows drops blank rows at the
    /// bottom of the screen instead of pushing them into the scrollback,
    /// but never a row that holds a pin. A restored snapshot leaves the pin
    /// on the first row of its screen's first page (the history is
    /// prepended above it), and scrolling back and down again leaves it
    /// where the viewport was; once the screen grows over that row, a
    /// later shrink puts blank rows into the scrollback that the worker's
    /// terminal trimmed. So every restore and resize parks it first.
    ///
    /// libghostty-vt has no call that moves the pin itself: scrolling to row
    /// 1 pins the viewport there, one row up moves that pin onto row 0
    /// (scrolling straight to row 0 or to the top doesn't move it), and
    /// scrolling to the bottom leaves it there. With fewer than two rows of
    /// scrollback this can't be done; then the pin is on the screen's first
    /// rows, where a resize doesn't reach it unless the screen first grows
    /// over a row of scrollback. Only the active screen's pin moves: the
    /// primary screen's, restored while the alternate screen was active, is
    /// parked by the first resize after the program leaves it.
    pub(crate) fn park_viewport_pin(&mut self) {
        if !self.viewport_at_bottom() || self.scrollback_rows() < 2 {
            return;
        }
        let scroll = |tag, delta| {
            let behavior = ffi_mouse::GhosttyTerminalScrollViewport {
                tag,
                value: ffi_mouse::GhosttyTerminalScrollViewportValue { delta, _rest: 0 },
            };
            // SAFETY: the handle is live; the value is passed by copy.
            unsafe { ffi_mouse::ghostty_terminal_scroll_viewport(self.raw.as_ptr(), behavior) };
        };
        scroll(ffi_mouse::GHOSTTY_TERMINAL_SCROLL_VIEWPORT_ROW, 1);
        scroll(ffi_mouse::GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA, -1);
        scroll(ffi_mouse::GHOSTTY_TERMINAL_SCROLL_VIEWPORT_BOTTOM, 0);
    }

    /// Bytes that recreate this terminal's active screen and its scrollback
    /// when written to an empty terminal of the same size: text and styles,
    /// then modes, scrolling region, tab stops, keyboard modes, the cursor
    /// and its style, colours programs changed, working directory, title,
    /// and any half-received escape sequence.
    ///
    /// Whatever sits behind a full-screen program (the primary screen while
    /// the alternate screen is active) is not included, and neither are
    /// inline images.
    pub fn plain_terminal_output(&self) -> Result<Vec<u8>, Error> {
        let mut out = self.screen_output()?;
        out.extend(self.continuation());
        Ok(out)
    }

    /// [`Terminal::plain_terminal_output`] without the half-received escape
    /// sequence.
    pub(crate) fn screen_output(&self) -> Result<Vec<u8>, Error> {
        let mut out = self.colour_overrides();
        // Unwrapped, so lines the terminal wrapped wrap again in the same
        // place; untrimmed, so blank rows at the bottom keep the rows above
        // them where they were.
        out.extend(self.format_vt(true, false)?);
        if let Some(pwd) = self.get_string(ffi::GHOSTTY_TERMINAL_DATA_PWD)
            && !pwd.is_empty()
        {
            out.extend_from_slice(b"\x1b]7;");
            out.extend(pwd);
            out.extend_from_slice(b"\x1b\\");
        }
        if let Some(title) = self.get_string(ffi::GHOSTTY_TERMINAL_DATA_TITLE)
            && !title.is_empty()
        {
            out.extend_from_slice(b"\x1b]2;");
            out.extend(title);
            out.extend_from_slice(b"\x1b\\");
        }
        Ok(out)
    }

    /// A digest of what this terminal shows. See [`SemanticDigest`].
    pub fn semantic_digest(&self) -> Result<SemanticDigest, Error> {
        let mut hash = Sha256::new();
        let mut field = |name: &str, value: &[u8]| {
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            hash.update((value.len() as u64).to_le_bytes());
            hash.update(value);
        };
        field("neno-semantic-digest", b"1");
        for (name, data) in [
            ("cols", ffi::GHOSTTY_TERMINAL_DATA_COLS),
            ("rows", ffi::GHOSTTY_TERMINAL_DATA_ROWS),
            ("cursor-x", ffi::GHOSTTY_TERMINAL_DATA_CURSOR_X),
            ("cursor-y", ffi::GHOSTTY_TERMINAL_DATA_CURSOR_Y),
        ] {
            field(name, &self.get_u16(data).unwrap_or(u16::MAX).to_le_bytes());
        }
        for (name, data) in [
            (
                "pending-wrap",
                ffi::GHOSTTY_TERMINAL_DATA_CURSOR_PENDING_WRAP,
            ),
            ("cursor-visible", ffi::GHOSTTY_TERMINAL_DATA_CURSOR_VISIBLE),
        ] {
            field(name, &[u8::from(self.get_bool(data).unwrap_or(false))]);
        }
        let screen = self
            .get_int(ffi::GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN)
            .unwrap_or(-1);
        field("active-screen", &screen.to_le_bytes());
        field(
            "scrollback-rows",
            &(self.scrollback_rows() as u64).to_le_bytes(),
        );
        field(
            "title",
            &self
                .get_string(ffi::GHOSTTY_TERMINAL_DATA_TITLE)
                .unwrap_or_default(),
        );
        field(
            "pwd",
            &self
                .get_string(ffi::GHOSTTY_TERMINAL_DATA_PWD)
                .unwrap_or_default(),
        );
        field("colours", &self.colour_overrides());
        field("contents", &self.format_vt(true, true)?);
        field("continuation", &self.continuation());
        Ok(SemanticDigest(hash.finalize().into()))
    }

    /// OSC 10/11/12 and OSC 4 sequences for the colours programs changed:
    /// those that differ from the terminal's defaults.
    fn colour_overrides(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (osc, current, default) in [
            (
                10,
                ffi::GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND,
                ffi::GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND_DEFAULT,
            ),
            (
                11,
                ffi::GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND,
                ffi::GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND_DEFAULT,
            ),
            (
                12,
                ffi::GHOSTTY_TERMINAL_DATA_COLOR_CURSOR,
                ffi::GHOSTTY_TERMINAL_DATA_COLOR_CURSOR_DEFAULT,
            ),
        ] {
            if let Some(colour) = self.get_rgb(current)
                && self.get_rgb(default) != Some(colour)
            {
                out.extend(format!("\x1b]{osc};{}\x1b\\", rgb_spec(colour)).into_bytes());
            }
        }
        if let (Some(current), Some(default)) = (
            self.get_palette(ffi::GHOSTTY_TERMINAL_DATA_COLOR_PALETTE),
            self.get_palette(ffi::GHOSTTY_TERMINAL_DATA_COLOR_PALETTE_DEFAULT),
        ) {
            for (index, (colour, default)) in current.iter().zip(default.iter()).enumerate() {
                if colour != default {
                    out.extend(format!("\x1b]4;{index};{}\x1b\\", rgb_spec(*colour)).into_bytes());
                }
            }
        }
        out
    }

    /// The active screen and its scrollback as VT sequences, with
    /// [`FORMATTER_EXTRAS`].
    fn format_vt(&self, unwrap: bool, trim: bool) -> Result<Vec<u8>, Error> {
        let mut formatter: ffi::GhosttyFormatter = std::ptr::null_mut();
        // SAFETY: the terminal outlives the formatter, which is freed below.
        check(unsafe {
            ffi::ghostty_formatter_terminal_new(rust_allocator(), &mut formatter, self.raw.as_ptr())
        })?;
        let set = |option: ffi::GhosttyFormatterOption, value: *const c_void| {
            // SAFETY: `formatter` is live and each value below has the type
            // its option documents; the formatter copies it.
            check(unsafe { ffi::ghostty_formatter_set(formatter, option, value) })
        };
        let emit = ffi::GHOSTTY_FORMATTER_FORMAT_VT;
        let extras = FORMATTER_EXTRAS;
        let result = set(ffi::GHOSTTY_FORMATTER_OPT_EMIT, (&raw const emit).cast())
            .and_then(|()| {
                set(
                    ffi::GHOSTTY_FORMATTER_OPT_EXTRAS,
                    (&raw const extras).cast(),
                )
            })
            .and_then(|()| {
                set(
                    ffi::GHOSTTY_FORMATTER_OPT_UNWRAP,
                    (&raw const unwrap).cast(),
                )
            })
            .and_then(|()| set(ffi::GHOSTTY_FORMATTER_OPT_TRIM, (&raw const trim).cast()))
            .and_then(|()| {
                let mut out = Vec::new();
                // SAFETY: `formatter` is live and `out` outlives the call.
                check(unsafe { ffi::ghostty_formatter_format(formatter, vec_writer(&mut out)) })?;
                Ok(out)
            });
        // SAFETY: `formatter` came from `ghostty_formatter_terminal_new` and
        // is freed once.
        unsafe { ffi::ghostty_formatter_free(formatter) };
        result
    }

    /// The unfinished escape sequence or UTF-8 character the terminal is in
    /// the middle of; empty at ground, or if tracking is off.
    pub(crate) fn continuation(&self) -> Vec<u8> {
        let mut out = Vec::new();
        // SAFETY: the handle is live and `out` outlives the call.
        let result = unsafe {
            ffi::ghostty_terminal_continuation_write(self.raw.as_ptr(), vec_writer(&mut out))
        };
        if result == ffi::GHOSTTY_SUCCESS {
            out
        } else {
            Vec::new()
        }
    }

    /// Reads a value of type `T` with `ghostty_terminal_get`.
    ///
    /// # Safety
    ///
    /// `data` must document `T*` as its output type.
    unsafe fn get<T: Default>(&self, data: ffi::GhosttyTerminalData) -> Option<T> {
        let mut value = T::default();
        // SAFETY: the handle is live and the caller promises `data` writes a
        // `T`.
        let result =
            unsafe { ffi::ghostty_terminal_get(self.raw.as_ptr(), data, (&raw mut value).cast()) };
        (result == ffi::GHOSTTY_SUCCESS).then_some(value)
    }

    pub(crate) fn get_u16(&self, data: ffi::GhosttyTerminalData) -> Option<u16> {
        // SAFETY: only called with `uint16_t*` data (COLS, ROWS, CURSOR_X/Y).
        unsafe { self.get(data) }
    }

    fn get_bool(&self, data: ffi::GhosttyTerminalData) -> Option<bool> {
        // SAFETY: only called with `bool*` data.
        unsafe { self.get(data) }
    }

    pub(crate) fn get_int(
        &self,
        data: ffi::GhosttyTerminalData,
    ) -> Option<ffi::GhosttyTerminalScreen> {
        // SAFETY: only called with ACTIVE_SCREEN, a C enum (`int`).
        unsafe { self.get(data) }
    }

    fn get_rgb(&self, data: ffi::GhosttyTerminalData) -> Option<ffi::GhosttyColorRgb> {
        // SAFETY: only called with `GhosttyColorRgb*` data.
        unsafe { self.get(data) }
    }

    fn get_palette(&self, data: ffi::GhosttyTerminalData) -> Option<[ffi::GhosttyColorRgb; 256]> {
        let mut palette = [ffi::GhosttyColorRgb::default(); 256];
        // SAFETY: only called with `GhosttyColorRgb[256]*` data (PALETTE and
        // PALETTE_DEFAULT); the array has room for 256 colours.
        let result = unsafe {
            ffi::ghostty_terminal_get(self.raw.as_ptr(), data, palette.as_mut_ptr().cast())
        };
        (result == ffi::GHOSTTY_SUCCESS).then_some(palette)
    }

    /// Reads a borrowed string (TITLE, PWD) and copies it at once.
    pub(crate) fn get_string(&self, data: ffi::GhosttyTerminalData) -> Option<Vec<u8>> {
        let mut string = ffi::GhosttyString {
            ptr: std::ptr::null(),
            len: 0,
        };
        // SAFETY: the handle is live and TITLE/PWD write a `GhosttyString`.
        let result =
            unsafe { ffi::ghostty_terminal_get(self.raw.as_ptr(), data, (&raw mut string).cast()) };
        if result != ffi::GHOSTTY_SUCCESS || string.ptr.is_null() {
            return None;
        }
        // SAFETY: the library returned `len` readable bytes at `ptr`, valid
        // until the terminal next changes; we copy them now.
        let bytes = unsafe { std::slice::from_raw_parts(string.ptr, string.len) };
        // Strings may carry a NUL sentinel.
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        Some(bytes[..end].to_vec())
    }
}

/// `rgb:rr/gg/bb`, as OSC 4 and OSC 10-12 take it.
fn rgb_spec(colour: ffi::GhosttyColorRgb) -> String {
    format!("rgb:{:02x}/{:02x}/{:02x}", colour.r, colour.g, colour.b)
}
