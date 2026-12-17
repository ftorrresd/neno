//! A Host's window with its own title bar and many Tabs (ticket 25), on a
//! headless surface (Seam 2: what the window shows and does, from its
//! keys and pointer events), against a Host on this computer:
//! `neno-server bridge` started directly, without SSH.

mod common;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::keys::{ctrl_shift, press, release, typing};
use common::local::LocalHost;
use neno::app::{AppConfig, Closing, Connection, Connector, Core, Look, Next, Surface};
use neno_client_core::bridge::{BridgeOptions, ClientIdentity};
use neno_client_core::config::{Host, LiveConfig, Reload};
use neno_platform::Event;
use neno_render::ui::{
    BannerKind, CursorShape, PointerButton, PointerEvent, ResizeDirection, TitleBarHit,
};
use neno_render::{Damage, FontSettings, Fonts, Frame, GridSize, Rect, TerminalRenderer};
use neno_vt::{Key, KeyEvent, Mods};

const TIMEOUT: Duration = Duration::from_secs(20);

/// The title bar's height at scale 1 (logical pixels).
const TITLE_BAR: u32 = 38;

/// What the window asked of the desktop's window, besides drawing.
#[derive(Clone, Debug, PartialEq)]
enum WindowOp {
    Move,
    Resize(ResizeDirection),
    Menu(f64, f64),
    Minimize,
    Maximize(bool),
}

/// A window without a display: it keeps what would be on screen, updated
/// only through the damage of each frame presented, and what the window
/// asked of the desktop.
struct Headless {
    size: (u32, u32),
    title: String,
    redraw: bool,
    screen: Vec<u32>,
    /// Frames whose damage missed a changed pixel.
    damage_misses: u32,
    frames: u32,
    ops: Vec<WindowOp>,
    maximized: bool,
    cursor: Option<CursorShape>,
}

impl Headless {
    fn new(width: u32, height: u32) -> Headless {
        Headless {
            size: (width, height),
            title: String::new(),
            redraw: false,
            screen: Vec::new(),
            damage_misses: 0,
            frames: 0,
            ops: Vec::new(),
            maximized: false,
            cursor: None,
        }
    }

    fn pixel(&self, x: u32, y: u32) -> u32 {
        self.screen[(y * self.size.0 + x) as usize]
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

    fn set_title(&mut self, title: &str) {
        self.title = title.to_owned();
    }

    fn present(&mut self, frame: &Frame, damage: &Damage) -> Result<(), String> {
        if damage.is_empty() {
            return Ok(());
        }
        assert_eq!(
            (frame.width(), frame.height()),
            self.size,
            "frames are the window's size"
        );
        let len = (frame.width() * frame.height()) as usize;
        if self.screen.len() != len || damage.is_full() {
            self.screen = frame.pixels().to_vec();
        } else {
            let width = frame.width() as usize;
            for rect in damage.rects() {
                for y in rect.y..rect.y + rect.height {
                    let start = y as usize * width + rect.x as usize;
                    let end = start + rect.width as usize;
                    self.screen[start..end].copy_from_slice(&frame.pixels()[start..end]);
                }
            }
        }
        if self.screen != frame.pixels() {
            self.damage_misses += 1;
        }
        self.frames += 1;
        Ok(())
    }

    fn drag_window(&mut self) {
        self.ops.push(WindowOp::Move);
    }

    fn drag_resize_window(&mut self, direction: ResizeDirection) {
        self.ops.push(WindowOp::Resize(direction));
    }

    fn show_window_menu(&mut self, x: f64, y: f64) {
        self.ops.push(WindowOp::Menu(x, y));
    }

    fn minimize(&mut self) {
        self.ops.push(WindowOp::Minimize);
    }

    fn set_maximized(&mut self, maximized: bool) {
        self.ops.push(WindowOp::Maximize(maximized));
    }

    fn is_maximized(&self) -> bool {
        self.maximized
    }

    fn set_cursor(&mut self, shape: CursorShape) {
        self.cursor = Some(shape);
    }
}

/// A window on a Host on this computer.
struct Window {
    host: LocalHost,
    _core: Core,
    wakes: Receiver<()>,
    surface: Headless,
    connection: Option<Connection>,
    next: Next,
    /// The pointer's clock, for double-clicks.
    clock: Duration,
}

impl Window {
    fn open(width: u32, height: u32) -> Window {
        Window::on(LocalHost::new(), width, height)
    }

    /// A window on `host`, which may have Sessions already.
    fn on(host: LocalHost, width: u32, height: u32) -> Window {
        let (tx, wakes) = channel();
        let connector = Connector::Local {
            launcher: host.launcher(),
            options: BridgeOptions {
                client: ClientIdentity::new("desk"),
                request_timeout: TIMEOUT,
                ..BridgeOptions::default()
            },
        };
        let core = Core::new(
            connector,
            Arc::new(move || {
                let _ = tx.send(());
            }),
        )
        .expect("start the client core");
        let mut surface = Headless::new(width, height);
        let connection = Connection::open(
            &core,
            Host::alias("lab"),
            Fonts::embedded(),
            &Look::default(),
            &mut surface,
        );
        let mut window = Window {
            host,
            _core: core,
            wakes,
            surface,
            connection: Some(connection),
            next: Next::Open,
            clock: Duration::from_secs(1),
        };
        window.draw();
        window
    }

    fn connection(&self) -> &Connection {
        self.connection.as_ref().expect("open")
    }

    fn connection_mut(&mut self) -> &mut Connection {
        self.connection.as_mut().expect("open")
    }

    fn event(&mut self, event: Event) {
        let connection = self.connection.as_mut().expect("open");
        let next = connection.event(event, &mut self.surface);
        self.record(next);
        self.draw();
    }

    fn pointer(&mut self, event: PointerEvent) {
        let connection = self.connection.as_mut().expect("open");
        let next = connection.pointer(event, &mut self.surface);
        self.record(next);
        self.draw();
    }

    fn record(&mut self, next: Next) {
        if next == Next::Close {
            self.next = Next::Close;
        }
    }

    /// Draws a frame if one was asked for, as the event loop would.
    fn draw(&mut self) {
        if std::mem::take(&mut self.surface.redraw) {
            let connection = self.connection.as_mut().expect("open");
            let next = connection.event(Event::Redraw, &mut self.surface);
            self.record(next);
        }
    }

    /// Waits up to `wait` for the client core to wake the window, then
    /// handles what it sent and draws.
    fn pump(&mut self, wait: Duration) {
        if self.wakes.recv_timeout(wait).is_ok() {
            while self.wakes.try_recv().is_ok() {}
            let connection = self.connection.as_mut().expect("open");
            let next = connection.woken(&mut self.surface);
            self.record(next);
            self.draw();
        }
    }

    fn shown(&self) -> String {
        self.connection().shown_text()
    }

    /// The Tabs' labels, left to right.
    fn tabs(&self) -> Vec<String> {
        self.connection()
            .ui()
            .title_bar()
            .tabs()
            .iter()
            .map(|tab| tab.title.clone())
            .collect()
    }

    /// The active Tab's place in the strip.
    fn active(&self) -> Option<usize> {
        let bar = self.connection().ui().title_bar();
        let active = bar.active()?;
        bar.tabs().iter().position(|tab| tab.id == active)
    }

    /// Pumps until `check` holds.
    fn wait_until(&mut self, what: &str, check: impl Fn(&Window) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !check(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; the window shows {:?}, Tabs {:?}:\n{}",
                self.surface.title,
                self.tabs(),
                self.shown()
            );
            self.pump(Duration::from_millis(50));
        }
    }

    fn wait_for_text(&mut self, text: &str) {
        self.wait_until(&format!("{text:?}"), |w| w.shown().contains(text));
    }

    /// Waits for the shell's prompt (`$ `; lines come without trailing
    /// spaces) on the last line of the active Tab.
    fn wait_for_prompt(&mut self) {
        self.wait_until("the prompt", |w| {
            w.shown().lines().rev().find(|line| !line.is_empty()) == Some("$")
        });
    }

    fn key(&mut self, key: KeyEvent) {
        self.event(Event::Key(key.clone()));
        self.event(Event::Key(release(&key)));
    }

    fn type_text(&mut self, text: &str) {
        for key in typing(text) {
            self.event(Event::Key(key));
        }
    }

    /// Runs a command in the active Tab's Session and waits for `output`.
    fn run(&mut self, command: &str, output: &str) {
        self.type_text(&format!("{command}\r"));
        self.wait_for_text(output);
    }

    /// Where a part of the title bar is.
    fn part(&mut self, hit: TitleBarHit) -> Rect {
        self.connection_mut()
            .layout()
            .title_bar
            .part(hit)
            .unwrap_or_else(|| panic!("no {hit:?} in the title bar"))
    }

    /// The `index`th Tab's id.
    fn tab_id(&self, index: usize) -> u64 {
        self.connection().ui().title_bar().tabs()[index].id
    }

    fn press(&mut self, (x, y): (f64, f64), button: PointerButton) {
        self.clock += Duration::from_millis(50);
        let time = self.clock;
        self.pointer(PointerEvent::Pressed { x, y, button, time });
    }

    fn release(&mut self, (x, y): (f64, f64), button: PointerButton) {
        self.pointer(PointerEvent::Released { x, y, button });
    }

    fn click_at(&mut self, at: (f64, f64), button: PointerButton) {
        self.pointer(PointerEvent::Moved { x: at.0, y: at.1 });
        self.press(at, button);
        self.release(at, button);
    }

    fn click(&mut self, hit: TitleBarHit) {
        let at = centre(self.part(hit));
        self.click_at(at, PointerButton::Left);
    }

    fn double_click(&mut self, hit: TitleBarHit) {
        let at = centre(self.part(hit));
        self.click_at(at, PointerButton::Left);
        self.click_at(at, PointerButton::Left);
    }

    /// Closes the window, and waits until its Sessions are detached.
    fn close(&mut self) {
        let closing: Closing = self.connection.take().expect("open").close();
        let deadline = Instant::now() + TIMEOUT;
        while !closing.is_done() {
            assert!(
                Instant::now() < deadline,
                "the window never finished closing"
            );
            let _ = self.wakes.recv_timeout(Duration::from_millis(50));
        }
    }

    /// The Host's Sessions, as `(name or "-", state, attachers)`, oldest
    /// first.
    fn sessions(&self) -> Vec<(String, String, i64)> {
        self.host
            .sessions()
            .iter()
            .map(|session| {
                (
                    session["name"].as_str().unwrap_or("-").to_owned(),
                    session["state"].as_str().unwrap_or("?").to_owned(),
                    session["attachers"].as_i64().unwrap_or(-1),
                )
            })
            .collect()
    }
}

fn centre(rect: Rect) -> (f64, f64) {
    (
        f64::from(rect.x) + f64::from(rect.width) / 2.0,
        f64::from(rect.y) + f64::from(rect.height) / 2.0,
    )
}

/// What fits in `width × height` pixels at scale 1 with the default font.
fn grid(width: u32, height: u32) -> GridSize {
    TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0)
        .unwrap()
        .grid_size(width, height)
}

fn rgb(colour: neno_theme::Rgb) -> u32 {
    u32::from(colour.r) << 16 | u32::from(colour.g) << 8 | u32::from(colour.b)
}

#[test]
fn the_window_draws_its_own_title_bar_with_a_tab_for_its_session() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    window.wait_until("a Tab", |w| w.tabs().len() == 1);
    assert_eq!(window.active(), Some(0));

    // The Session gets the space below the title bar.
    let below = grid(640, 400 - TITLE_BAR);
    window.run("stty size", &format!("{} {}", below.rows, below.cols));
    window.pump(Duration::from_millis(200));

    let theme = Look::default().theme;
    let chrome = theme.chrome();
    let bar = window.surface.pixel(320, 2);
    assert!(
        bar == rgb(chrome.title_bar) || bar == rgb(chrome.tab_strip),
        "the title bar is drawn at the top: {bar:06x}"
    );
    assert_eq!(
        window.surface.pixel(639, 399),
        rgb(theme.background()),
        "the terminal is drawn below it"
    );
    assert_eq!(window.surface.damage_misses, 0);
}
