//! A Host's window (a `HostWindow`) on a headless surface, against a Host
//! on this computer (`common::local`): the event loop's part played by the
//! test. The surface keeps its own clipboards, so copy and paste can be
//! watched without a display.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neno::app::{
    AppConfig, Closing, Connector, Core, DesktopNotification, HostWindow, Look, Next, Notifier,
    Surface,
};
use neno_client_core::bridge::{BridgeOptions, ClientIdentity, Launcher};
use neno_client_core::config::Host;
use neno_platform::{Clipboard, ClipboardImageError, Event};
use neno_render::{CellSize, Damage, FontSettings, Fonts, Frame, TerminalRenderer};

use neno_vt::KeyEvent;

use super::keys::{release, typing};
use super::local::LocalHost;

pub const TIMEOUT: Duration = Duration::from_secs(20);

/// A window without a display: it keeps what would be on screen, and a
/// clipboard and primary selection of its own.
pub struct Headless {
    pub size: (u32, u32),
    pub redraw: bool,
    pub screen: Vec<u32>,
    pub frames: u32,
    pub clipboards: HashMap<Clipboard, String>,
    /// Reads asked for and not answered yet.
    pub reads: Vec<Clipboard>,
    /// Every read ever asked for.
    pub reads_asked: u32,
    /// What the clipboard offers as an image when it holds no text.
    pub image: Option<Result<Vec<u8>, ClipboardImageError>>,
    /// Pastes asked for and not answered yet.
    pub pastes: u32,
}

impl Headless {
    pub fn new(width: u32, height: u32) -> Headless {
        Headless {
            size: (width, height),
            redraw: false,
            screen: Vec::new(),
            frames: 0,
            clipboards: HashMap::new(),
            reads: Vec::new(),
            reads_asked: 0,
            image: None,
            pastes: 0,
        }
    }
}

impl Surface for Headless {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn scale_factor(&self) -> f64 {
        1.0
    }

    fn request_redraw(&mut self) {
        self.redraw = true;
    }

    fn present(&mut self, frame: &Frame, damage: &Damage) -> Result<(), String> {
        if !damage.is_empty() {
            self.screen = frame.pixels().to_vec();
            self.frames += 1;
        }
        Ok(())
    }

    fn set_clipboard(&mut self, clipboard: Clipboard, text: String) {
        self.clipboards.insert(clipboard, text);
    }

    fn read_clipboard(&mut self, clipboard: Clipboard) {
        self.reads.push(clipboard);
        self.reads_asked += 1;
    }

    fn read_paste(&mut self) {
        self.pastes += 1;
        self.reads_asked += 1;
    }
}

/// Keeps the desktop notifications a window sends, instead of showing them.
#[derive(Default)]
pub struct Notifications(Mutex<Vec<DesktopNotification>>);

impl Notifier for Notifications {
    fn notify(&self, notification: DesktopNotification) {
        self.0.lock().unwrap().push(notification);
    }
}

/// A window on a Host on this computer.
pub struct Window {
    pub host: LocalHost,
    /// The desktop notifications the window sent.
    pub notifications: Arc<Notifications>,
    /// Where the window's downloads go (its "Downloads folder").
    pub downloads: tempfile::TempDir,
    _core: Core,
    wakes: Receiver<()>,
    pub surface: Headless,
    host_window: Option<HostWindow>,
    pub next: Next,
    /// When the last click was, for double-click detection.
    clock: Duration,
}

impl Window {
    pub fn open(width: u32, height: u32) -> Window {
        Window::open_on(Host::alias("lab"), width, height)
    }

    /// A window on `host` (its settings; the Host itself is local).
    pub fn open_on(host: Host, width: u32, height: u32) -> Window {
        Window::open_with(host, width, height, |core| core)
    }

    /// A window on `host` (its settings), which is `local`.
    pub fn open_at(local: LocalHost, host: Host, width: u32, height: u32) -> Window {
        Window::open_at_with(local, host, width, height, |core| core)
    }

    /// A window on `host`, with the client core `adjust` makes of the
    /// usual one (a reconnect policy, say).
    pub fn open_with(
        host: Host,
        width: u32,
        height: u32,
        adjust: impl FnOnce(Core) -> Core,
    ) -> Window {
        Window::open_at_with(LocalHost::new(), host, width, height, adjust)
    }

    /// [`Window::open_with`] on `local`, a Host on this computer that a
    /// test prepared (Sessions started or Interrupted before the window
    /// connects).
    pub fn open_at_with(
        local: LocalHost,
        host: Host,
        width: u32,
        height: u32,
        adjust: impl FnOnce(Core) -> Core,
    ) -> Window {
        let connector = Connector::Local {
            launcher: local.launcher(),
            options: BridgeOptions {
                client: ClientIdentity::new("desk"),
                request_timeout: TIMEOUT,
                ..BridgeOptions::default()
            },
        };
        Window::open_through(connector, local, host, width, height, adjust)
    }

    /// A window that reaches `host` through `connector` (over SSH, say);
    /// `local` is only kept.
    pub fn open_through(
        connector: Connector,
        local: LocalHost,
        host: Host,
        width: u32,
        height: u32,
        adjust: impl FnOnce(Core) -> Core,
    ) -> Window {
        let (tx, wakes) = channel();
        let core = Core::new(
            connector,
            Arc::new(move || {
                let _ = tx.send(());
            }),
        )
        .expect("start the client core");
        let core = adjust(core);
        let notifications = Arc::new(Notifications::default());
        let downloads = tempfile::Builder::new()
            .prefix("neno-downloads")
            .tempdir()
            .unwrap();
        let core = core
            .with_notifier(notifications.clone())
            .with_downloads_dir(downloads.path().to_owned());
        let mut surface = Headless::new(width, height);
        let connection = HostWindow::open(
            &core,
            host,
            Fonts::embedded(),
            &Look::default(),
            &mut surface,
        );
        let mut window = Window {
            host: local,
            notifications,
            downloads,
            _core: core,
            wakes,
            surface,
            host_window: Some(connection),
            next: Next::Open,
            clock: Duration::ZERO,
        };
        window.draw();
        window
    }

    pub fn launcher(&self) -> Launcher {
        self.host.launcher()
    }

    pub fn host_window(&self) -> &HostWindow {
        self.host_window.as_ref().expect("open")
    }

    pub fn host_window_mut(&mut self) -> &mut HostWindow {
        self.host_window.as_mut().expect("open")
    }

    /// Gives the window the configuration in effect, as the Client does.
    pub fn configure(&mut self, config: &AppConfig) {
        let connection = self.host_window.as_mut().expect("open");
        connection.configure(config, &mut self.surface);
        self.draw();
    }

    /// Files let go over the window at `(x, y)` with Shift held.
    pub fn shift_drop(&mut self, x: f64, y: f64, paths: Vec<std::path::PathBuf>) {
        self.event(Event::FilesDropped {
            x,
            y,
            paths,
            mods: neno_vt::Mods::SHIFT,
        });
    }

    /// Presses and releases a key.
    pub fn key(&mut self, key: KeyEvent) {
        self.event(Event::Key(key.clone()));
        self.event(Event::Key(release(&key)));
    }

    /// The desktop notifications sent so far.
    pub fn notified(&self) -> Vec<DesktopNotification> {
        self.notifications.0.lock().unwrap().clone()
    }

    /// Hands `event` to the window, then answers clipboard reads and draws,
    /// as the event loop would.
    pub fn event(&mut self, event: Event) {
        let connection = self.host_window.as_mut().expect("open");
        let next = connection.event(event, &mut self.surface);
        self.record(next);
        self.answer_reads();
        self.draw();
    }

    fn answer_reads(&mut self) {
        for clipboard in std::mem::take(&mut self.surface.reads) {
            let text = self.surface.clipboards.get(&clipboard).cloned();
            self.event(Event::ClipboardText { clipboard, text });
        }
        // A paste takes the text, else the image, as the platform does.
        for _ in 0..std::mem::take(&mut self.surface.pastes) {
            let clipboard = Clipboard::Standard;
            let text = self.surface.clipboards.get(&clipboard).cloned();
            match (&text, &self.surface.image) {
                (None, Some(image)) => {
                    let image = image.clone();
                    self.event(Event::ClipboardImage { image });
                }
                _ => self.event(Event::ClipboardText { clipboard, text }),
            }
        }
    }

    fn record(&mut self, next: Next) {
        if next == Next::Close {
            self.next = Next::Close;
        }
    }

    /// Draws a frame if one was asked for, as the event loop would.
    pub fn draw(&mut self) {
        if std::mem::take(&mut self.surface.redraw) {
            let connection = self.host_window.as_mut().expect("open");
            let next = connection.event(Event::Redraw, &mut self.surface);
            self.record(next);
        }
    }

    /// Waits up to `wait` for the client core to wake the window, then
    /// handles what it sent and draws.
    pub fn pump(&mut self, wait: Duration) {
        if self.wakes.recv_timeout(wait).is_ok() {
            while self.wakes.try_recv().is_ok() {}
            let connection = self.host_window.as_mut().expect("open");
            let next = connection.woken(&mut self.surface);
            self.record(next);
            self.answer_reads();
            self.draw();
        }
    }

    /// Pumps for `time`.
    pub fn pump_for(&mut self, time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until {
            self.pump(Duration::from_millis(20));
        }
    }

    pub fn shown(&self) -> String {
        self.host_window().shown_text()
    }

    /// Pumps until `check` holds.
    pub fn wait_until(&mut self, what: &str, check: impl Fn(&Window) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !check(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; the window shows:\n{}",
                self.shown()
            );
            self.pump(Duration::from_millis(50));
        }
    }

    pub fn wait_for_text(&mut self, text: &str) {
        self.wait_until(&format!("{text:?}"), |w| w.shown().contains(text));
    }

    /// Waits for the shell's prompt (`$ `) on the last line.
    pub fn wait_for_prompt(&mut self) {
        self.wait_until("the prompt", |w| {
            w.shown().lines().rev().find(|line| !line.is_empty()) == Some("$")
        });
    }

    pub fn type_text(&mut self, text: &str) {
        for key in typing(text) {
            self.event(Event::Key(key));
        }
    }

    /// Runs a command in the Session and waits for `output`.
    pub fn run(&mut self, command: &str, output: &str) {
        self.type_text(&format!("{command}\r"));
        self.wait_for_text(output);
    }

    /// Clicks with the left button at `(x, y)` (physical pixels).
    pub fn click_at(&mut self, at: (f64, f64)) {
        self.click_after(at, Duration::from_millis(500));
    }

    /// Clicks twice in quick succession on a part of the title bar.
    pub fn double_click_title_bar(&mut self, hit: neno_render::ui::TitleBarHit) {
        let rect = self
            .host_window_mut()
            .layout()
            .title_bar
            .part(hit)
            .unwrap_or_else(|| panic!("no {hit:?} in the title bar"));
        self.click_at(centre(rect));
        self.click_after(centre(rect), Duration::from_millis(50));
    }

    /// Clicks at `(x, y)`, `after` the last click.
    fn click_after(&mut self, (x, y): (f64, f64), after: Duration) {
        use neno_render::ui::{PointerButton, PointerEvent};
        self.clock += after;
        let time = self.clock;
        let button = PointerButton::Left;
        for event in [
            PointerEvent::Moved { x, y },
            PointerEvent::Pressed { x, y, button, time },
            PointerEvent::Released { x, y, button },
        ] {
            self.event(Event::Pointer {
                event,
                mods: neno_vt::Mods::empty(),
                scroll: None,
            });
        }
    }

    /// Clicks the button `action` of the banner `id`.
    pub fn click_banner_action(&mut self, id: u64, action: &str) {
        use neno_render::ui::NoticeHit;
        let index = self
            .host_window()
            .ui()
            .banners()
            .iter()
            .position(|banner| banner.id == id)
            .expect("the banner");
        let layout = self.host_window_mut().layout();
        let banner = &layout.banners[index];
        let rect = banner.rect();
        let y = f64::from(rect.y) + f64::from(rect.height) / 2.0;
        let x = (rect.x..rect.x + rect.width)
            .map(f64::from)
            .find(|&x| matches!(banner.hit(x, y), Some(NoticeHit::Action(a)) if a == action))
            .expect("the banner's button");
        self.click_at((x, y));
    }

    /// Clicks the open dialog's button labelled `label`.
    pub fn click_dialog_button(&mut self, label: &str) {
        let index = self
            .host_window()
            .ui()
            .dialog()
            .expect("a dialog")
            .buttons()
            .iter()
            .position(|button| button.label == label)
            .unwrap_or_else(|| panic!("no {label:?} button"));
        let layout = self.host_window_mut().layout();
        let rect = layout
            .overlay
            .as_ref()
            .and_then(|overlay| overlay.dialog())
            .and_then(|dialog| dialog.button(index))
            .expect("the button's place");
        self.click_at(centre(rect));
    }

    /// Clicks a part of the title bar.
    pub fn click_title_bar(&mut self, hit: neno_render::ui::TitleBarHit) {
        let rect = self
            .host_window_mut()
            .layout()
            .title_bar
            .part(hit)
            .unwrap_or_else(|| panic!("no {hit:?} in the title bar"));
        self.click_at(centre(rect));
    }

    /// The open menu's or palette's rows, as `title (detail)`, with
    /// `[off]` after rows that can't be picked.
    pub fn picker_rows(&self) -> Option<Vec<String>> {
        let picker = self.host_window().ui().picker()?;
        let rows = picker.items().iter().map(|item| {
            let mut row = match &item.detail {
                Some(detail) => format!("{} ({detail})", item.title),
                None => item.title.clone(),
            };
            if item.disabled {
                row.push_str(" [off]");
            }
            row
        });
        Some(rows.collect())
    }

    /// Clicks the open menu's `index`th item.
    pub fn click_picker_item(&mut self, index: usize) {
        use neno_render::ui::PickerRow;
        let layout = self.host_window_mut().layout();
        let rect = layout
            .overlay
            .as_ref()
            .and_then(|o| o.picker())
            .expect("a menu")
            .rows()
            .iter()
            .find(|(row, _)| *row == PickerRow::Item(index))
            .map(|(_, rect)| *rect)
            .expect("the item's row");
        self.click_at(centre(rect));
    }

    /// The text on `clipboard`, if any.
    pub fn clipboard(&self, clipboard: Clipboard) -> Option<&str> {
        self.surface.clipboards.get(&clipboard).map(String::as_str)
    }

    /// The pixel at (`x`, `y`) of what is on screen.
    pub fn pixel(&self, x: u32, y: u32) -> u32 {
        self.surface.screen[(y * self.surface.size.0 + x) as usize]
    }

    /// Closes the window, and waits until its Sessions are detached.
    pub fn close(&mut self) {
        let closing: Closing = self.host_window.take().expect("open").close();
        let deadline = Instant::now() + TIMEOUT;
        while !closing.is_done() {
            assert!(
                Instant::now() < deadline,
                "the window never finished closing"
            );
            let _ = self.wakes.recv_timeout(Duration::from_millis(50));
        }
    }
}

/// The height of neno's own title bar at scale 1: the terminal is drawn
/// below it.
pub const TITLE_BAR: u32 = 38;

/// The cell metrics of a window at scale 1 with the default font: the cell
/// size and the padding around the grid.
pub fn metrics() -> (CellSize, u32) {
    let renderer = TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
    (renderer.cell_size(), renderer.padding())
}

/// The middle of `rect`.
pub fn centre(rect: neno_render::Rect) -> (f64, f64) {
    (
        f64::from(rect.x) + f64::from(rect.width) / 2.0,
        f64::from(rect.y) + f64::from(rect.height) / 2.0,
    )
}
