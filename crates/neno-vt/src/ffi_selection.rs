//! Raw declarations for libghostty-vt's selection API (`selection.h`,
//! `point.h`, `grid_ref.h`, `paste.h`, part of `terminal.h` and
//! `formatter.h`).
//!
//! Written by hand from the headers of the pinned release, like `ffi.rs`,
//! and kept in its own file so that selection work touches different files
//! from the terminal core and the renderer.

#![allow(dead_code)]

use std::ffi::{c_char, c_int, c_void};

use crate::ffi::{
    GhosttyAllocator, GhosttyFormatterOption, GhosttyResult, GhosttyTerminal, GhosttyTerminalData,
    GhosttyTerminalOption,
};

// ---- point.h ----

/// `GhosttyPointCoordinate`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyPointCoordinate {
    pub x: u16,
    pub y: u32,
}

/// `GhosttyPointValue` (a union padded to 16 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub union GhosttyPointValue {
    pub coordinate: GhosttyPointCoordinate,
    pub padding: [u64; 2],
}

/// `GhosttyPointTag`.
pub type GhosttyPointTag = c_int;
pub const GHOSTTY_POINT_TAG_ACTIVE: GhosttyPointTag = 0;
pub const GHOSTTY_POINT_TAG_VIEWPORT: GhosttyPointTag = 1;

/// `GhosttyPoint`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyPoint {
    pub tag: GhosttyPointTag,
    pub value: GhosttyPointValue,
}

// ---- grid_ref.h ----

/// `GhosttyGridRef` (frozen layout; a zeroed value points at nothing).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttyGridRef {
    pub node: *mut c_void,
    pub x: u16,
    pub y: u16,
}

impl Default for GhosttyGridRef {
    fn default() -> GhosttyGridRef {
        GhosttyGridRef {
            node: std::ptr::null_mut(),
            x: 0,
            y: 0,
        }
    }
}

// ---- selection.h / types.h ----

/// `GhosttySelection` (frozen layout).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct GhosttySelection {
    pub start: GhosttyGridRef,
    pub end: GhosttyGridRef,
    pub rectangle: bool,
}

/// `GhosttySurfacePosition`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttySurfacePosition {
    pub x: f64,
    pub y: f64,
}

/// `GhosttySelectionGestureGeometry`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GhosttySelectionGestureGeometry {
    pub columns: u32,
    pub cell_width: u32,
    pub padding_left: u32,
    pub screen_height: u32,
}

/// Opaque `struct GhosttySelectionGestureImpl`.
#[repr(C)]
pub struct GhosttySelectionGestureImpl {
    _private: [u8; 0],
}
pub type GhosttySelectionGesture = *mut GhosttySelectionGestureImpl;

/// Opaque `struct GhosttySelectionGestureEventImpl`.
#[repr(C)]
pub struct GhosttySelectionGestureEventImpl {
    _private: [u8; 0],
}
pub type GhosttySelectionGestureEvent = *mut GhosttySelectionGestureEventImpl;

/// `GhosttySelectionGestureData`.
pub type GhosttySelectionGestureData = c_int;
/// `uint8_t*`; 0 means no gesture is active.
pub const GHOSTTY_SELECTION_GESTURE_DATA_CLICK_COUNT: GhosttySelectionGestureData = 1;
/// `bool*`.
pub const GHOSTTY_SELECTION_GESTURE_DATA_DRAGGED: GhosttySelectionGestureData = 2;

/// `GhosttySelectionGestureEventType`.
pub type GhosttySelectionGestureEventType = c_int;
pub const GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_PRESS: GhosttySelectionGestureEventType = 0;
pub const GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_RELEASE: GhosttySelectionGestureEventType = 1;
pub const GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_DRAG: GhosttySelectionGestureEventType = 2;

/// `GhosttySelectionGestureEventOption`.
pub type GhosttySelectionGestureEventOption = c_int;
/// `GhosttyGridRef*`.
pub const GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REF: GhosttySelectionGestureEventOption = 1;
/// `GhosttySurfacePosition*`.
pub const GHOSTTY_SELECTION_GESTURE_EVENT_OPT_POSITION: GhosttySelectionGestureEventOption = 2;
/// `double*`, pixels.
pub const GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REPEAT_DISTANCE: GhosttySelectionGestureEventOption =
    3;
/// `uint64_t*`, a monotonic time in nanoseconds.
pub const GHOSTTY_SELECTION_GESTURE_EVENT_OPT_TIME_NS: GhosttySelectionGestureEventOption = 4;
/// `uint64_t*`, nanoseconds.
pub const GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REPEAT_INTERVAL_NS:
    GhosttySelectionGestureEventOption = 5;
/// `bool*`.
pub const GHOSTTY_SELECTION_GESTURE_EVENT_OPT_RECTANGLE: GhosttySelectionGestureEventOption = 8;
/// `GhosttySelectionGestureGeometry*`.
pub const GHOSTTY_SELECTION_GESTURE_EVENT_OPT_GEOMETRY: GhosttySelectionGestureEventOption = 9;

// ---- terminal.h / formatter.h ----

/// `GhosttySelection*`; NULL clears the selection.
pub const GHOSTTY_TERMINAL_OPT_SELECTION: GhosttyTerminalOption = 22;
/// `GhosttySelection*`; GHOSTTY_NO_VALUE without a selection.
pub const GHOSTTY_TERMINAL_DATA_SELECTION: GhosttyTerminalData = 31;
/// `GhosttySelection*`: format only the selection.
pub const GHOSTTY_FORMATTER_OPT_SELECTION: GhosttyFormatterOption = 4;

unsafe extern "C" {
    // terminal.h
    pub fn ghostty_terminal_grid_ref(
        terminal: GhosttyTerminal,
        point: GhosttyPoint,
        out_ref: *mut GhosttyGridRef,
    ) -> GhosttyResult;

    // selection.h
    pub fn ghostty_selection_gesture_new(
        allocator: *const GhosttyAllocator,
        out_gesture: *mut GhosttySelectionGesture,
    ) -> GhosttyResult;
    pub fn ghostty_selection_gesture_free(
        gesture: GhosttySelectionGesture,
        terminal: GhosttyTerminal,
    );
    pub fn ghostty_selection_gesture_reset(
        gesture: GhosttySelectionGesture,
        terminal: GhosttyTerminal,
    );
    pub fn ghostty_selection_gesture_get(
        gesture: GhosttySelectionGesture,
        terminal: GhosttyTerminal,
        data: GhosttySelectionGestureData,
        value: *mut c_void,
    ) -> GhosttyResult;
    pub fn ghostty_selection_gesture_event_new(
        allocator: *const GhosttyAllocator,
        out_event: *mut GhosttySelectionGestureEvent,
        event_type: GhosttySelectionGestureEventType,
    ) -> GhosttyResult;
    pub fn ghostty_selection_gesture_event_free(event: GhosttySelectionGestureEvent);
    pub fn ghostty_selection_gesture_event_set(
        event: GhosttySelectionGestureEvent,
        option: GhosttySelectionGestureEventOption,
        value: *const c_void,
    ) -> GhosttyResult;
    pub fn ghostty_selection_gesture_event(
        gesture: GhosttySelectionGesture,
        terminal: GhosttyTerminal,
        event: GhosttySelectionGestureEvent,
        out_selection: *mut GhosttySelection,
    ) -> GhosttyResult;

    // paste.h
    pub fn ghostty_paste_encode(
        data: *mut c_char,
        data_len: usize,
        bracketed: bool,
        buf: *mut u8,
        buf_len: usize,
        out_written: *mut usize,
    ) -> GhosttyResult;
}
