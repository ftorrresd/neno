//! Raw declarations for libghostty-vt's mouse encoder (`mouse/event.h`,
//! `mouse/encoder.h`), written by hand from the pinned release's headers.

#![allow(dead_code)]

use std::ffi::{c_int, c_void};

use crate::ffi::{GhosttyAllocator, GhosttyResult, GhosttyTerminal};

/// Opaque `struct GhosttyMouseEncoderImpl`.
#[repr(C)]
pub struct GhosttyMouseEncoderImpl {
    _private: [u8; 0],
}
pub type GhosttyMouseEncoder = *mut GhosttyMouseEncoderImpl;

/// Opaque `struct GhosttyMouseEventImpl`.
#[repr(C)]
pub struct GhosttyMouseEventImpl {
    _private: [u8; 0],
}
pub type GhosttyMouseEvent = *mut GhosttyMouseEventImpl;

pub type GhosttyMouseAction = c_int;
pub const GHOSTTY_MOUSE_ACTION_PRESS: GhosttyMouseAction = 0;
pub const GHOSTTY_MOUSE_ACTION_RELEASE: GhosttyMouseAction = 1;
pub const GHOSTTY_MOUSE_ACTION_MOTION: GhosttyMouseAction = 2;

/// `GhosttyMouseButton` (1 = left ... 11; the values of
/// `neno_vt::MouseButton`).
pub type GhosttyMouseButton = c_int;

/// `GhosttyMousePosition`: surface-space pixels.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyMousePosition {
    pub x: f32,
    pub y: f32,
}

/// `GhosttyMouseEncoderSize` (a sized struct: `size` is its own size).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyMouseEncoderSize {
    pub size: usize,
    pub screen_width: u32,
    pub screen_height: u32,
    pub cell_width: u32,
    pub cell_height: u32,
    pub padding_top: u32,
    pub padding_bottom: u32,
    pub padding_right: u32,
    pub padding_left: u32,
}

pub type GhosttyMouseEncoderOption = c_int;
pub const GHOSTTY_MOUSE_ENCODER_OPT_SIZE: GhosttyMouseEncoderOption = 3;
pub const GHOSTTY_MOUSE_ENCODER_OPT_ANY_BUTTON_PRESSED: GhosttyMouseEncoderOption = 4;
pub const GHOSTTY_MOUSE_ENCODER_OPT_TRACK_LAST_CELL: GhosttyMouseEncoderOption = 5;

unsafe extern "C" {
    // mouse/encoder.h
    pub fn ghostty_mouse_encoder_new(
        allocator: *const GhosttyAllocator,
        encoder: *mut GhosttyMouseEncoder,
    ) -> GhosttyResult;
    pub fn ghostty_mouse_encoder_free(encoder: GhosttyMouseEncoder);
    pub fn ghostty_mouse_encoder_set(
        encoder: GhosttyMouseEncoder,
        option: GhosttyMouseEncoderOption,
        value: *const c_void,
    ) -> GhosttyResult;
    pub fn ghostty_mouse_encoder_set_from_terminal(
        encoder: GhosttyMouseEncoder,
        terminal: GhosttyTerminal,
    ) -> GhosttyResult;
    pub fn ghostty_mouse_encoder_reset(encoder: GhosttyMouseEncoder) -> GhosttyResult;
    pub fn ghostty_mouse_encoder_encode(
        encoder: GhosttyMouseEncoder,
        event: GhosttyMouseEvent,
        buf: *mut u8,
        buf_len: usize,
        out_written: *mut usize,
    ) -> GhosttyResult;

    // mouse/event.h
    pub fn ghostty_mouse_event_new(
        allocator: *const GhosttyAllocator,
        event: *mut GhosttyMouseEvent,
    ) -> GhosttyResult;
    pub fn ghostty_mouse_event_free(event: GhosttyMouseEvent);
    pub fn ghostty_mouse_event_set_action(
        event: GhosttyMouseEvent,
        action: GhosttyMouseAction,
    ) -> GhosttyResult;
    pub fn ghostty_mouse_event_set_button(
        event: GhosttyMouseEvent,
        button: GhosttyMouseButton,
    ) -> GhosttyResult;
    pub fn ghostty_mouse_event_clear_button(event: GhosttyMouseEvent) -> GhosttyResult;
    pub fn ghostty_mouse_event_set_mods(event: GhosttyMouseEvent, mods: u16) -> GhosttyResult;
    pub fn ghostty_mouse_event_set_position(
        event: GhosttyMouseEvent,
        position: GhosttyMousePosition,
    ) -> GhosttyResult;
}

/// `GhosttyTerminalScrollViewportTag`.
pub type GhosttyTerminalScrollViewportTag = c_int;
pub const GHOSTTY_TERMINAL_SCROLL_VIEWPORT_BOTTOM: GhosttyTerminalScrollViewportTag = 1;
pub const GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA: GhosttyTerminalScrollViewportTag = 2;
pub const GHOSTTY_TERMINAL_SCROLL_VIEWPORT_ROW: GhosttyTerminalScrollViewportTag = 3;

/// `GhosttyTerminalScrollViewportValue`: a 16-byte union whose largest
/// member is `uint64_t _padding[2]`. Build one with [`Self::delta`] or
/// [`Self::row`], which zero the bytes the member doesn't cover.
#[repr(C)]
#[derive(Clone, Copy)]
pub union GhosttyTerminalScrollViewportValue {
    pub delta: isize,
    pub row: usize,
    pub _padding: [u64; 2],
}

impl GhosttyTerminalScrollViewportValue {
    /// A delta (`GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA`), up negative.
    pub fn delta(delta: isize) -> GhosttyTerminalScrollViewportValue {
        let mut value = GhosttyTerminalScrollViewportValue { _padding: [0; 2] };
        value.delta = delta;
        value
    }

    /// A row from the top of the scrollback
    /// (`GHOSTTY_TERMINAL_SCROLL_VIEWPORT_ROW`).
    pub fn row(row: usize) -> GhosttyTerminalScrollViewportValue {
        let mut value = GhosttyTerminalScrollViewportValue { _padding: [0; 2] };
        value.row = row;
        value
    }
}

const _: () = assert!(size_of::<GhosttyTerminalScrollViewportValue>() == 16);

/// `GhosttyTerminalScrollbar`, read with `GHOSTTY_TERMINAL_DATA_SCROLLBAR`:
/// rows in the scrollback and screen, the viewport's top row among them, and
/// the rows it shows.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct GhosttyTerminalScrollbar {
    pub total: u64,
    pub offset: u64,
    pub len: u64,
}
const _: () = assert!(size_of::<GhosttyTerminalScrollViewport>() == 24);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyTerminalScrollViewport {
    pub tag: GhosttyTerminalScrollViewportTag,
    pub value: GhosttyTerminalScrollViewportValue,
}

unsafe extern "C" {
    pub fn ghostty_terminal_scroll_viewport(
        terminal: GhosttyTerminal,
        behavior: GhosttyTerminalScrollViewport,
    ) -> GhosttyResult;
}
