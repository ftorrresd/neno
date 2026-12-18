//! The Client's platform layer (spec: "Platform"; ADRs 0007, 0010, 0015):
//! a thin wrapper over winit 0.31 (pinned beta) and softbuffer. Nothing
//! else in neno touches winit.
//!
//! - [`run`] drives an [`App`] with [`Event`]s: resize, scale, redraw,
//!   keys (already translated for libghostty-vt's key encoder), IME text,
//!   pointer (mouse, wheel, touchpad), focus, visibility, close.
//! - [`Window::present`] puts a [`neno_render::Frame`] on screen with
//!   damage, so only changed rows are copied and sent.
//! - Frames are paced ([`FramePacer`]): at most one per display refresh,
//!   none while hidden, and none unless asked for with
//!   [`Window::request_redraw`], so an idle window costs nothing.
//! - [`Waker`] wakes the loop from other threads (Session output).
//! - Pointer events come as [`Event::Pointer`]; text goes on and comes off
//!   the clipboard and the primary selection with [`Window::set_clipboard`]
//!   and [`Window::read_clipboard`] ([`Event::ClipboardText`]); a paste
//!   ([`Window::read_paste`]) takes the clipboard's text, else its PNG
//!   image ([`Event::ClipboardImage`]).
//! - Files dragged onto a window from a file manager come as
//!   [`Event::FilesDropped`].
//! - [`display_libraries`] says which of the display libraries winit and
//!   softbuffer load at run time can be loaded here (ADR 0010), for
//!   `neno --doctor`.

mod clipboard;
mod drops;
mod keyboard;
mod libraries;
mod pacing;
mod pointer;
mod repaint;
mod runner;
mod window;

pub use clipboard::{Clipboard, ClipboardImageError, MAX_CLIPBOARD_IMAGE};
pub use keyboard::Keyboard;
pub use libraries::{Backend, DisplayLibrary, display_libraries, usable_backends};
pub use pacing::{FramePacer, Pace};
pub use pointer::ScrollDelta;
pub use runner::{App, Event, Platform, Waker, run};
pub use window::{Window, WindowId, WindowOptions};

/// A platform failure: no display, a window or surface that couldn't be
/// made, or a frame that couldn't be presented.
#[derive(Debug)]
pub struct PlatformError {
    what: &'static str,
    detail: String,
}

impl PlatformError {
    pub(crate) fn event_loop(e: impl std::fmt::Display) -> PlatformError {
        PlatformError {
            what: "no display (is WAYLAND_DISPLAY or DISPLAY set?)",
            detail: e.to_string(),
        }
    }

    pub(crate) fn window(e: impl std::fmt::Display) -> PlatformError {
        PlatformError {
            what: "couldn't open a window",
            detail: e.to_string(),
        }
    }

    pub(crate) fn present(e: impl std::fmt::Display) -> PlatformError {
        PlatformError {
            what: "couldn't present a frame",
            detail: e.to_string(),
        }
    }
}

impl std::fmt::Display for PlatformError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.what, self.detail)
    }
}

impl std::error::Error for PlatformError {}
