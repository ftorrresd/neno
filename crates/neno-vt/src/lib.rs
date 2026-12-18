//! libghostty-vt behind a safe Rust API.
//!
//! libghostty-vt is built from a pinned release by `build.rs` and linked
//! statically. This crate holds every `unsafe` call into it; the rest of the
//! workspace forbids `unsafe` code.
//!
//! Every allocation libghostty-vt makes goes through Rust's global allocator,
//! and the library's internal log is left off, so terminal contents are never
//! logged.

mod alloc;
mod effects;
mod ffi;
mod main_screen;
mod sync;

// Drawing and input for the Client (renderer and keyboard), kept in their
// own files.
mod ffi_key;
mod ffi_mouse;
mod ffi_render;
mod key;
mod mouse;
mod render_state;
mod terminal_setup;

// Selection and paste for the Client (ticket 24).
mod ffi_selection;
mod selection;

pub use key::*;
pub use mouse::*;
pub use render_state::*;
pub use selection::{ClickSettings, PointerAt, SelectionLayout, encode_paste};
pub use terminal_setup::*;

use std::ffi::c_void;
use std::fmt;
use std::ptr::NonNull;
use std::sync::OnceLock;

use alloc::rust_allocator;
use effects::Effects;
pub use effects::{
    Appearance, Attention, CellSize, ClipboardContent, ClipboardLocation, ClipboardWrite,
};
pub use main_screen::Screen;
pub use sync::SemanticDigest;

/// The version of the linked libghostty-vt, such as `1.1.0`.
pub fn library_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let mut version = ffi::GhosttyString {
            ptr: std::ptr::null(),
            len: 0,
        };
        // SAFETY: VERSION_STRING writes a `GhosttyString` that points at
        // static storage in the library.
        let result = unsafe {
            ffi::ghostty_build_info(
                ffi::GHOSTTY_BUILD_INFO_VERSION_STRING,
                (&raw mut version).cast(),
            )
        };
        if result != ffi::GHOSTTY_SUCCESS || version.ptr.is_null() {
            return env!("NENO_LIBGHOSTTY_VT_VERSION").to_owned();
        }
        // SAFETY: the library returned `len` readable bytes at `ptr`.
        let bytes = unsafe { std::slice::from_raw_parts(version.ptr, version.len) };
        String::from_utf8_lossy(bytes).into_owned()
    })
}

/// Names the binary format of the snapshots this build writes and reads, as
/// `ghostty-vt-<library version>/snapshot-v<envelope version>`.
///
/// Two builds can exchange snapshots only if their formats are equal.
/// libghostty-vt may still change snapshot version 1 between releases, so the
/// library version is part of the name.
///
/// A build made with `NENO_TEST_SNAPSHOT_FORMAT` set claims that format
/// instead. Only tests do that: a Release built from this tree then stands in
/// for one built on another libghostty-vt, so that it and this tree's other
/// builds sync through plain terminal output and can't read each other's
/// saved snapshots (ADR 0009).
pub fn snapshot_format() -> &'static str {
    static FORMAT: OnceLock<String> = OnceLock::new();
    if let Some(format) = option_env!("NENO_TEST_SNAPSHOT_FORMAT").filter(|f| !f.is_empty()) {
        return format;
    }
    FORMAT.get_or_init(|| {
        let envelope_version = Terminal::new(1, 1)
            .and_then(|terminal| terminal.snapshot())
            .ok()
            .and_then(|snapshot| snapshot_envelope_version(&snapshot))
            .expect("libghostty-vt encodes a snapshot of an empty terminal");
        format!(
            "ghostty-vt-{}/snapshot-v{envelope_version}",
            library_version()
        )
    })
}

/// A snapshot starts with the magic `GHOSTSNP` and a little-endian `u16`
/// version.
fn snapshot_envelope_version(snapshot: &[u8]) -> Option<u16> {
    match snapshot {
        [b'G', b'H', b'O', b'S', b'T', b'S', b'N', b'P', lo, hi, ..] => {
            Some(u16::from_le_bytes([*lo, *hi]))
        }
        _ => None,
    }
}

/// The largest width or height, in cells, of a [`Terminal`]: the largest a
/// Session takes. libghostty-vt fails to resize a terminal to a size memory
/// can't hold and then leaves it unusable (the next write crashes), so
/// larger sizes are refused before they reach it.
pub const MAX_CELLS: u16 = 4096;

/// Refuses sizes over [`MAX_CELLS`] with [`Error::InvalidValue`].
fn check_size(cols: u16, rows: u16) -> Result<(), Error> {
    if cols > MAX_CELLS || rows > MAX_CELLS {
        return Err(Error::InvalidValue);
    }
    Ok(())
}

/// An error code returned by libghostty-vt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// `GHOSTTY_OUT_OF_MEMORY`
    OutOfMemory,
    /// `GHOSTTY_INVALID_VALUE`
    InvalidValue,
    /// `GHOSTTY_OUT_OF_SPACE`
    OutOfSpace,
    /// `GHOSTTY_NO_VALUE`
    NoValue,
    /// `GHOSTTY_IO_ERROR`
    Io,
    /// `GHOSTTY_LIMIT_EXCEEDED`
    LimitExceeded,
    /// `GHOSTTY_REJECTED`
    Rejected,
    /// `GHOSTTY_UNSUPPORTED`
    Unsupported,
    /// A result code this crate doesn't know.
    Other(i32),
}

impl Error {
    /// libghostty-vt's numeric result code.
    pub fn code(self) -> i32 {
        match self {
            Error::OutOfMemory => ffi::GHOSTTY_OUT_OF_MEMORY,
            Error::InvalidValue => ffi::GHOSTTY_INVALID_VALUE,
            Error::OutOfSpace => ffi::GHOSTTY_OUT_OF_SPACE,
            Error::NoValue => ffi::GHOSTTY_NO_VALUE,
            Error::Io => ffi::GHOSTTY_IO_ERROR,
            Error::LimitExceeded => ffi::GHOSTTY_LIMIT_EXCEEDED,
            Error::Rejected => ffi::GHOSTTY_REJECTED,
            Error::Unsupported => ffi::GHOSTTY_UNSUPPORTED,
            Error::Other(code) => code,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "libghostty-vt error {} ({self:?})", self.code())
    }
}

impl std::error::Error for Error {}

fn check(result: ffi::GhosttyResult) -> Result<(), Error> {
    match result {
        ffi::GHOSTTY_SUCCESS => Ok(()),
        ffi::GHOSTTY_OUT_OF_MEMORY => Err(Error::OutOfMemory),
        ffi::GHOSTTY_INVALID_VALUE => Err(Error::InvalidValue),
        ffi::GHOSTTY_OUT_OF_SPACE => Err(Error::OutOfSpace),
        ffi::GHOSTTY_NO_VALUE => Err(Error::NoValue),
        ffi::GHOSTTY_IO_ERROR => Err(Error::Io),
        ffi::GHOSTTY_LIMIT_EXCEEDED => Err(Error::LimitExceeded),
        ffi::GHOSTTY_REJECTED => Err(Error::Rejected),
        ffi::GHOSTTY_UNSUPPORTED => Err(Error::Unsupported),
        other => Err(Error::Other(other)),
    }
}

/// How a [`Terminal`] is set up. libghostty-vt's own defaults keep about one
/// page of scrollback and can't snapshot a half-written escape sequence, so
/// neno always sets both explicitly, before the first byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalOptions {
    /// The most lines of scrollback to keep. libghostty-vt drops the oldest
    /// lines a whole page at a time (about 560 rows at 80 columns, fewer on
    /// wider terminals), so after pruning it holds somewhat fewer. There is
    /// no byte limit.
    pub scrollback_lines: usize,
    /// The longest unfinished escape sequence or UTF-8 character the
    /// terminal remembers, so a snapshot taken while one is half-written can
    /// reproduce it. 0 turns tracking off, and then such snapshots fail.
    pub continuation_max_bytes: usize,
}

impl TerminalOptions {
    /// neno's default scrollback.
    pub const DEFAULT_SCROLLBACK_LINES: usize = 20_000;
    /// Covers every ordinary sequence and large OSC 52 clipboard writes.
    pub const DEFAULT_CONTINUATION_MAX_BYTES: usize = 1024 * 1024;
}

impl Default for TerminalOptions {
    fn default() -> TerminalOptions {
        TerminalOptions {
            scrollback_lines: TerminalOptions::DEFAULT_SCROLLBACK_LINES,
            continuation_max_bytes: TerminalOptions::DEFAULT_CONTINUATION_MAX_BYTES,
        }
    }
}

/// A headless terminal: feed it the bytes a program writes and it keeps the
/// screen, scrollback, cursor and modes.
pub struct Terminal {
    raw: NonNull<ffi::GhosttyTerminalImpl>,
    /// From `Box::into_raw`, freed on drop; also the callbacks' USERDATA.
    effects: NonNull<Effects>,
    /// The pointer's selection gesture, made on the first press. Dropped
    /// after the terminal is freed (fields drop after `Drop::drop`).
    gesture: Option<selection::Gesture>,
}

// SAFETY: a terminal has no thread affinity; it only must not be used from two
// threads at once, which `&mut self` on every mutation and `!Sync` ensure.
unsafe impl Send for Terminal {}

impl Terminal {
    /// Creates a terminal of `cols` × `rows` cells (both at least 1) with
    /// neno's default [`TerminalOptions`].
    pub fn new(cols: u16, rows: u16) -> Result<Terminal, Error> {
        Terminal::with_options(cols, rows, &TerminalOptions::default())
    }

    /// Creates a terminal of `cols` × `rows` cells (both at least 1, at
    /// most [`MAX_CELLS`]).
    pub fn with_options(
        cols: u16,
        rows: u16,
        options: &TerminalOptions,
    ) -> Result<Terminal, Error> {
        check_size(cols, rows)?;
        let mut raw: ffi::GhosttyTerminal = std::ptr::null_mut();
        // SAFETY: the allocator is static, so it outlives the terminal, and
        // `raw` is a valid place for the handle.
        check(unsafe { ffi::ghostty_terminal_new(rust_allocator(), &mut raw, cols, rows) })?;
        let raw = NonNull::new(raw).ok_or(Error::OutOfMemory)?;
        let terminal = Terminal::adopt(raw)?;
        terminal.set_size_option(ffi::GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES, usize::MAX)?;
        terminal.set_size_option(
            ffi::GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES,
            options.scrollback_lines,
        )?;
        terminal.set_size_option(
            ffi::GHOSTTY_TERMINAL_OPT_CONTINUATION_MAX_BYTES,
            options.continuation_max_bytes,
        )?;
        Ok(terminal)
    }

    /// Takes ownership of a live terminal handle allocated with the static
    /// allocator and gives it its [`Effects`], with side effects off.
    fn adopt(raw: NonNull<ffi::GhosttyTerminalImpl>) -> Result<Terminal, Error> {
        let effects = NonNull::from(Box::leak(Box::<Effects>::default()));
        let terminal = Terminal {
            raw,
            effects,
            gesture: None,
        };
        // SAFETY: the handle is live, and USERDATA takes the pointer itself;
        // it stays valid until the terminal is freed.
        check(unsafe {
            ffi::ghostty_terminal_set(
                terminal.raw.as_ptr(),
                ffi::GHOSTTY_TERMINAL_OPT_USERDATA,
                terminal.effects.as_ptr().cast_const().cast(),
            )
        })?;
        Ok(terminal)
    }

    /// Sets an option whose value type is `size_t*`.
    fn set_size_option(
        &self,
        option: ffi::GhosttyTerminalOption,
        value: usize,
    ) -> Result<(), Error> {
        // SAFETY: the handle is live, `option` takes a `size_t*`, and the
        // library copies the value before returning.
        check(unsafe {
            ffi::ghostty_terminal_set(self.raw.as_ptr(), option, (&raw const value).cast())
        })
    }

    /// Feeds bytes through the terminal's parser, as if a program wrote them.
    /// Malformed input never fails; the terminal stays consistent.
    pub fn write(&mut self, bytes: &[u8]) {
        // SAFETY: the handle is live and `bytes` is valid for its length.
        unsafe { ffi::ghostty_terminal_vt_write(self.raw.as_ptr(), bytes.as_ptr(), bytes.len()) }
    }

    /// Changes the size to `cols` × `rows` cells (both at least 1, at most
    /// [`MAX_CELLS`]). The primary screen reflows. With side effects on, a
    /// program that asked for in-band size reports (mode 2048) gets one.
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<(), Error> {
        let cell = self.cell_size().unwrap_or(CellSize {
            width: 0,
            height: 0,
        });
        self.resize_with_cell_size(cols, rows, cell.width, cell.height)
    }

    /// The size in cells, as `(columns, rows)`.
    pub fn size(&self) -> (u16, u16) {
        (
            self.get_u16(ffi::GHOSTTY_TERMINAL_DATA_COLS).unwrap_or(0),
            self.get_u16(ffi::GHOSTTY_TERMINAL_DATA_ROWS).unwrap_or(0),
        )
    }

    /// How many rows of scrollback the primary screen holds above the
    /// visible screen.
    pub fn scrollback_rows(&self) -> usize {
        let mut rows: usize = 0;
        // SAFETY: the handle is live and SCROLLBACK_ROWS writes a `size_t`.
        let result = unsafe {
            ffi::ghostty_terminal_get(
                self.raw.as_ptr(),
                ffi::GHOSTTY_TERMINAL_DATA_SCROLLBACK_ROWS,
                (&raw mut rows).cast(),
            )
        };
        if result == ffi::GHOSTTY_SUCCESS {
            rows
        } else {
            0
        }
    }

    /// The screen and its scrollback as plain text: one line per row,
    /// trailing spaces and trailing blank rows removed.
    pub fn text_with_scrollback(&self) -> Result<String, Error> {
        let bytes = self.format(ffi::GHOSTTY_FORMATTER_FORMAT_PLAIN)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Encodes the complete terminal state as a libghostty-vt snapshot,
    /// including any half-written escape sequence.
    pub fn snapshot(&self) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        // SAFETY: the handle is live and `out` outlives the call.
        check(unsafe { ffi::ghostty_snapshot_encode(self.raw.as_ptr(), vec_writer(&mut out)) })?;
        Ok(out)
    }

    fn format(&self, emit: ffi::GhosttyFormatterFormat) -> Result<Vec<u8>, Error> {
        let mut formatter: ffi::GhosttyFormatter = std::ptr::null_mut();
        // SAFETY: the terminal outlives the formatter, which is freed below.
        check(unsafe {
            ffi::ghostty_formatter_terminal_new(rust_allocator(), &mut formatter, self.raw.as_ptr())
        })?;
        let result = (|| {
            // SAFETY: `formatter` is live and `emit` has the documented value type.
            check(unsafe {
                ffi::ghostty_formatter_set(
                    formatter,
                    ffi::GHOSTTY_FORMATTER_OPT_EMIT,
                    (&raw const emit).cast(),
                )
            })?;
            let mut out = Vec::new();
            // SAFETY: `formatter` is live and `out` outlives the call.
            check(unsafe { ffi::ghostty_formatter_format(formatter, vec_writer(&mut out)) })?;
            Ok(out)
        })();
        // SAFETY: `formatter` came from `ghostty_formatter_terminal_new` and is freed once.
        unsafe { ffi::ghostty_formatter_free(formatter) };
        result
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // SAFETY: the handle is live and freed exactly once.
        unsafe { ffi::ghostty_terminal_free(self.raw.as_ptr()) }
        // SAFETY: `effects` came from `Box::leak` and, with the terminal
        // gone, no callback can reach it any more.
        drop(unsafe { Box::from_raw(self.effects.as_ptr()) });
    }
}

/// A `GhosttyWriter` that appends to `out`. `out` must outlive the writer.
fn vec_writer(out: &mut Vec<u8>) -> ffi::GhosttyWriter {
    unsafe extern "C" fn write(userdata: *mut c_void, data: *const u8, len: usize) -> bool {
        // SAFETY: `userdata` is the `&mut Vec<u8>` given to `vec_writer`,
        // still borrowed by the caller, and libghostty-vt passes `len`
        // readable bytes at `data`.
        unsafe {
            let out = &mut *userdata.cast::<Vec<u8>>();
            if len > 0 {
                out.extend_from_slice(std::slice::from_raw_parts(data, len));
            }
        }
        true
    }
    ffi::GhosttyWriter {
        write: Some(write),
        userdata: std::ptr::from_mut(out).cast(),
    }
}
