//! The event loop: winit events in, [`Event`]s out to the [`App`].

use std::collections::HashMap;
use std::time::Instant;

use softbuffer::{Context, Surface};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{Ime, WindowEvent};
use winit::event_loop::{
    ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy, OwnedDisplayHandle,
};
use winit::platform::wayland::{ActiveEventLoopExtWayland, WindowAttributesWayland};
use winit::platform::x11::WindowAttributesX11;
use winit::window::WindowAttributes;

use crate::PlatformError;
use crate::clipboard::{Clipboard, Clipboards};
use crate::drops::{Drags, Dropped};
use crate::pacing::FramePacer;
use crate::window::{Window, WindowId, WindowOptions};

/// What happened to a window.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Event {
    /// The surface changed size (physical pixels). Resize the terminal to
    /// the new grid size and redraw.
    Resized {
        /// Width.
        width: u32,
        /// Height.
        height: u32,
    },
    /// The display scale factor changed (the window moved to another
    /// monitor, or the desktop's scale changed). A `Resized` follows.
    ScaleChanged(f64),
    /// Draw and present a frame now.
    Redraw,
    /// A key was pressed, repeated or released, ready for libghostty-vt's
    /// key encoder (sync the encoder with the terminal first).
    Key(neno_vt::KeyEvent),
    /// An input method is composing this text (draw it at the cursor);
    /// empty when composing stopped. The cursor range is in bytes.
    ImePreedit {
        /// The text being composed.
        text: String,
        /// The composing cursor, as a byte range in `text`.
        cursor: Option<(usize, usize)>,
    },
    /// An input method finished composing: send this text to the Session.
    ImeCommit(String),
    /// The window gained (`true`) or lost keyboard focus.
    Focused(bool),
    /// The window was hidden (`true`) or shown again (X11 only).
    Occluded(bool),
    /// The user asked to close the window.
    CloseRequested,
    /// The pointer moved, a button went down or up, the wheel turned, or
    /// the pointer left; positions are physical pixels from the window's
    /// top-left corner. `mods` are the modifiers held.
    Pointer {
        /// What happened.
        event: neno_render::ui::PointerEvent,
        /// The modifiers held.
        mods: neno_vt::Mods,
        /// For wheel and touchpad scrolling (`event` is `Scrolled`): how
        /// far, as the device said it, both ways. Programs that track the
        /// mouse are told per line, and a wheel notch scrolls three.
        scroll: Option<crate::ScrollDelta>,
    },
    /// The text on a clipboard, as asked for with
    /// [`crate::Window::read_clipboard`]; `None` when it holds no text.
    ClipboardText {
        /// Which clipboard.
        clipboard: Clipboard,
        /// Its text.
        text: Option<String>,
    },
    /// The image on the clipboard, as asked for with
    /// [`crate::Window::read_paste`] when the clipboard holds no text: the
    /// bytes of a PNG file of at most [`crate::MAX_CLIPBOARD_IMAGE`], or
    /// why it wasn't taken.
    ClipboardImage {
        /// The PNG file.
        image: Result<Vec<u8>, crate::ClipboardImageError>,
    },
    /// Files were dragged onto the window and let go (from a file manager):
    /// the local files, in the order given, and where the pointer was
    /// (physical pixels from the window's top-left corner). `mods` are the
    /// modifiers held when they were let go (Shift: a Transfer rather than
    /// a Drop).
    FilesDropped {
        /// Where.
        x: f64,
        /// Where.
        y: f64,
        /// The files (and folders).
        paths: Vec<std::path::PathBuf>,
        /// The modifiers held.
        mods: neno_vt::Mods,
    },
}

/// The Client application, driven by [`run`].
pub trait App: 'static {
    /// The event loop is ready: open windows.
    fn started(&mut self, platform: &mut Platform<'_>);

    /// Something happened to a window.
    fn event(&mut self, platform: &mut Platform<'_>, window: WindowId, event: Event);

    /// A [`Waker`] woke the event loop: look at whatever other threads
    /// sent (Session output, for instance).
    fn woken(&mut self, platform: &mut Platform<'_>) {
        let _ = platform;
    }
}

/// Wakes the event loop from another thread; the [`App`] gets
/// [`App::woken`]. Many wakes before the loop runs give one call.
#[derive(Clone)]
pub struct Waker(EventLoopProxy);

impl Waker {
    /// Wakes the event loop.
    pub fn wake(&self) {
        self.0.wake_up();
    }
}

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Waker")
    }
}

/// The event loop and the open windows, while the [`App`] handles an
/// event.
pub struct Platform<'a> {
    event_loop: &'a dyn ActiveEventLoop,
    windows: &'a mut HashMap<winit::window::WindowId, Window>,
    context: &'a mut Option<Context<OwnedDisplayHandle>>,
}

impl Platform<'_> {
    /// Opens a window. It gets a `Resized` and a `Redraw` once it's
    /// mapped.
    pub fn open_window(&mut self, options: &WindowOptions) -> Result<WindowId, PlatformError> {
        let wayland = self.event_loop.is_wayland();
        let token = options
            .activation_token
            .clone()
            .map(winit::window::ActivationToken::from_raw);
        let platform: Box<dyn winit::window::PlatformWindowAttributes> = if wayland {
            let mut attributes = WindowAttributesWayland::default().with_name(&options.app_id, "");
            if let Some(token) = token {
                attributes = attributes.with_activation_token(token);
            }
            Box::new(attributes)
        } else {
            let mut attributes =
                WindowAttributesX11::default().with_name(&options.app_id, &options.app_id);
            if let Some(token) = token {
                attributes = attributes.with_activation_token(token);
            }
            Box::new(attributes)
        };
        let attributes = WindowAttributes::default()
            .with_title(&options.title)
            .with_surface_size(LogicalSize::new(options.width, options.height))
            .with_decorations(options.decorations)
            .with_platform_attributes(platform);
        let window = self
            .event_loop
            .create_window(attributes)
            .map_err(PlatformError::window)?;
        // Wayland paces frames with frame callbacks; X11 doesn't, so cap
        // at the monitor's refresh rate.
        let pacer = if wayland {
            FramePacer::uncapped()
        } else {
            let refresh = window
                .current_monitor()
                .and_then(|m| m.current_video_mode())
                .and_then(|mode| mode.refresh_rate_millihertz())
                .map(|mhz| mhz.get());
            FramePacer::for_refresh_rate(refresh)
        };
        if self.context.is_none() {
            *self.context = Some(
                Context::new(self.event_loop.owned_display_handle())
                    .map_err(PlatformError::window)?,
            );
        }
        let context = self.context.as_ref().expect("created above");
        let surface = Surface::new(context, window).map_err(PlatformError::window)?;
        let window = Window::new(surface, pacer);
        let id = window.id();
        self.windows.insert(id.0, window);
        Ok(id)
    }

    /// An open window.
    pub fn window(&mut self, id: WindowId) -> Option<&mut Window> {
        self.windows.get_mut(&id.0)
    }

    /// Closes a window.
    pub fn close_window(&mut self, id: WindowId) {
        self.windows.remove(&id.0);
    }

    /// How many windows are open.
    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    /// A waker for other threads.
    pub fn waker(&self) -> Waker {
        Waker(self.event_loop.create_proxy())
    }

    /// Whether this is a Wayland session (else X11).
    pub fn is_wayland(&self) -> bool {
        self.event_loop.is_wayland()
    }

    /// Ends the event loop: [`run`] returns.
    pub fn exit(&self) {
        self.event_loop.exit();
    }
}

/// Runs the event loop until [`Platform::exit`]. Uses Wayland when
/// `WAYLAND_DISPLAY` is set, else X11 (`WAYLAND_DISPLAY= neno` forces X11).
///
/// EL9's libxkbcommon 1.0.3 prints harmless errors about newer Compose
/// files on every start; `XKB_LOG_LEVEL=critical` in the environment
/// silences them (setting it from here would need `unsafe`).
pub fn run(app: impl App) -> Result<(), PlatformError> {
    let event_loop = EventLoop::new().map_err(PlatformError::event_loop)?;
    event_loop
        .run_app(Box::new(Runner {
            app,
            windows: HashMap::new(),
            context: None,
            started: false,
            origin: Instant::now(),
            clipboards: Clipboards::default(),
            drags: Drags::default(),
        }))
        .map_err(PlatformError::event_loop)
}

struct Runner<A: App> {
    app: A,
    windows: HashMap<winit::window::WindowId, Window>,
    context: Option<Context<OwnedDisplayHandle>>,
    started: bool,
    /// When the loop started: pointer press times count from it.
    origin: Instant,
    clipboards: Clipboards,
    /// Files being dragged over windows.
    drags: Drags,
}

impl<A: App> Runner<A> {
    fn platform<'a>(
        &'a mut self,
        event_loop: &'a dyn ActiveEventLoop,
    ) -> (&'a mut A, Platform<'a>) {
        (
            &mut self.app,
            Platform {
                event_loop,
                windows: &mut self.windows,
                context: &mut self.context,
            },
        )
    }

    /// Serves what windows asked of the clipboards (see
    /// [`crate::clipboard`]).
    fn serve_clipboards(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.clipboards.retry(event_loop);
        loop {
            let asked: Vec<_> = self
                .windows
                .iter_mut()
                .filter(|(_, window)| !window.clipboard.is_empty())
                .map(|(id, window)| (*id, std::mem::take(&mut window.clipboard)))
                .collect();
            if asked.is_empty() {
                return;
            }
            for (id, requests) in asked {
                for answer in self.clipboards.serve(event_loop, id, requests) {
                    // Answering may ask again (a paste that copies, say).
                    self.send(event_loop, id, answer);
                }
            }
        }
    }

    /// Files let go over a window.
    fn files_dropped(&mut self, event_loop: &dyn ActiveEventLoop, dropped: Dropped) {
        let Some(window) = self.windows.get(&dropped.window) else {
            return;
        };
        if dropped.paths.is_empty() {
            return;
        }
        let event = Event::FilesDropped {
            x: dropped.position.0,
            y: dropped.position.1,
            paths: dropped.paths,
            mods: window.keyboard.mods(),
        };
        self.send(event_loop, dropped.window, event);
    }

    fn send(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        id: winit::window::WindowId,
        event: Event,
    ) {
        let (app, mut platform) = self.platform(event_loop);
        app.event(&mut platform, WindowId(id), event);
    }
}

impl<A: App> ApplicationHandler for Runner<A> {
    fn can_create_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
        if !self.started {
            self.started = true;
            let (app, mut platform) = self.platform(event_loop);
            app.started(&mut platform);
        }
    }

    fn proxy_wake_up(&mut self, event_loop: &dyn ActiveEventLoop) {
        let (app, mut platform) = self.platform(event_loop);
        app.woken(&mut platform);
    }

    fn window_event(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let event = match event {
            WindowEvent::SurfaceResized(size) => {
                window.repaint.lost();
                Event::Resized {
                    width: size.width,
                    height: size.height,
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                window.repaint.lost();
                Event::ScaleChanged(scale_factor)
            }
            WindowEvent::RedrawRequested => {
                // One the window didn't ask for (an X11 Expose) puts the
                // whole next frame on screen.
                window.repaint.redraw();
                if window.occluded {
                    return;
                }
                Event::Redraw
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                window.keyboard.modifiers_changed(modifiers.state());
                return;
            }
            WindowEvent::KeyboardInput { event, .. } => {
                self.clipboards.input();
                Event::Key(window.keyboard.key(&event))
            }
            event @ (WindowEvent::PointerMoved { .. }
            | WindowEvent::PointerButton { .. }
            | WindowEvent::PointerLeft { .. }
            | WindowEvent::MouseWheel { .. }) => {
                if matches!(event, WindowEvent::PointerButton { .. }) {
                    self.clipboards.input();
                }
                let Some(pointer) = crate::pointer::translate(&event, self.origin, window.pointer)
                else {
                    return;
                };
                if let neno_render::ui::PointerEvent::Moved { x, y } = pointer {
                    window.pointer = (x, y);
                }
                Event::Pointer {
                    event: pointer,
                    mods: window.keyboard.mods(),
                    scroll: crate::pointer::scroll_delta(&event),
                }
            }
            WindowEvent::DragEntered { id: drag, position } => {
                let position = position.map(|p| (p.x, p.y));
                self.drags.entered(event_loop, id, drag, position);
                return;
            }
            WindowEvent::DragPosition {
                id: drag, position, ..
            } => {
                self.drags.moved(id, drag, (position.x, position.y));
                return;
            }
            WindowEvent::DragDropped { id: drag, .. } => {
                if let Some(dropped) = self.drags.dropped(event_loop, id, drag) {
                    self.files_dropped(event_loop, dropped);
                }
                return;
            }
            WindowEvent::DragLeft { id: drag } => {
                self.drags.left(id, drag);
                return;
            }
            WindowEvent::DataTransferReceived { serial, value, .. } => {
                if let Some(dropped) = self.drags.received(serial, &value) {
                    if let Some(dropped) = dropped {
                        self.files_dropped(event_loop, dropped);
                    }
                    return;
                }
                if let Some((target, answer)) = self.clipboards.received(serial, &value) {
                    self.send(event_loop, target, answer);
                }
                return;
            }
            WindowEvent::Ime(Ime::Preedit(text, cursor)) => Event::ImePreedit { text, cursor },
            WindowEvent::Ime(Ime::Commit(text)) => Event::ImeCommit(text),
            // Whatever was being composed is gone.
            WindowEvent::Ime(Ime::Disabled) => Event::ImePreedit {
                text: String::new(),
                cursor: None,
            },
            WindowEvent::Focused(focused) => {
                window.focused = focused;
                // A window on top that closed gives the focus back.
                window.repaint.lost();
                if !focused {
                    window.keyboard.focus_lost();
                    // A dead key pressed before leaving doesn't compose
                    // with the first key after coming back.
                    window.surface.window().reset_dead_keys();
                }
                Event::Focused(focused)
            }
            WindowEvent::Occluded(occluded) => {
                window.occluded = occluded;
                if !occluded {
                    window.repaint.lost();
                }
                if window.pacer.set_occluded(occluded) {
                    window.redraw_now();
                }
                Event::Occluded(occluded)
            }
            WindowEvent::CloseRequested => Event::CloseRequested,
            _ => return,
        };
        self.send(event_loop, id, event);
    }

    fn about_to_wait(&mut self, event_loop: &dyn ActiveEventLoop) {
        // Sizes taken at once on request (`Window::request_size`).
        let resized: Vec<_> = self
            .windows
            .iter_mut()
            .filter_map(|(id, window)| Some((*id, window.resized.take()?)))
            .collect();
        for (id, (width, height)) in resized {
            self.send(event_loop, id, Event::Resized { width, height });
        }
        self.serve_clipboards(event_loop);
        // Fire frames that were held back to the refresh rate, then sleep
        // until the next one; with none pending, sleep until an event.
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        for window in self.windows.values_mut() {
            if window.pacer.due(now) {
                window.redraw_now();
            }
            if let Some(deadline) = window.pacer.deadline() {
                next = Some(next.map_or(deadline, |n| n.min(deadline)));
            }
        }
        event_loop.set_control_flow(match next {
            Some(deadline) => ControlFlow::WaitUntil(deadline),
            None => ControlFlow::Wait,
        });
    }
}
