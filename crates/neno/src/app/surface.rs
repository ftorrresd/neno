//! What a window's state needs from the window on screen.

use neno_platform::Clipboard;
use neno_render::{Damage, Frame};

/// A window's drawing surface, as [`super::Connection`] uses it: the
/// platform's window in the app, a headless surface in tests.
pub trait Surface {
    /// The surface size in physical pixels: the size frames must have.
    fn size(&self) -> (u32, u32);

    /// The display scale factor.
    fn scale_factor(&self) -> f64;

    /// Asks for a redraw: [`neno_platform::Event::Redraw`] comes when the
    /// display is ready for a frame.
    fn request_redraw(&mut self);

    /// Puts `frame` on screen, copying only `damage` where it can.
    fn present(&mut self, frame: &Frame, damage: &Damage) -> Result<(), String>;

    /// Sets the window's title.
    fn set_title(&mut self, title: &str) {
        let _ = title;
    }

    /// Turns on input methods, composing at the cursor cell
    /// `(x, y, width, height)` in physical pixels.
    fn enable_ime(&mut self, cursor: (u32, u32, u32, u32)) {
        let _ = cursor;
    }

    /// Moves the input method's composing box to the cursor cell.
    fn set_ime_cursor(&mut self, cursor: (u32, u32, u32, u32)) {
        let _ = cursor;
    }

    /// Puts `text` on `clipboard`.
    fn set_clipboard(&mut self, clipboard: Clipboard, text: String) {
        let _ = (clipboard, text);
    }

    /// Asks for the text on `clipboard`, which comes as
    /// [`neno_platform::Event::ClipboardText`].
    fn read_clipboard(&mut self, clipboard: Clipboard) {
        let _ = clipboard;
    }
}

impl Surface for neno_platform::Window {
    fn size(&self) -> (u32, u32) {
        neno_platform::Window::size(self)
    }

    fn scale_factor(&self) -> f64 {
        neno_platform::Window::scale_factor(self)
    }

    fn request_redraw(&mut self) {
        neno_platform::Window::request_redraw(self);
    }

    fn present(&mut self, frame: &Frame, damage: &Damage) -> Result<(), String> {
        neno_platform::Window::present(self, frame, damage).map_err(|error| error.to_string())
    }

    fn set_title(&mut self, title: &str) {
        neno_platform::Window::set_title(self, title);
    }

    fn enable_ime(&mut self, cursor: (u32, u32, u32, u32)) {
        neno_platform::Window::enable_ime(self, cursor);
    }

    fn set_ime_cursor(&mut self, cursor: (u32, u32, u32, u32)) {
        neno_platform::Window::set_ime_cursor(self, cursor);
    }

    fn set_clipboard(&mut self, clipboard: Clipboard, text: String) {
        neno_platform::Window::set_clipboard(self, clipboard, text);
    }

    fn read_clipboard(&mut self, clipboard: Clipboard) {
        neno_platform::Window::read_clipboard(self, clipboard);
    }
}
