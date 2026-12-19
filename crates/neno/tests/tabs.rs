//! A Host's window with its own title bar and many Tabs, on a
//! headless surface (Seam 2: what the window shows and does, from its
//! keys and pointer events), against a Host on this computer:
//! `neno-server bridge` started directly, without SSH.

mod common;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::keys::{ctrl_shift, press, release, typing};
use common::local::LocalHost;
use neno::app::{AppConfig, Closing, Connector, Core, HostWindow, Look, Next, Surface};
use neno_client_core::bridge::{BridgeOptions, ClientIdentity};
use neno_client_core::config::{Host, LiveConfig};
use neno_platform::Event;
use neno_render::ui::{
    BannerKind, CursorShape, NoticeHit, PickerRow, PointerButton, PointerEvent, ResizeDirection,
    TitleBarHit,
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
    /// Where the input method composes, while it is on.
    ime: Option<(u32, u32, u32, u32)>,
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
            ime: None,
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

    fn enable_ime(&mut self, cursor: (u32, u32, u32, u32)) {
        self.ime = Some(cursor);
    }

    fn set_ime_cursor(&mut self, cursor: (u32, u32, u32, u32)) {
        assert!(self.ime.is_some(), "the input method is on");
        self.ime = Some(cursor);
    }

    fn disable_ime(&mut self) {
        self.ime = None;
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
    host_window: Option<HostWindow>,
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
        let connection = HostWindow::open(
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
            host_window: Some(connection),
            next: Next::Open,
            clock: Duration::from_secs(1),
        };
        window.draw();
        window
    }

    fn host_window(&self) -> &HostWindow {
        self.host_window.as_ref().expect("open")
    }

    fn host_window_mut(&mut self) -> &mut HostWindow {
        self.host_window.as_mut().expect("open")
    }

    fn event(&mut self, event: Event) {
        let connection = self.host_window.as_mut().expect("open");
        let next = connection.event(event, &mut self.surface);
        self.record(next);
        self.draw();
    }

    fn configure(&mut self, config: &AppConfig) {
        let connection = self.host_window.as_mut().expect("open");
        connection.configure(config, &mut self.surface);
        self.draw();
    }

    fn pointer(&mut self, event: PointerEvent) {
        self.event(Event::Pointer {
            event,
            mods: Mods::empty(),
            scroll: None,
        });
    }

    fn record(&mut self, next: Next) {
        if next == Next::Close {
            self.next = Next::Close;
        }
    }

    /// Draws a frame if one was asked for, as the event loop would.
    fn draw(&mut self) {
        if std::mem::take(&mut self.surface.redraw) {
            let connection = self.host_window.as_mut().expect("open");
            let next = connection.event(Event::Redraw, &mut self.surface);
            self.record(next);
        }
    }

    /// Waits up to `wait` for the client core to wake the window, then
    /// handles what it sent and draws.
    fn pump(&mut self, wait: Duration) {
        if self.wakes.recv_timeout(wait).is_ok() {
            while self.wakes.try_recv().is_ok() {}
            let connection = self.host_window.as_mut().expect("open");
            let next = connection.woken(&mut self.surface);
            self.record(next);
            self.draw();
        }
    }

    fn shown(&self) -> String {
        self.host_window().shown_text()
    }

    /// The Tabs' labels, left to right.
    fn tabs(&self) -> Vec<String> {
        self.host_window()
            .ui()
            .title_bar()
            .tabs()
            .iter()
            .map(|tab| tab.title.clone())
            .collect()
    }

    /// The active Tab's place in the strip.
    fn active(&self) -> Option<usize> {
        let bar = self.host_window().ui().title_bar();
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
        self.host_window_mut()
            .layout()
            .title_bar
            .part(hit)
            .unwrap_or_else(|| panic!("no {hit:?} in the title bar"))
    }

    /// The `index`th Tab's id.
    fn tab_id(&self, index: usize) -> u64 {
        self.host_window().ui().title_bar().tabs()[index].id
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

    /// The open menu's rows, as `title (detail)`.
    fn menu(&self) -> Option<Vec<String>> {
        let picker = self.host_window().ui().picker()?;
        let rows = picker.items().iter().map(|item| match &item.detail {
            Some(detail) => format!("{} ({detail})", item.title),
            None => item.title.clone(),
        });
        Some(rows.collect())
    }

    /// Clicks the open menu's `index`th item.
    fn click_menu_item(&mut self, index: usize) {
        let layout = self.host_window_mut().layout();
        let picker = layout
            .overlay
            .as_ref()
            .and_then(|o| o.picker())
            .expect("a menu");
        let rect = picker
            .rows()
            .iter()
            .find(|(row, _)| *row == PickerRow::Item(index))
            .map(|(_, rect)| *rect)
            .expect("the item's row");
        self.click_at(centre(rect), PointerButton::Left);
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

/// Ctrl and a named key (Page Up, Page Down).
fn ctrl_key(key: Key) -> KeyEvent {
    let mut event = press(key, "", None);
    event.mods = Mods::CTRL;
    event
}

/// Opens a window and waits for its first Tab's prompt.
fn window_with_a_session() -> Window {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    window
}

/// Opens a new Tab with Ctrl+Shift+T and waits for its prompt.
fn new_tab(window: &mut Window) {
    let tabs = window.tabs().len();
    window.key(ctrl_shift('t'));
    window.wait_until("a new Tab", |w| w.tabs().len() == tabs + 1);
    assert_eq!(window.active(), Some(tabs), "the new Tab is shown");
    window.wait_for_prompt();
}

#[test]
fn ctrl_shift_t_opens_a_tab_on_a_new_session_and_shows_it() {
    let mut window = window_with_a_session();
    window.run("echo first-$((1+1))", "first-2");

    new_tab(&mut window);

    assert!(!window.shown().contains("first-2"), "{}", window.shown());
    window.run("echo second-$((2+1))", "second-3");
    let sessions = window.sessions();
    assert_eq!(sessions.len(), 2, "{sessions:?}");
    assert!(
        sessions
            .iter()
            .all(|(_, state, attachers)| state == "running" && *attachers == 1),
        "{sessions:?}"
    );
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn ctrl_page_up_and_page_down_switch_tabs_and_go_round() {
    let mut window = window_with_a_session();
    window.run("echo tab-$((0+1))", "tab-1");
    new_tab(&mut window);
    window.run("echo tab-$((1+1))", "tab-2");
    new_tab(&mut window);
    window.run("echo tab-$((2+1))", "tab-3");

    window.key(ctrl_key(Key::PageUp));
    assert_eq!(window.active(), Some(1));
    assert!(window.shown().contains("tab-2"), "{}", window.shown());

    window.key(ctrl_key(Key::PageUp));
    window.key(ctrl_key(Key::PageUp));
    assert_eq!(window.active(), Some(2), "from the first to the last");
    assert!(window.shown().contains("tab-3"), "{}", window.shown());

    window.key(ctrl_key(Key::PageDown));
    assert_eq!(window.active(), Some(0), "from the last to the first");
    assert!(window.shown().contains("tab-1"), "{}", window.shown());
    // Typing goes to the Tab shown.
    window.run("echo again-$((4+1))", "again-5");
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn ctrl_shift_w_detaches_a_tab_and_its_session_keeps_running() {
    let mut window = window_with_a_session();
    window.run("echo kept-$((3+4))", "kept-7");
    new_tab(&mut window);

    window.key(ctrl_key(Key::PageUp));
    window.key(ctrl_shift('w'));

    assert_eq!(window.tabs().len(), 1);
    assert_eq!(window.active(), Some(0));
    window.wait_for_prompt();
    assert!(!window.shown().contains("kept-7"), "{}", window.shown());
    window.wait_until("the Session to detach", |w| {
        let mut attachers: Vec<i64> = w.sessions().iter().map(|s| s.2).collect();
        attachers.sort();
        attachers == [0, 1]
    });

    // Closing the last Tab closes the window; its Session keeps running.
    window.key(ctrl_shift('w'));
    assert_eq!(window.next, Next::Close);
    window.close();
    let sessions = window.sessions();
    assert_eq!(sessions.len(), 2, "{sessions:?}");
    assert!(sessions.iter().all(|s| s.1 == "running" && s.2 == 0));
}

/// `neno-server session ARGS` on the window's Host, as another Client
/// (another computer) would do it.
fn on_host(window: &Window, args: &[&str]) -> String {
    let output = std::process::Command::new(common::local::server_bin())
        .arg("session")
        .args(args)
        .env_clear()
        .envs(window.host.env())
        .output()
        .expect("run neno-server");
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// The ID of the Host's only Session.
fn only_session_id(window: &Window) -> String {
    let sessions = window.host.sessions();
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    sessions[0]["session_id"].as_str().unwrap().to_owned()
}

#[test]
fn a_tab_shows_its_sessions_name_or_else_the_terminal_title() {
    let mut window = window_with_a_session();
    let session = only_session_id(&window);

    window.type_text("printf '\\033]2;%s\\007' build-$((40+2))\r");
    window.wait_until("the terminal title", |w| w.tabs() == ["build-42"]);

    on_host(&window, &["rename", &session, "deploy"]);
    window.wait_until("the Session's name", |w| w.tabs() == ["deploy"]);
    // A program's title doesn't hide the name.
    window.type_text("printf '\\033]2;%s\\007' later-$((1+1))\r");
    window.run("echo done-$((1+1))", "done-2");
    assert_eq!(window.tabs(), ["deploy"]);

    on_host(&window, &["rename", &session, ""]);
    window.wait_until("the terminal title again", |w| w.tabs() == ["later-2"]);
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn double_clicking_a_tab_renames_its_session_on_the_host() {
    let mut window = window_with_a_session();
    let tab = window.tab_id(0);

    window.double_click(TitleBarHit::Tab(tab));
    let dialog = window.host_window().ui().dialog().expect("a rename dialog");
    assert_eq!(dialog.field_text(0), Some(""));
    window.type_text("release notes");
    // Typing goes into the dialog, not the Session.
    assert!(!window.shown().contains("release"), "{}", window.shown());
    window.key(press(Key::Enter, "", None));

    assert!(
        window.host_window().ui().dialog().is_none(),
        "the dialog closed"
    );
    window.wait_until("the new name", |w| w.tabs() == ["release notes"]);
    assert_eq!(window.sessions()[0].0, "release notes");

    // The dialog starts from the name, and Escape leaves it as it was.
    window.double_click(TitleBarHit::Tab(tab));
    let dialog = window.host_window().ui().dialog().expect("a rename dialog");
    assert_eq!(dialog.field_text(0), Some("release notes"));
    window.type_text("x");
    window.key(press(Key::Escape, "", None));
    assert!(window.host_window().ui().dialog().is_none());
    window.pump(Duration::from_millis(200));
    assert_eq!(window.sessions()[0].0, "release notes");
    // The Session still gets typing.
    window.run("echo typed-$((2+3))", "typed-5");
}

/// Opens the new-tab menu and waits for the Host's Sessions in it.
fn open_menu(window: &mut Window) {
    window.click(TitleBarHit::NewTabMenu);
    assert_eq!(
        window.menu().unwrap(),
        [
            "Looking for detached sessions…",
            "New session (Ctrl+Shift+T)"
        ]
    );
    window.wait_until("the Host's Sessions", |w| {
        w.menu()
            .is_some_and(|rows| rows[0] != "Looking for detached sessions…")
    });
}

#[test]
fn the_new_tab_menu_offers_the_hosts_detached_and_interrupted_sessions() {
    let host = LocalHost::new();
    host.create_session("build");
    let logs = host.create_session("logs");
    host.interrupt(&logs);
    let mut window = Window::on(host, 640, 400);
    window.wait_for_prompt();

    open_menu(&mut window);
    // Oldest first, to the second: these two may share one.
    let mut rows = window.menu().unwrap();
    assert_eq!(rows.pop().unwrap(), "New session (Ctrl+Shift+T)");
    rows.sort();
    assert_eq!(rows, ["build (detached)", "logs (interrupted)"]);
    let build = window
        .menu()
        .unwrap()
        .iter()
        .position(|row| row == "build (detached)")
        .unwrap();
    // Typing doesn't reach the Session while the menu is open.
    window.type_text("q");
    assert!(window.menu().is_some());

    window.click_menu_item(build);
    assert!(window.menu().is_none(), "the menu closed");
    window.wait_until("a Tab on build", |w| w.tabs().len() == 2);
    assert_eq!(window.tabs()[1], "build");
    assert_eq!(window.active(), Some(1));
    window.wait_for_prompt();
    window.run("echo in-build-$((1+1))", "in-build-2");

    // An Interrupted Session is Recovered when it is chosen: Enter takes
    // the selected row, which starts at "New session".
    open_menu(&mut window);
    assert_eq!(
        window.menu().unwrap(),
        ["logs (interrupted)", "New session (Ctrl+Shift+T)"]
    );
    window.key(press(Key::ArrowUp, "", None));
    window.key(press(Key::Enter, "", None));
    window.wait_until("a Tab on logs", |w| w.tabs().len() == 3);
    assert_eq!(window.tabs()[2], "logs");
    window.wait_for_prompt();
    window.run("echo recovered-$((2+2))", "recovered-4");
    window.wait_until("logs to run again", |w| {
        w.sessions().iter().all(|s| s.1 == "running" && s.2 == 1)
    });

    // Escape closes the menu and leaves the Tabs as they were.
    window.click(TitleBarHit::NewTabMenu);
    window.key(press(Key::Escape, "", None));
    assert!(window.menu().is_none());
    window.pump(Duration::from_millis(200));
    assert_eq!(window.tabs().len(), 3);
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn a_tab_closes_when_its_session_ends() {
    let mut window = window_with_a_session();
    new_tab(&mut window);

    window.type_text("exit\r");

    window.wait_until("the Tab to close", |w| w.tabs().len() == 1);
    assert_eq!(window.active(), Some(0));
    assert_eq!(window.next, Next::Open);
    window.run("echo still-$((5+5))", "still-10");
    window.wait_until("the Session to end", |w| w.sessions().len() == 1);
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn the_title_bar_moves_resizes_maximises_and_closes_the_window() {
    let mut window = window_with_a_session();
    new_tab(&mut window);
    let drag = centre(window.part(TitleBarHit::DragArea));

    // Dragging the bar, or a Tab, moves the window (once the pointer has
    // gone a few pixels).
    window.pointer(PointerEvent::Moved {
        x: drag.0,
        y: drag.1,
    });
    window.press(drag, PointerButton::Left);
    window.pointer(PointerEvent::Moved {
        x: drag.0 + 2.0,
        y: drag.1,
    });
    assert_eq!(window.surface.ops, []);
    window.pointer(PointerEvent::Moved {
        x: drag.0 + 20.0,
        y: drag.1,
    });
    assert_eq!(window.surface.ops, [WindowOp::Move]);
    window.release((drag.0 + 20.0, drag.1), PointerButton::Left);
    let first = centre(window.part(TitleBarHit::Tab(window.tab_id(0))));
    window.press(first, PointerButton::Left);
    window.pointer(PointerEvent::Moved {
        x: first.0,
        y: first.1 + 10.0,
    });
    assert_eq!(window.surface.ops, [WindowOp::Move, WindowOp::Move]);
    assert_eq!(
        window.active(),
        Some(0),
        "a press shows the Tab, as in browsers"
    );
    window.release((first.0, first.1 + 10.0), PointerButton::Left);

    // A right click shows the desktop's window menu.
    window.surface.ops.clear();
    window.click_at(drag, PointerButton::Right);
    assert_eq!(window.surface.ops, [WindowOp::Menu(drag.0, drag.1)]);

    // A double click on the bar maximises; the button restores.
    window.surface.ops.clear();
    window.double_click(TitleBarHit::DragArea);
    assert_eq!(window.surface.ops, [WindowOp::Maximize(true)]);
    window.surface.maximized = true;
    window.event(Event::Resized {
        width: 640,
        height: 400,
    });
    assert!(window.host_window().ui().title_bar().maximized());
    window.click(TitleBarHit::Maximize);
    assert_eq!(window.surface.ops[1..], [WindowOp::Maximize(false)]);
    window.surface.maximized = false;
    window.event(Event::Resized {
        width: 640,
        height: 400,
    });
    assert!(!window.host_window().ui().title_bar().maximized());

    window.surface.ops.clear();
    window.click(TitleBarHit::Minimize);
    assert_eq!(window.surface.ops, [WindowOp::Minimize]);

    // The edges and corners resize it, and show it in the pointer.
    window.surface.ops.clear();
    window.pointer(PointerEvent::Moved { x: 2.0, y: 200.0 });
    assert_eq!(
        window.surface.cursor,
        Some(CursorShape::Resize(ResizeDirection::West))
    );
    window.press((2.0, 200.0), PointerButton::Left);
    window.release((2.0, 200.0), PointerButton::Left);
    window.press((639.0, 399.0), PointerButton::Left);
    window.release((639.0, 399.0), PointerButton::Left);
    assert_eq!(
        window.surface.ops,
        [
            WindowOp::Resize(ResizeDirection::West),
            WindowOp::Resize(ResizeDirection::SouthEast)
        ]
    );
    window.pointer(PointerEvent::Moved { x: 320.0, y: 200.0 });
    assert_eq!(window.surface.cursor, Some(CursorShape::Text));
    window.pointer(PointerEvent::Moved {
        x: drag.0,
        y: drag.1,
    });
    assert_eq!(window.surface.cursor, Some(CursorShape::Default));

    // Typing still reaches the Session.
    window.run("echo here-$((3+3))", "here-6");
    assert_eq!(window.next, Next::Open);
    window.click(TitleBarHit::Close);
    assert_eq!(window.next, Next::Close);
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn clicking_a_tab_shows_it_and_its_close_box_detaches_it() {
    let mut window = window_with_a_session();
    window.run("echo one-$((0+1))", "one-1");
    new_tab(&mut window);
    window.run("echo two-$((1+1))", "two-2");
    let (first, second) = (window.tab_id(0), window.tab_id(1));

    window.click(TitleBarHit::Tab(first));
    assert_eq!(window.active(), Some(0));
    assert!(window.shown().contains("one-1"), "{}", window.shown());

    window.click(TitleBarHit::NewTab);
    window.wait_until("a third Tab", |w| w.tabs().len() == 3);
    assert_eq!(window.active(), Some(2));
    window.wait_for_prompt();

    window.click(TitleBarHit::TabClose(second));
    assert_eq!(window.tabs().len(), 2);
    assert_eq!(window.active(), Some(1), "the Tab shown stays");
    window.wait_until("the Session to detach", |w| {
        let attachers: Vec<i64> = w.sessions().iter().map(|s| s.2).collect();
        attachers.iter().filter(|&&n| n == 0).count() == 1 && attachers.len() == 3
    });
    assert_eq!(window.surface.damage_misses, 0);
}

/// The window's configuration from a config file that says `text`.
fn config(dir: &tempfile::TempDir, text: &str) -> AppConfig {
    let path = dir.path().join("config.toml");
    std::fs::write(&path, text).unwrap();
    AppConfig::new(LiveConfig::load_with_ssh_config(&path, None))
}

/// Clicks the close box of the banner shown first.
fn dismiss_banner(window: &mut Window) {
    let layout = window.host_window_mut().layout();
    let banner = &layout.banners[0];
    let rect = banner.rect();
    let y = f64::from(rect.y) + f64::from(rect.height) / 2.0;
    let x = (rect.x..rect.x + rect.width)
        .rev()
        .map(f64::from)
        .find(|&x| banner.hit(x, y) == Some(NoticeHit::Dismiss))
        .expect("a close box");
    window.click_at((x, y), PointerButton::Left);
}

#[test]
fn a_config_file_that_is_not_applied_shows_a_banner_until_it_is_fixed() {
    let mut window = window_with_a_session();
    let dir = tempfile::tempdir().unwrap();
    let bad = config(&dir, "[keys]\n\"tab.nwe\" = []\n");
    assert!(bad.problem().is_some());

    window.configure(&bad);

    let banners = window.host_window().ui().banners();
    assert_eq!(banners.len(), 1);
    assert_eq!(banners[0].kind, BannerKind::Warning);
    let text = banners[0].text.clone();
    assert!(
        text.starts_with("The config file isn't applied: ") && text.contains("tab.nwe"),
        "{text}"
    );
    // The Session gets the space below the banner.
    let banner = window.host_window_mut().layout().banners[0].rect().height;
    let below = grid(640, 400 - TITLE_BAR - banner);
    window.run("stty size", &format!("{} {}", below.rows, below.cols));

    // Its close box hides it until the next problem.
    dismiss_banner(&mut window);
    assert!(window.host_window().ui().banners().is_empty());
    window.configure(&bad);
    assert!(window.host_window().ui().banners().is_empty());
    let full = grid(640, 400 - TITLE_BAR);
    window.run("clear; stty size", &format!("{} {}", full.rows, full.cols));

    let good = config(&dir, "[keys]\n\"tab.new\" = []\n");
    window.configure(&good);
    assert!(window.host_window().ui().banners().is_empty());
    let bad = config(&dir, "[font]\nsize = \"big\"\n");
    window.configure(&bad);
    assert_eq!(window.host_window().ui().banners().len(), 1);
    window.configure(&good);
    assert!(window.host_window().ui().banners().is_empty(), "fixed");
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn a_tab_that_cannot_attach_closes_and_a_banner_says_why() {
    let host = LocalHost::new();
    let gone = host.create_session("gone");
    let mut window = Window::on(host, 640, 400);
    window.wait_for_prompt();
    open_menu(&mut window);
    assert_eq!(window.menu().unwrap()[0], "gone (detached)");

    // Another Client ends it while the menu is open.
    on_host(&window, &["terminate", &gone]);
    window.wait_until("gone to end", |w| w.sessions().len() == 1);
    window.click_menu_item(0);

    window.wait_until("a banner", |w| !w.host_window().ui().banners().is_empty());
    let banner = window.host_window().ui().banners()[0].clone();
    assert_eq!(banner.kind, BannerKind::Warning);
    assert!(
        banner.text.starts_with("Could not attach gone on lab: "),
        "{}",
        banner.text
    );
    assert_eq!(window.tabs().len(), 1);
    assert_eq!(window.active(), Some(0));
    window.run("echo fine-$((4+4))", "fine-8");
    dismiss_banner(&mut window);
    assert!(window.host_window().ui().banners().is_empty());
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn the_input_method_composes_a_new_name_in_the_rename_dialog() {
    let mut window = window_with_a_session();
    let terminal_cursor = window.surface.ime.expect("the input method is on");
    assert!(terminal_cursor.1 >= TITLE_BAR, "{terminal_cursor:?}");
    let tab = window.tab_id(0);
    // Output while the dialog is open moves the terminal's cursor.
    window.type_text("(sleep 1; echo moved-$((1+1))) &\r");
    window.wait_for_prompt();

    window.double_click(TitleBarHit::Tab(tab));
    let field = window
        .host_window_mut()
        .layout()
        .overlay
        .and_then(|o| o.dialog().and_then(|d| d.field(0)))
        .expect("the name field");
    let at_field = (field.x, field.y, field.width, field.height);
    assert_eq!(window.surface.ime, Some(at_field));

    window.event(Event::ImePreedit {
        text: "にほ".to_owned(),
        cursor: Some((6, 6)),
    });
    // The input method stays at the field.
    window.wait_for_text("moved-2");
    assert_eq!(window.surface.ime, Some(at_field));
    window.event(Event::ImePreedit {
        text: String::new(),
        cursor: None,
    });
    window.event(Event::ImeCommit("日本".to_owned()));
    assert_eq!(
        window.host_window().ui().dialog().unwrap().field_text(0),
        Some("日本")
    );
    window.key(press(Key::Enter, "", None));
    window.wait_until("the new name", |w| w.tabs() == ["日本"]);
    // Back at the terminal's cursor.
    let back = window.surface.ime.expect("the input method is on");
    assert!(back.1 >= TITLE_BAR, "{back:?}");
    assert_eq!(window.sessions()[0].0, "日本");
}
