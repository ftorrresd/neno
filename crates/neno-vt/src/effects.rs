//! Side effects: what a terminal does when a program asks it something or
//! hands it something, beyond changing the screen.
//!
//! A Session's worker turns side effects on ([`Terminal::set_side_effects`])
//! so its terminal answers programs' queries (ADR 0006) and reports clipboard
//! writes. A Client's replica, and a Recovery replaying old output, leave
//! them off: otherwise old or duplicate replies would reach the shell.
//!
//! libghostty-vt reports effects through callbacks that run inside
//! [`Terminal::write`]. They only record what happened; the caller collects
//! it afterwards with [`Terminal::take_replies`] and
//! [`Terminal::take_clipboard_writes`] and [`Terminal::take_attention`], so no callback ever re-enters the
//! terminal or the caller's state.
//!
//! The defaults that answers come from are set separately: colours with
//! [`Terminal::set_default_colors`] (OSC 4, 10, 11 and 12 answer from them,
//! or from colours a program set), light or dark with
//! [`Terminal::set_appearance`], and the cell size in pixels with
//! [`Terminal::set_cell_size`].

use std::ffi::c_void;

use crate::{Error, Terminal, check, ffi};

/// Whether the terminal's colours are light or dark: the answer to
/// `CSI ? 996 n`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Appearance {
    /// Dark text on a light background.
    Light,
    /// Light text on a dark background.
    Dark,
}

/// The size of one cell, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CellSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Which clipboard a program wrote to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardLocation {
    /// The ordinary clipboard (OSC 52 `c`).
    Standard,
    /// The selection clipboard (OSC 52 `s`).
    Selection,
    /// The primary selection (OSC 52 `p`).
    Primary,
}

/// One representation of a clipboard write's value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardContent {
    /// Its MIME type, such as `text/plain`.
    pub mime: String,
    /// The decoded bytes.
    pub data: Vec<u8>,
}

/// A program's request to write to a clipboard (OSC 52, iTerm2's OSC 1337
/// Copy, or kitty's OSC 5522). Every entry of `contents` represents the same
/// value; no entries means "clear this clipboard".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardWrite {
    /// The clipboard to write.
    pub location: ClipboardLocation,
    /// The value, in one or more representations.
    pub contents: Vec<ClipboardContent>,
}

/// A program asking for the user's attention: what a Session's worker
/// turns into an Alert.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attention {
    /// The bell (BEL, 0x07, outside any escape sequence).
    Bell,
    /// A desktop-notification sequence: OSC 9 (a body only) or OSC 777
    /// `notify` (a title and a body). Both are as the program sent them,
    /// decoded as UTF-8 (invalid bytes replaced); unbounded except by the
    /// sequence limits of the terminal.
    Notification {
        /// Empty when the sequence has none (OSC 9).
        title: String,
        /// The text.
        body: String,
    },
}

/// What the callbacks record, and the facts they answer from. Owned by its
/// [`Terminal`] through a raw pointer, which is also the callbacks'
/// userdata.
#[derive(Default)]
pub(crate) struct Effects {
    replies: Vec<u8>,
    clipboard_writes: Vec<ClipboardWrite>,
    attention: Vec<Attention>,
    appearance: Option<Appearance>,
    cell_size: Option<CellSize>,
}

impl Terminal {
    /// Turns answering queries and reporting clipboard writes on or off.
    /// Off by default.
    ///
    /// With side effects on, the terminal answers device attributes, cursor
    /// position, mode, size, colour and light/dark queries, and records
    /// clipboard writes and requests for attention (the bell, OSC 9 and
    /// OSC 777). Clipboard reads are never answered.
    pub fn set_side_effects(&mut self, on: bool) -> Result<(), Error> {
        type Callback = *const c_void;
        let callbacks: [(ffi::GhosttyTerminalOption, Callback); 6] = [
            (
                ffi::GHOSTTY_TERMINAL_OPT_WRITE_PTY,
                write_pty as ffi::GhosttyTerminalWritePtyFn as Callback,
            ),
            (
                ffi::GHOSTTY_TERMINAL_OPT_SIZE,
                size as ffi::GhosttyTerminalSizeFn as Callback,
            ),
            (
                ffi::GHOSTTY_TERMINAL_OPT_COLOR_SCHEME,
                color_scheme as ffi::GhosttyTerminalColorSchemeFn as Callback,
            ),
            (
                ffi::GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE,
                clipboard_write as ffi::GhosttyTerminalClipboardWriteFn as Callback,
            ),
            (
                ffi::GHOSTTY_TERMINAL_OPT_BELL,
                bell as ffi::GhosttyTerminalBellFn as Callback,
            ),
            (
                ffi::GHOSTTY_TERMINAL_OPT_DESKTOP_NOTIFICATION,
                desktop_notification as ffi::GhosttyTerminalDesktopNotificationFn as Callback,
            ),
        ];
        for (option, callback) in callbacks {
            let value = if on { callback } else { std::ptr::null() };
            // SAFETY: the handle is live; each callback has the signature
            // its option documents, and NULL removes it. They only touch the
            // `Effects` that USERDATA points at, which lives as long as the
            // terminal.
            check(unsafe { ffi::ghostty_terminal_set(self.raw.as_ptr(), option, value) })?;
        }
        Ok(())
    }

    /// Takes the bytes the terminal wants written to the PTY: replies to
    /// queries, in order. Each reply is whole.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.effects_mut().replies)
    }

    /// Takes the clipboard writes programs asked for, in order.
    pub fn take_clipboard_writes(&mut self) -> Vec<ClipboardWrite> {
        std::mem::take(&mut self.effects_mut().clipboard_writes)
    }

    /// Takes the requests for the user's attention programs made, in
    /// order.
    pub fn take_attention(&mut self) -> Vec<Attention> {
        std::mem::take(&mut self.effects_mut().attention)
    }

    /// Sets the answer to light/dark queries (`CSI ? 996 n`). Without one,
    /// they get no reply.
    pub fn set_appearance(&mut self, appearance: Option<Appearance>) {
        self.effects_mut().appearance = appearance;
    }

    /// Tells programs that asked for colour-scheme reports (mode 2031) that
    /// the colours changed, by queueing `CSI ? 997 ; 1 n` (dark) or
    /// `CSI ? 997 ; 2 n` (light) as a reply. Does nothing if no program
    /// asked, or the light/dark value is unset.
    pub fn report_color_change(&mut self) {
        let Some(appearance) = self.effects_mut().appearance else {
            return;
        };
        if !self.dec_mode(ffi::GHOSTTY_MODE_REPORT_COLOR_SCHEME) {
            return;
        }
        let mut buf = [0u8; 32];
        let mut written = 0usize;
        // SAFETY: `buf` has `buf.len()` writable bytes and `written` is a
        // valid out pointer.
        let result = unsafe {
            ffi::ghostty_color_scheme_report_encode(
                to_scheme(appearance),
                buf.as_mut_ptr(),
                buf.len(),
                &mut written,
            )
        };
        if result == ffi::GHOSTTY_SUCCESS {
            self.effects_mut()
                .replies
                .extend_from_slice(&buf[..written.min(buf.len())]);
        }
    }

    /// Sets the size of a cell in pixels, which answers size queries
    /// (`CSI 14 t`, `CSI 16 t`) and goes into in-band size reports
    /// (mode 2048). Without one, size queries get no reply.
    pub fn set_cell_size(&mut self, cell_size: Option<CellSize>) -> Result<(), Error> {
        self.effects_mut().cell_size = cell_size;
        let (cols, rows) = (
            self.data_u16(ffi::GHOSTTY_TERMINAL_DATA_COLS),
            self.data_u16(ffi::GHOSTTY_TERMINAL_DATA_ROWS),
        );
        self.resize(cols, rows)
    }

    /// The cell size last set, if any.
    pub(crate) fn cell_size(&self) -> Option<CellSize> {
        self.effects().cell_size
    }

    fn effects(&self) -> &Effects {
        // SAFETY: `effects` came from `Box::into_raw` and lives until drop;
        // callbacks only run inside `&mut self` methods, so nothing writes
        // to it while this shared borrow lasts.
        unsafe { self.effects.as_ref() }
    }

    fn effects_mut(&mut self) -> &mut Effects {
        // SAFETY: as in `effects`, and `&mut self` makes this the only
        // borrow.
        unsafe { self.effects.as_mut() }
    }

    /// Whether DEC private mode `mode` (the number in `CSI ? <mode> h`) is
    /// on: mouse reporting (1000), bracketed paste (2004) and so on.
    pub fn dec_mode(&self, mode: u16) -> bool {
        // Bit 15 would make it an ANSI mode.
        let mut config = ffi::GhosttyTerminalModeConfig {
            mode: mode & 0x7fff,
            value: false,
        };
        // SAFETY: the handle is live and MODE reads and writes a
        // `GhosttyTerminalModeConfig`.
        let result = unsafe {
            ffi::ghostty_terminal_get(
                self.raw.as_ptr(),
                ffi::GHOSTTY_TERMINAL_DATA_MODE,
                (&raw mut config).cast(),
            )
        };
        result == ffi::GHOSTTY_SUCCESS && config.value
    }

    fn data_u16(&self, data: ffi::GhosttyTerminalData) -> u16 {
        terminal_u16(self.raw.as_ptr(), data)
    }
}

fn terminal_u16(terminal: ffi::GhosttyTerminal, data: ffi::GhosttyTerminalData) -> u16 {
    let mut value: u16 = 0;
    // SAFETY: the caller passes a live handle, and COLS/ROWS write a
    // `uint16_t`.
    let result = unsafe { ffi::ghostty_terminal_get(terminal, data, (&raw mut value).cast()) };
    if result == ffi::GHOSTTY_SUCCESS {
        value
    } else {
        0
    }
}

fn to_scheme(appearance: Appearance) -> ffi::GhosttyColorScheme {
    match appearance {
        Appearance::Light => ffi::GHOSTTY_COLOR_SCHEME_LIGHT,
        Appearance::Dark => ffi::GHOSTTY_COLOR_SCHEME_DARK,
    }
}

/// The `Effects` behind a callback's userdata.
///
/// # Safety
///
/// `userdata` must be the pointer [`Terminal`] registered: its live
/// `Effects`, which nothing else borrows while a callback runs.
unsafe fn effects_of<'a>(userdata: *mut c_void) -> &'a mut Effects {
    // SAFETY: guaranteed by the caller.
    unsafe { &mut *userdata.cast::<Effects>() }
}

/// Borrowed bytes from the library as a slice (`len` may be 0 with a null
/// pointer).
///
/// # Safety
///
/// `ptr` must point at `len` readable bytes when `len` is not 0.
unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 || ptr.is_null() {
        &[]
    } else {
        // SAFETY: guaranteed by the caller.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

unsafe extern "C" fn write_pty(
    _terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    data: *const u8,
    len: usize,
) {
    // SAFETY: libghostty-vt passes the USERDATA we set and `len` bytes that
    // are valid during the call; we copy them.
    unsafe {
        effects_of(userdata)
            .replies
            .extend_from_slice(bytes(data, len))
    }
}

unsafe extern "C" fn size(
    terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    out_size: *mut ffi::GhosttySizeReportSize,
) -> bool {
    // SAFETY: libghostty-vt passes the USERDATA we set.
    let Some(cell) = (unsafe { effects_of(userdata) }).cell_size else {
        return false;
    };
    let report = ffi::GhosttySizeReportSize {
        rows: terminal_u16(terminal, ffi::GHOSTTY_TERMINAL_DATA_ROWS),
        columns: terminal_u16(terminal, ffi::GHOSTTY_TERMINAL_DATA_COLS),
        cell_width: cell.width,
        cell_height: cell.height,
    };
    // SAFETY: `out_size` is the library's valid, writable out pointer.
    unsafe { out_size.write(report) };
    true
}

unsafe extern "C" fn color_scheme(
    _terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    out_scheme: *mut ffi::GhosttyColorScheme,
) -> bool {
    // SAFETY: libghostty-vt passes the USERDATA we set.
    let Some(appearance) = (unsafe { effects_of(userdata) }).appearance else {
        return false;
    };
    // SAFETY: `out_scheme` is the library's valid, writable out pointer.
    unsafe { out_scheme.write(to_scheme(appearance)) };
    true
}

unsafe extern "C" fn clipboard_write(
    _terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    write: *const ffi::GhosttyClipboardWrite,
) {
    // SAFETY: libghostty-vt passes a request that, with everything it points
    // at, is valid until we return.
    let request = unsafe { &*write };
    let location = match request.location {
        ffi::GHOSTTY_CLIPBOARD_LOCATION_SELECTION => ClipboardLocation::Selection,
        ffi::GHOSTTY_CLIPBOARD_LOCATION_PRIMARY => ClipboardLocation::Primary,
        _ => ClipboardLocation::Standard,
    };
    let entries: &[ffi::GhosttyClipboardContent] =
        if request.contents_len == 0 || request.contents.is_null() {
            &[]
        } else {
            // SAFETY: `contents` holds `contents_len` entries during the call.
            unsafe { std::slice::from_raw_parts(request.contents, request.contents_len) }
        };
    let contents = entries
        .iter()
        .map(|entry| ClipboardContent {
            // SAFETY: both strings are valid during the call; we copy them.
            mime: String::from_utf8_lossy(unsafe { bytes(entry.mime.ptr, entry.mime.len) })
                .into_owned(),
            // SAFETY: as above.
            data: unsafe { bytes(entry.data.ptr, entry.data.len) }.to_vec(),
        })
        .collect();
    // SAFETY: libghostty-vt passes the USERDATA we set.
    unsafe { effects_of(userdata) }
        .clipboard_writes
        .push(ClipboardWrite { location, contents });
    // The write is passed on, so it counts as done. Only kitty's OSC 5522
    // tells the program; OSC 52 has no acknowledgement.
    let reply = ffi::GhosttyClipboardWriteReply {
        size: size_of::<ffi::GhosttyClipboardWriteReply>(),
        result: ffi::GHOSTTY_CLIPBOARD_WRITE_RESULT_SUCCESS,
        remember: false,
    };
    if let Some(answer) = request.reply {
        // SAFETY: `answer` is the library's reply function for this
        // request, called during the callback as required.
        unsafe { answer(write, &reply) };
    }
}

unsafe extern "C" fn bell(_terminal: ffi::GhosttyTerminal, userdata: *mut c_void) {
    // SAFETY: libghostty-vt passes the USERDATA we set.
    unsafe { effects_of(userdata) }
        .attention
        .push(Attention::Bell);
}

unsafe extern "C" fn desktop_notification(
    _terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    notification: *const ffi::GhosttyTerminalDesktopNotification,
) {
    // SAFETY: libghostty-vt passes a request whose strings are valid until
    // we return; we copy them.
    let (title, body) = unsafe {
        let notification = &*notification;
        (
            String::from_utf8_lossy(bytes(notification.title.ptr, notification.title.len))
                .into_owned(),
            String::from_utf8_lossy(bytes(notification.body.ptr, notification.body.len))
                .into_owned(),
        )
    };
    // SAFETY: libghostty-vt passes the USERDATA we set.
    unsafe { effects_of(userdata) }
        .attention
        .push(Attention::Notification { title, body });
}
