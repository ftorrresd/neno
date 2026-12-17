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
mod ffi;

// Drawing and input for the Client (renderer and keyboard), kept in their
// own files.
mod ffi_key;
mod ffi_render;
mod key;
mod render_state;
mod terminal_setup;

pub use key::*;
pub use render_state::*;
pub use terminal_setup::*;

use std::ffi::c_void;
use std::fmt;
use std::ptr::NonNull;
use std::sync::OnceLock;

use alloc::rust_allocator;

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
pub fn snapshot_format() -> &'static str {
    static FORMAT: OnceLock<String> = OnceLock::new();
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

/// A headless terminal: feed it the bytes a program writes and it keeps the
/// screen, scrollback, cursor and modes.
pub struct Terminal {
    raw: NonNull<ffi::GhosttyTerminalImpl>,
}

// SAFETY: a terminal has no thread affinity; it only must not be used from two
// threads at once, which `&mut self` on every mutation and `!Sync` ensure.
unsafe impl Send for Terminal {}

impl Terminal {
    /// Creates a terminal of `cols` × `rows` cells (both at least 1).
    pub fn new(cols: u16, rows: u16) -> Result<Terminal, Error> {
        let mut raw: ffi::GhosttyTerminal = std::ptr::null_mut();
        // SAFETY: the allocator is static, so it outlives the terminal, and
        // `raw` is a valid place for the handle.
        check(unsafe { ffi::ghostty_terminal_new(rust_allocator(), &mut raw, cols, rows) })?;
        let raw = NonNull::new(raw).ok_or(Error::OutOfMemory)?;
        Ok(Terminal { raw })
    }

    /// Feeds bytes through the terminal's parser, as if a program wrote them.
    /// Malformed input never fails; the terminal stays consistent.
    pub fn write(&mut self, bytes: &[u8]) {
        // SAFETY: the handle is live and `bytes` is valid for its length.
        unsafe { ffi::ghostty_terminal_vt_write(self.raw.as_ptr(), bytes.as_ptr(), bytes.len()) }
    }

    /// The visible screen as plain text: one line per row, trailing spaces
    /// and trailing blank rows removed.
    pub fn screen_text(&self) -> Result<String, Error> {
        let bytes = self.format(ffi::GHOSTTY_FORMATTER_FORMAT_PLAIN)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Encodes the complete terminal state as a libghostty-vt snapshot.
    fn snapshot(&self) -> Result<Vec<u8>, Error> {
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
