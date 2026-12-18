//! A window: a winit window with a softbuffer surface, frame pacing and
//! keyboard state.

use std::num::NonZeroU32;
use std::time::Instant;

use neno_render::{Damage, Frame};
use softbuffer::Surface;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event_loop::OwnedDisplayHandle;
use winit::window::{
    ImeCapabilities, ImeEnableRequest, ImeHint, ImePurpose, ImeRequest, ImeRequestData,
    Window as WinitWindow,
};

use crate::PlatformError;
use crate::clipboard::{Clipboard, Request};
use crate::keyboard::Keyboard;
use crate::pacing::{FramePacer, Pace};
use crate::repaint::Repaint;

/// Identifies a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowId(pub(crate) winit::window::WindowId);

impl WindowId {
    /// A window id from a number: for code that stands in for the
    /// platform without a display (tests of the app's windows). The ids of
    /// real windows come from [`crate::Platform::open_window`].
    pub const fn from_raw(id: u64) -> WindowId {
        WindowId(winit::window::WindowId::from_raw(id as usize))
    }

    /// The number this id stands for.
    pub const fn into_raw(self) -> u64 {
        self.0.into_raw() as u64
    }
}

/// What a new window looks like.
#[derive(Clone, Debug)]
pub struct WindowOptions {
    /// The title.
    pub title: String,
    /// The surface width in logical pixels.
    pub width: f64,
    /// The surface height in logical pixels.
    pub height: f64,
    /// The Wayland app id and X11 `WM_CLASS` (`"neno"`).
    pub app_id: String,
    /// Whether the desktop draws the title bar and frame. Off for neno's
    /// windows, which draw their own (ADR 0015): see [`Window::drag_window`].
    pub decorations: bool,
    /// The desktop's activation token for the user action that opens the
    /// window (`XDG_ACTIVATION_TOKEN` on Wayland, `DESKTOP_STARTUP_ID` on
    /// X11), so that the window gets focus.
    pub activation_token: Option<String>,
}

impl Default for WindowOptions {
    fn default() -> WindowOptions {
        WindowOptions {
            title: "neno".to_owned(),
            width: 800.0,
            height: 500.0,
            app_id: "neno".to_owned(),
            decorations: true,
            activation_token: None,
        }
    }
}

/// An open window. Draw into it with [`Window::present`] when
/// [`crate::Event::Redraw`] arrives; ask for that with
/// [`Window::request_redraw`].
pub struct Window {
    pub(crate) surface: Surface<OwnedDisplayHandle, Box<dyn WinitWindow>>,
    pub(crate) pacer: FramePacer,
    /// Whether the next frame must go on screen whole.
    pub(crate) repaint: Repaint,
    pub(crate) keyboard: Keyboard,
    buffer_size: (u32, u32),
    pub(crate) focused: bool,
    pub(crate) occluded: bool,
    /// A size the window took at once on request, for a `Resized` event.
    pub(crate) resized: Option<(u32, u32)>,
    /// Where the pointer last moved to (physical pixels).
    pub(crate) pointer: (f64, f64),
    /// What this window asked of the clipboards, served by the runner.
    pub(crate) clipboard: Vec<Request>,
}

impl Window {
    pub(crate) fn new(
        surface: Surface<OwnedDisplayHandle, Box<dyn WinitWindow>>,
        pacer: FramePacer,
    ) -> Window {
        Window {
            surface,
            pacer,
            repaint: Repaint::default(),
            keyboard: Keyboard::new(),
            buffer_size: (0, 0),
            focused: false,
            occluded: false,
            resized: None,
            pointer: (0.0, 0.0),
            clipboard: Vec::new(),
        }
    }

    fn winit(&self) -> &dyn WinitWindow {
        self.surface.window().as_ref()
    }

    /// This window's id.
    pub fn id(&self) -> WindowId {
        WindowId(self.winit().id())
    }

    /// The surface size in physical pixels: the size frames must have.
    pub fn size(&self) -> (u32, u32) {
        let size = self.winit().surface_size();
        (size.width, size.height)
    }

    /// The display scale factor (1.0, 1.25, 2.0, ...).
    pub fn scale_factor(&self) -> f64 {
        self.winit().scale_factor()
    }

    /// Whether the window has keyboard focus.
    pub fn focused(&self) -> bool {
        self.focused
    }

    /// Whether the window is hidden (minimised or covered), as far as the
    /// display server says (X11 only; on Wayland the compositor simply
    /// stops asking for frames).
    pub fn occluded(&self) -> bool {
        self.occluded
    }

    /// The keyboard state (modifiers held).
    pub fn keyboard(&self) -> &Keyboard {
        &self.keyboard
    }

    /// Puts `text` on `clipboard`. On Wayland this takes effect only once
    /// this process has had a key press or click (the display server wants
    /// one); a write before that waits for it.
    pub fn set_clipboard(&mut self, clipboard: Clipboard, text: String) {
        self.clipboard.push(Request::Write(clipboard, text));
    }

    /// Asks for the text on `clipboard`: a [`crate::Event::ClipboardText`]
    /// brings it.
    pub fn read_clipboard(&mut self, clipboard: Clipboard) {
        self.clipboard.push(Request::Read(clipboard));
    }

    /// Asks for what a paste takes from the clipboard: its text
    /// ([`crate::Event::ClipboardText`]), or, when it holds no text but an
    /// image, the image as a PNG file ([`crate::Event::ClipboardImage`]).
    pub fn read_paste(&mut self) {
        self.clipboard.push(Request::Paste);
    }

    /// Asks for a new surface size in physical pixels. The display server
    /// may adjust or refuse it (a maximised or tiled window keeps its
    /// size); a [`crate::Event::Resized`] follows with the size the window
    /// gets.
    pub fn request_size(&mut self, width: u32, height: u32) {
        let size = PhysicalSize::new(width, height).into();
        // Wayland applies it at once and reports no resize of its own; X11
        // reports it once the server has resized the window.
        if let Some(size) = self.winit().request_surface_size(size) {
            self.resized = Some((size.width, size.height));
        }
    }

    /// Sets the title.
    pub fn set_title(&self, title: &str) {
        self.winit().set_title(title);
    }

    /// Asks for a [`crate::Event::Redraw`]: now, at the next display
    /// refresh if a frame was just presented, or once the window is shown
    /// again if it's hidden. Many requests before then give one redraw.
    pub fn request_redraw(&mut self) {
        match self.pacer.request(Instant::now()) {
            Pace::Now => self.redraw_now(),
            // The event loop wakes at the deadline (see `Runner`).
            Pace::At(_) | Pace::Hidden => {}
        }
    }

    /// Asks winit for a redraw now.
    pub(crate) fn redraw_now(&mut self) {
        self.repaint.asked();
        self.winit().request_redraw();
    }

    /// Presents `frame`, which must be [`Window::size`] big, copying only
    /// the `damage` rectangles when the surface still holds the previous
    /// frame. Presenting nothing (empty damage) does nothing, except after
    /// a redraw the system asked for (an X11 Expose when a window on top
    /// went away, a resize, the window shown again): then the whole frame
    /// goes on screen, whatever the damage.
    pub fn present(&mut self, frame: &Frame, damage: &Damage) -> Result<(), PlatformError> {
        let (Some(w), Some(h)) = (
            NonZeroU32::new(frame.width()),
            NonZeroU32::new(frame.height()),
        ) else {
            return Ok(());
        };
        let whole = self.repaint.take_whole();
        if damage.is_empty() && !whole {
            return Ok(());
        }
        let everything;
        let damage = if whole {
            everything = Damage::full(w.get(), h.get());
            &everything
        } else {
            damage
        };
        let mut full = damage.is_full();
        if self.buffer_size != (w.get(), h.get()) {
            self.surface.resize(w, h).map_err(PlatformError::present)?;
            self.buffer_size = (w.get(), h.get());
            full = true;
        }
        self.surface.window().pre_present_notify();
        let mut buffer = self.surface.buffer_mut().map_err(PlatformError::present)?;
        // Age 1: the buffer holds the frame presented last, so copying the
        // damaged rows is enough. Anything else: copy the whole frame.
        if full || buffer.age() != 1 {
            buffer.copy_from_slice(frame.pixels());
        } else {
            let width = frame.width() as usize;
            for rect in damage.rects() {
                for y in rect.y..rect.y + rect.height {
                    let start = y as usize * width + rect.x as usize;
                    let end = start + rect.width as usize;
                    buffer[start..end].copy_from_slice(&frame.pixels()[start..end]);
                }
            }
        }
        let rects: Vec<softbuffer::Rect> = damage
            .rects()
            .iter()
            .filter_map(|r| {
                Some(softbuffer::Rect {
                    x: r.x,
                    y: r.y,
                    width: NonZeroU32::new(r.width)?,
                    height: NonZeroU32::new(r.height)?,
                })
            })
            .collect();
        buffer
            .present_with_damage(&rects)
            .map_err(PlatformError::present)?;
        self.pacer.presented(Instant::now());
        Ok(())
    }

    /// The pixels on screen, read back from the display server: X11 only
    /// (`None` on Wayland). For display smoke tests.
    pub fn read_back(&mut self) -> Option<Vec<u32>> {
        self.surface.fetch().ok()
    }

    /// Turns on input methods (IME) for terminal text, with the composing
    /// box at the cursor cell `(x, y, width, height)` in physical pixels.
    /// Composed text then arrives as [`crate::Event::ImeCommit`].
    pub fn enable_ime(&self, cursor: (u32, u32, u32, u32)) {
        let caps = ImeCapabilities::new()
            .with_hint_and_purpose()
            .with_cursor_area();
        if let Some(request) = ImeEnableRequest::new(caps, ime_data(cursor)) {
            // Fails when the platform has no IME; keys still arrive.
            let _ = self.winit().request_ime_update(ImeRequest::Enable(request));
        }
    }

    /// Moves the IME composing box to the cursor cell.
    pub fn set_ime_cursor(&self, cursor: (u32, u32, u32, u32)) {
        let _ = self
            .winit()
            .request_ime_update(ImeRequest::Update(ime_data(cursor)));
    }

    /// Turns input methods off.
    pub fn disable_ime(&self) {
        let _ = self.winit().request_ime_update(ImeRequest::Disable);
    }
}

fn ime_data((x, y, w, h): (u32, u32, u32, u32)) -> ImeRequestData {
    ImeRequestData::default()
        .with_hint_and_purpose(ImeHint::NONE, ImePurpose::Terminal)
        .with_cursor_area(
            PhysicalPosition::new(x, y).into(),
            PhysicalSize::new(w, h).into(),
        )
}

/// Moving, resizing and the window menu, for neno's own title bar (ADR
/// 0015): windows open without the desktop's title bar when
/// [`WindowOptions::decorations`] is off.
impl Window {
    /// Starts moving the window with the pointer. Call it while the
    /// button that started the drag is still down (Wayland needs that).
    pub fn drag_window(&self) {
        // Refused when no button is down or the platform can't.
        let _ = self.winit().drag_window();
    }

    /// Starts resizing the window from an edge or corner with the
    /// pointer, while the button is still down.
    pub fn drag_resize_window(&self, direction: neno_render::ui::ResizeDirection) {
        let _ = self.winit().drag_resize_window(resize_direction(direction));
    }

    /// Shows the desktop's window menu at `(x, y)` (physical pixels in the
    /// window). Wayland only: X11 has no request for it.
    pub fn show_window_menu(&self, x: f64, y: f64) {
        self.winit()
            .show_window_menu(winit::dpi::PhysicalPosition::new(x, y).into());
    }

    /// Raises the window and gives it focus, as far as the desktop lets
    /// a program do that: X11 does; Wayland lets only the user (or a
    /// program with an activation token from the user's action) focus a
    /// window, so there the window asks for the user's attention instead.
    pub fn focus(&self) {
        self.winit().set_minimized(false);
        self.winit().focus_window();
        if !self.winit().has_focus() {
            self.winit()
                .request_user_attention(Some(winit::window::UserAttentionType::Informational));
        }
    }

    /// Minimises the window.
    pub fn minimize(&self) {
        self.winit().set_minimized(true);
    }

    /// Maximises the window, or restores it.
    pub fn set_maximized(&self, maximized: bool) {
        self.winit().set_maximized(maximized);
    }

    /// Whether the window is maximised.
    pub fn is_maximized(&self) -> bool {
        self.winit().is_maximized()
    }

    /// Shows this pointer shape over the window.
    pub fn set_cursor(&self, shape: neno_render::ui::CursorShape) {
        use neno_render::ui::CursorShape;
        use winit::cursor::CursorIcon;
        let icon = match shape {
            CursorShape::Default => CursorIcon::Default,
            CursorShape::Text => CursorIcon::Text,
            CursorShape::Resize(direction) => resize_direction(direction).into(),
        };
        self.winit().set_cursor(icon.into());
    }
}

fn resize_direction(direction: neno_render::ui::ResizeDirection) -> winit::window::ResizeDirection {
    use neno_render::ui::ResizeDirection as Ours;
    use winit::window::ResizeDirection as Winit;
    match direction {
        Ours::North => Winit::North,
        Ours::South => Winit::South,
        Ours::East => Winit::East,
        Ours::West => Winit::West,
        Ours::NorthEast => Winit::NorthEast,
        Ours::NorthWest => Winit::NorthWest,
        Ours::SouthEast => Winit::SouthEast,
        Ours::SouthWest => Winit::SouthWest,
    }
}
