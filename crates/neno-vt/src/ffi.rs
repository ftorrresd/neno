//! Raw declarations for the parts of libghostty-vt's C API that neno uses.
//!
//! Written by hand from the headers of the pinned release
//! (`include/ghostty/vt/*.h` in the `vt-1.1.0` tarball). Add declarations
//! here as the safe wrapper grows; nothing outside this crate sees them.
//!
//! C enums (`GHOSTTY_ENUM_TYPED`) are `int`-sized, so they are `c_int` here.

#![allow(dead_code)]

use std::ffi::{c_char, c_int, c_void};

/// `GhosttyResult`.
pub type GhosttyResult = c_int;
pub const GHOSTTY_SUCCESS: GhosttyResult = 0;
pub const GHOSTTY_OUT_OF_MEMORY: GhosttyResult = -1;
pub const GHOSTTY_INVALID_VALUE: GhosttyResult = -2;
pub const GHOSTTY_OUT_OF_SPACE: GhosttyResult = -3;
pub const GHOSTTY_NO_VALUE: GhosttyResult = -4;
pub const GHOSTTY_IO_ERROR: GhosttyResult = -5;
pub const GHOSTTY_LIMIT_EXCEEDED: GhosttyResult = -6;
pub const GHOSTTY_REJECTED: GhosttyResult = -7;
pub const GHOSTTY_UNSUPPORTED: GhosttyResult = -8;

/// Opaque `struct GhosttyTerminalImpl`.
#[repr(C)]
pub struct GhosttyTerminalImpl {
    _private: [u8; 0],
}
pub type GhosttyTerminal = *mut GhosttyTerminalImpl;

/// Opaque `struct GhosttyFormatterImpl`.
#[repr(C)]
pub struct GhosttyFormatterImpl {
    _private: [u8; 0],
}
pub type GhosttyFormatter = *mut GhosttyFormatterImpl;

/// `GhosttyString`: a borrowed byte string.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyString {
    pub ptr: *const u8,
    pub len: usize,
}

// ---- allocator.h ----

pub type GhosttyAllocatorAllocFn = unsafe extern "C" fn(
    ctx: *mut c_void,
    len: usize,
    alignment: u8,
    ret_addr: usize,
) -> *mut c_void;
pub type GhosttyAllocatorResizeFn = unsafe extern "C" fn(
    ctx: *mut c_void,
    memory: *mut c_void,
    memory_len: usize,
    alignment: u8,
    new_len: usize,
    ret_addr: usize,
) -> bool;
pub type GhosttyAllocatorRemapFn = unsafe extern "C" fn(
    ctx: *mut c_void,
    memory: *mut c_void,
    memory_len: usize,
    alignment: u8,
    new_len: usize,
    ret_addr: usize,
) -> *mut c_void;
pub type GhosttyAllocatorFreeFn = unsafe extern "C" fn(
    ctx: *mut c_void,
    memory: *mut c_void,
    memory_len: usize,
    alignment: u8,
    ret_addr: usize,
);

/// `GhosttyAllocatorVtable`. `alignment` arguments are log2 of the alignment.
#[repr(C)]
pub struct GhosttyAllocatorVtable {
    pub alloc: Option<GhosttyAllocatorAllocFn>,
    pub resize: Option<GhosttyAllocatorResizeFn>,
    pub remap: Option<GhosttyAllocatorRemapFn>,
    pub free: Option<GhosttyAllocatorFreeFn>,
    /// Must be NULL.
    pub reserved: [*mut c_void; 4],
}

/// `GhosttyAllocator`.
#[repr(C)]
pub struct GhosttyAllocator {
    pub ctx: *mut c_void,
    pub vtable: *const GhosttyAllocatorVtable,
}

// ---- io.h ----

pub type GhosttyWriterFn =
    unsafe extern "C" fn(userdata: *mut c_void, data: *const u8, len: usize) -> bool;

/// `GhosttyWriter`.
#[repr(C)]
pub struct GhosttyWriter {
    pub write: Option<GhosttyWriterFn>,
    pub userdata: *mut c_void,
}

// ---- build_info.h ----

pub type GhosttyBuildInfo = c_int;
pub const GHOSTTY_BUILD_INFO_VERSION_STRING: GhosttyBuildInfo = 5;

// ---- terminal.h ----

pub type GhosttyTerminalData = c_int;
pub const GHOSTTY_TERMINAL_DATA_COLS: GhosttyTerminalData = 1;
pub const GHOSTTY_TERMINAL_DATA_ROWS: GhosttyTerminalData = 2;
pub const GHOSTTY_TERMINAL_DATA_CURSOR_X: GhosttyTerminalData = 3;
pub const GHOSTTY_TERMINAL_DATA_CURSOR_Y: GhosttyTerminalData = 4;
pub const GHOSTTY_TERMINAL_DATA_SCROLLBACK_ROWS: GhosttyTerminalData = 15;
/// `GhosttyTerminalModeConfig*`, with `mode` filled in.
pub const GHOSTTY_TERMINAL_DATA_MODE: GhosttyTerminalData = 37;

/// `GhosttyMode` (modes.h): the mode number, with bit 15 set for ANSI modes.
pub type GhosttyMode = u16;
/// DEC private mode 2031: report colour-scheme changes.
pub const GHOSTTY_MODE_REPORT_COLOR_SCHEME: GhosttyMode = 2031;

/// `GhosttyTerminalModeConfig`.
#[repr(C)]
pub struct GhosttyTerminalModeConfig {
    pub mode: GhosttyMode,
    pub value: bool,
}

// ---- device.h / size_report.h (colours are in `ffi_render`) ----

/// `GhosttyColorScheme`.
pub type GhosttyColorScheme = c_int;
pub const GHOSTTY_COLOR_SCHEME_LIGHT: GhosttyColorScheme = 0;
pub const GHOSTTY_COLOR_SCHEME_DARK: GhosttyColorScheme = 1;

/// `GhosttySizeReportSize`.
#[repr(C)]
pub struct GhosttySizeReportSize {
    pub rows: u16,
    pub columns: u16,
    pub cell_width: u32,
    pub cell_height: u32,
}

// ---- terminal.h: effects ----

pub type GhosttyTerminalWritePtyFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    data: *const u8,
    len: usize,
);
pub type GhosttyTerminalSizeFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    out_size: *mut GhosttySizeReportSize,
) -> bool;
pub type GhosttyTerminalColorSchemeFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    out_scheme: *mut GhosttyColorScheme,
) -> bool;
pub type GhosttyTerminalClipboardWriteFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    write: *const GhosttyClipboardWrite,
);

pub type GhosttyTerminalBellFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void);
pub type GhosttyTerminalDesktopNotificationFn = unsafe extern "C" fn(
    terminal: GhosttyTerminal,
    userdata: *mut c_void,
    notification: *const GhosttyTerminalDesktopNotification,
);

/// `GhosttyTerminalDesktopNotification` (frozen layout, 32 bytes on
/// 64-bit): borrowed for the callback's duration.
#[repr(C)]
pub struct GhosttyTerminalDesktopNotification {
    pub title: GhosttyString,
    pub body: GhosttyString,
}

/// `GhosttyClipboardLocation`.
pub type GhosttyClipboardLocation = c_int;
pub const GHOSTTY_CLIPBOARD_LOCATION_STANDARD: GhosttyClipboardLocation = 0;
pub const GHOSTTY_CLIPBOARD_LOCATION_SELECTION: GhosttyClipboardLocation = 1;
pub const GHOSTTY_CLIPBOARD_LOCATION_PRIMARY: GhosttyClipboardLocation = 2;

/// `GhosttyClipboardContent`: borrowed for the callback's duration.
#[repr(C)]
pub struct GhosttyClipboardContent {
    pub mime: GhosttyString,
    pub data: GhosttyString,
}

/// `GhosttyClipboardWriteResult`.
pub type GhosttyClipboardWriteResult = c_int;
pub const GHOSTTY_CLIPBOARD_WRITE_RESULT_SUCCESS: GhosttyClipboardWriteResult = 0;

/// `GhosttyClipboardWriteReply`, a sized struct (`size` = its size).
#[repr(C)]
pub struct GhosttyClipboardWriteReply {
    pub size: usize,
    pub result: GhosttyClipboardWriteResult,
    pub remember: bool,
}

pub type GhosttyClipboardWriteReplyFn = unsafe extern "C" fn(
    write: *const GhosttyClipboardWrite,
    reply: *const GhosttyClipboardWriteReply,
);

/// `struct GhosttyClipboardWrite` (frozen layout, 64 bytes on 64-bit).
#[repr(C)]
pub struct GhosttyClipboardWrite {
    pub location: GhosttyClipboardLocation,
    pub contents: *const GhosttyClipboardContent,
    pub contents_len: usize,
    pub name: GhosttyString,
    pub granted: bool,
    pub can_remember: bool,
    pub ctx: *const c_void,
    pub reply: Option<GhosttyClipboardWriteReplyFn>,
}

pub type GhosttyTerminalOption = c_int;
/// `void*` handed to every callback.
pub const GHOSTTY_TERMINAL_OPT_USERDATA: GhosttyTerminalOption = 1;
/// `GhosttyTerminalWritePtyFn`.
pub const GHOSTTY_TERMINAL_OPT_WRITE_PTY: GhosttyTerminalOption = 2;
/// `GhosttyTerminalBellFn`.
pub const GHOSTTY_TERMINAL_OPT_BELL: GhosttyTerminalOption = 3;
/// `GhosttyTerminalSizeFn`.
pub const GHOSTTY_TERMINAL_OPT_SIZE: GhosttyTerminalOption = 7;
/// `GhosttyTerminalColorSchemeFn`.
pub const GHOSTTY_TERMINAL_OPT_COLOR_SCHEME: GhosttyTerminalOption = 8;
/// `GhosttyTerminalClipboardWriteFn`.
pub const GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE: GhosttyTerminalOption = 27;
/// `size_t*`; SIZE_MAX means no byte limit.
pub const GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES: GhosttyTerminalOption = 28;
/// `size_t*`; SIZE_MAX means no line limit.
pub const GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES: GhosttyTerminalOption = 29;
/// `GhosttyTerminalDesktopNotificationFn`.
pub const GHOSTTY_TERMINAL_OPT_DESKTOP_NOTIFICATION: GhosttyTerminalOption = 30;
/// `size_t*`; 0 turns tracking off.
pub const GHOSTTY_TERMINAL_OPT_CONTINUATION_MAX_BYTES: GhosttyTerminalOption = 32;

// ---- formatter.h / types.h ----

pub type GhosttyFormatterOption = c_int;
pub const GHOSTTY_FORMATTER_OPT_EMIT: GhosttyFormatterOption = 1;
pub const GHOSTTY_FORMATTER_OPT_UNWRAP: GhosttyFormatterOption = 2;
pub const GHOSTTY_FORMATTER_OPT_TRIM: GhosttyFormatterOption = 3;

pub type GhosttyFormatterFormat = c_int;
pub const GHOSTTY_FORMATTER_FORMAT_PLAIN: GhosttyFormatterFormat = 0;
pub const GHOSTTY_FORMATTER_FORMAT_VT: GhosttyFormatterFormat = 1;

// ---- re-attach sync (M03): terminal data, formatter options, snapshots ----

pub const GHOSTTY_TERMINAL_DATA_CURSOR_PENDING_WRAP: GhosttyTerminalData = 5;
pub const GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN: GhosttyTerminalData = 6;
pub const GHOSTTY_TERMINAL_DATA_CURSOR_VISIBLE: GhosttyTerminalData = 7;
pub const GHOSTTY_TERMINAL_DATA_TITLE: GhosttyTerminalData = 12;
pub const GHOSTTY_TERMINAL_DATA_PWD: GhosttyTerminalData = 13;
pub const GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND: GhosttyTerminalData = 18;
pub const GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND: GhosttyTerminalData = 19;
pub const GHOSTTY_TERMINAL_DATA_COLOR_CURSOR: GhosttyTerminalData = 20;
pub const GHOSTTY_TERMINAL_DATA_COLOR_PALETTE: GhosttyTerminalData = 21;
pub const GHOSTTY_TERMINAL_DATA_COLOR_FOREGROUND_DEFAULT: GhosttyTerminalData = 22;
pub const GHOSTTY_TERMINAL_DATA_COLOR_BACKGROUND_DEFAULT: GhosttyTerminalData = 23;
pub const GHOSTTY_TERMINAL_DATA_COLOR_CURSOR_DEFAULT: GhosttyTerminalData = 24;
pub const GHOSTTY_TERMINAL_DATA_COLOR_PALETTE_DEFAULT: GhosttyTerminalData = 25;

/// `GhosttyTerminalScreen`.
pub type GhosttyTerminalScreen = c_int;
pub const GHOSTTY_TERMINAL_SCREEN_ALTERNATE: GhosttyTerminalScreen = 1;

/// `GhosttyColorRgb`.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct GhosttyColorRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// `GhosttyFormatterExtras` (a bitmask).
pub type GhosttyFormatterExtras = u32;
pub const GHOSTTY_FORMATTER_OPT_EXTRAS: GhosttyFormatterOption = 5;
pub const GHOSTTY_FORMATTER_EXTRA_PALETTE: GhosttyFormatterExtras = 1 << 0;
pub const GHOSTTY_FORMATTER_EXTRA_PWD: GhosttyFormatterExtras = 1 << 4;
pub const GHOSTTY_FORMATTER_EXTRAS_ALL: GhosttyFormatterExtras = 0xFFF;

/// Opaque `struct GhosttySnapshotDecoderImpl`.
#[repr(C)]
pub struct GhosttySnapshotDecoderImpl {
    _private: [u8; 0],
}
pub type GhosttySnapshotDecoder = *mut GhosttySnapshotDecoderImpl;

pub type GhosttySnapshotDecoderOption = c_int;
/// `size_t*`.
pub const GHOSTTY_SNAPSHOT_DECODER_OPT_MAX_CONTINUATION_BYTES: GhosttySnapshotDecoderOption = 1;
/// `bool*`.
pub const GHOSTTY_SNAPSHOT_DECODER_OPT_RETAIN_CONTINUATION: GhosttySnapshotDecoderOption = 2;

unsafe extern "C" {
    // snapshot.h
    pub fn ghostty_snapshot_decoder_new_buf(
        allocator: *const GhosttyAllocator,
        decoder: *mut GhosttySnapshotDecoder,
        ptr: *const u8,
        len: usize,
    ) -> GhosttyResult;
    pub fn ghostty_snapshot_decoder_set(
        decoder: GhosttySnapshotDecoder,
        option: GhosttySnapshotDecoderOption,
        value: *const c_void,
    ) -> GhosttyResult;
    pub fn ghostty_snapshot_decoder_decode(
        decoder: GhosttySnapshotDecoder,
        terminal: *mut GhosttyTerminal,
    ) -> GhosttyResult;
    pub fn ghostty_snapshot_decoder_free(decoder: GhosttySnapshotDecoder);

    // terminal.h
    pub fn ghostty_terminal_continuation_write(
        terminal: GhosttyTerminal,
        writer: GhosttyWriter,
    ) -> GhosttyResult;
}

unsafe extern "C" {
    // build_info.h
    pub fn ghostty_build_info(data: GhosttyBuildInfo, out: *mut c_void) -> GhosttyResult;
    pub fn ghostty_version() -> *const c_char;

    // terminal.h
    pub fn ghostty_terminal_new(
        allocator: *const GhosttyAllocator,
        terminal: *mut GhosttyTerminal,
        cols: u16,
        rows: u16,
    ) -> GhosttyResult;
    pub fn ghostty_terminal_free(terminal: GhosttyTerminal);
    pub fn ghostty_terminal_resize(
        terminal: GhosttyTerminal,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> GhosttyResult;
    pub fn ghostty_terminal_set(
        terminal: GhosttyTerminal,
        option: GhosttyTerminalOption,
        value: *const c_void,
    ) -> GhosttyResult;
    pub fn ghostty_terminal_vt_write(terminal: GhosttyTerminal, data: *const u8, len: usize);
    pub fn ghostty_terminal_get(
        terminal: GhosttyTerminal,
        data: GhosttyTerminalData,
        out: *mut c_void,
    ) -> GhosttyResult;

    // color_scheme.h
    pub fn ghostty_color_scheme_report_encode(
        scheme: GhosttyColorScheme,
        buf: *mut u8,
        buf_len: usize,
        out_written: *mut usize,
    ) -> GhosttyResult;

    // formatter.h
    pub fn ghostty_formatter_terminal_new(
        allocator: *const GhosttyAllocator,
        formatter: *mut GhosttyFormatter,
        terminal: GhosttyTerminal,
    ) -> GhosttyResult;
    pub fn ghostty_formatter_set(
        formatter: GhosttyFormatter,
        option: GhosttyFormatterOption,
        value: *const c_void,
    ) -> GhosttyResult;
    pub fn ghostty_formatter_format(
        formatter: GhosttyFormatter,
        writer: GhosttyWriter,
    ) -> GhosttyResult;
    pub fn ghostty_formatter_free(formatter: GhosttyFormatter);

    // snapshot.h
    pub fn ghostty_snapshot_encode(
        terminal: GhosttyTerminal,
        writer: GhosttyWriter,
    ) -> GhosttyResult;
}
