//! What a window's state needs from the window on screen.

use neno_platform::Clipboard;
use neno_render::ui::{CursorShape, ResizeDirection};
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

    /// Turns input methods off (a password field has focus).
    fn disable_ime(&mut self) {}

    /// Starts moving the window with the pointer (from the title bar),
    /// while the button is still down.
    fn drag_window(&mut self) {}

    /// Starts resizing the window from an edge or corner, while the button
    /// is still down.
    fn drag_resize_window(&mut self, direction: ResizeDirection) {
        let _ = direction;
    }

    /// Shows the desktop's window menu at `(x, y)` (physical pixels).
    fn show_window_menu(&mut self, x: f64, y: f64) {
        let _ = (x, y);
    }

    /// Minimises the window.
    fn minimize(&mut self) {}

    /// Raises the window and gives it focus (the user opened its Host
    /// again), as far as the desktop allows.
    fn focus(&mut self) {}

    /// Maximises the window, or restores it.
    fn set_maximized(&mut self, maximized: bool) {
        let _ = maximized;
    }

    /// Whether the window is maximised.
    fn is_maximized(&self) -> bool {
        false
    }

    /// Shows this pointer shape over the window.
    fn set_cursor(&mut self, shape: CursorShape) {
        let _ = shape;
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

    /// Asks for what a paste takes from the clipboard: its text, as
    /// [`neno_platform::Event::ClipboardText`], or, when it holds only an
    /// image, the image as [`neno_platform::Event::ClipboardImage`].
    fn read_paste(&mut self) {
        self.read_clipboard(Clipboard::Standard);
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

    fn disable_ime(&mut self) {
        neno_platform::Window::disable_ime(self);
    }

    fn drag_window(&mut self) {
        neno_platform::Window::drag_window(self);
    }

    fn drag_resize_window(&mut self, direction: ResizeDirection) {
        neno_platform::Window::drag_resize_window(self, direction);
    }

    fn show_window_menu(&mut self, x: f64, y: f64) {
        neno_platform::Window::show_window_menu(self, x, y);
    }

    fn minimize(&mut self) {
        neno_platform::Window::minimize(self);
    }

    fn focus(&mut self) {
        neno_platform::Window::focus(self);
    }

    fn set_maximized(&mut self, maximized: bool) {
        neno_platform::Window::set_maximized(self, maximized);
    }

    fn is_maximized(&self) -> bool {
        neno_platform::Window::is_maximized(self)
    }

    fn set_cursor(&mut self, shape: CursorShape) {
        neno_platform::Window::set_cursor(self, shape);
    }

    fn set_clipboard(&mut self, clipboard: Clipboard, text: String) {
        neno_platform::Window::set_clipboard(self, clipboard, text);
    }

    fn read_clipboard(&mut self, clipboard: Clipboard) {
        neno_platform::Window::read_clipboard(self, clipboard);
    }

    fn read_paste(&mut self) {
        neno_platform::Window::read_paste(self);
    }
}
