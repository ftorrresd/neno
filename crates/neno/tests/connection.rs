//! A Host's window (its Connection) drawn into a headless surface instead
//! of a display (Seam 2: frames from the window's state), showing a
//! Session on a Host on this computer: `neno-server bridge` started
//! directly, without SSH. The display test runs the same app on a real
//! display against a container Host over SSH.

mod common;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::keys::{ctrl, typing};
use common::local::LocalHost;
use neno::app::{Closing, Connection, Connector, Core, Look, Next, Surface};
use neno_client_core::bridge::{BridgeOptions, ClientIdentity, Launcher};
use neno_client_core::config::{CheckContext, Config, Host};
use neno_platform::Event;
use neno_render::{Damage, FontSettings, Fonts, Frame, GridSize, TerminalRenderer};

const TIMEOUT: Duration = Duration::from_secs(20);

/// A window without a display: it keeps what would be on screen, updated
/// only through the damage of each frame presented.
struct Headless {
    size: (u32, u32),
    redraw: bool,
    screen: Vec<u32>,
    /// Frames whose damage missed a changed pixel.
    damage_misses: u32,
    frames: u32,
}

impl Headless {
    fn new(width: u32, height: u32) -> Headless {
        Headless {
            size: (width, height),
            redraw: false,
            screen: Vec::new(),
            damage_misses: 0,
            frames: 0,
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
        if damage.is_empty() {
            return Ok(());
        }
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
}

/// A window on a Host on this computer.
struct Window {
    host: LocalHost,
    _core: Core,
    wakes: Receiver<()>,
    surface: Headless,
    connection: Option<Connection>,
    next: Next,
}

impl Window {
    fn open(width: u32, height: u32) -> Window {
        let host = LocalHost::new();
        let launcher = host.launcher();
        Window::open_with(host, launcher, &Look::default(), width, height)
    }

    fn open_with(
        host: LocalHost,
        launcher: Launcher,
        look: &Look,
        width: u32,
        height: u32,
    ) -> Window {
        let (tx, wakes) = channel();
        let connector = Connector::Local {
            launcher,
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
            look,
            &mut surface,
        );
        let mut window = Window {
            host,
            _core: core,
            wakes,
            surface,
            connection: Some(connection),
            next: Next::Open,
        };
        window.draw();
        window
    }

    fn connection(&self) -> &Connection {
        self.connection.as_ref().expect("open")
    }

    fn event(&mut self, event: Event) {
        let connection = self.connection.as_mut().expect("open");
        let next = connection.event(event, &mut self.surface);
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

    /// Pumps until `check` holds.
    fn wait_until(&mut self, what: &str, check: impl Fn(&Window) -> bool) {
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

    fn wait_for_text(&mut self, text: &str) {
        self.wait_until(&format!("{text:?}"), |w| w.shown().contains(text));
    }

    /// Waits for the shell's prompt (`$ `; lines come without trailing
    /// spaces) on the last line.
    fn wait_for_prompt(&mut self) {
        self.wait_until("the prompt", |w| {
            w.shown().lines().rev().find(|line| !line.is_empty()) == Some("$")
        });
    }

    fn type_text(&mut self, text: &str) {
        for key in typing(text) {
            self.event(Event::Key(key));
        }
    }

    /// Runs a command in the Session and waits for `output`.
    fn run(&mut self, command: &str, output: &str) {
        self.type_text(&format!("{command}\r"));
        self.wait_for_text(output);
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
}

/// What fits in a window of `width × height` pixels at scale 1 with the
/// default font: the renderer's own rule.
fn grid(width: u32, height: u32) -> GridSize {
    grid_in(&FontSettings::default(), width, height)
}

/// What fits with the embedded font at `font`'s size.
fn grid_in(font: &FontSettings, width: u32, height: u32) -> GridSize {
    TerminalRenderer::new(Fonts::embedded(), font, 1.0)
        .unwrap()
        .grid_size(width, height)
}

/// The Look of a window with this config file.
fn look_of(config: &str) -> Look {
    let config = Config::parse(config, &CheckContext::default())
        .expect("a valid config")
        .config;
    Look::from_config(&config)
}

#[test]
fn a_window_shows_a_new_session_on_its_host() {
    let mut window = Window::open(640, 400);
    assert!(
        window.shown().contains("Connecting to lab"),
        "{}",
        window.shown()
    );
    assert!(
        window.surface.frames >= 1,
        "the first frame is drawn at once"
    );

    window.wait_for_prompt();

    let sessions = window.host.sessions();
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(sessions[0]["state"], "running");
    assert_eq!(sessions[0]["attachers"], 1);
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn typing_reaches_the_session_and_its_output_is_drawn() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    let frames = window.surface.frames;

    window.run("echo neno-$((6*7))", "neno-42");

    assert!(window.surface.frames > frames, "the output was drawn");
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn control_keys_reach_the_session() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    window.run("sleep 30; echo slept", "sleep 30");

    window.event(Event::Key(ctrl('c')));
    window.run("echo after-$((1+1))", "after-2");

    assert!(!window.shown().contains("\nslept"), "{}", window.shown());
}

#[test]
fn the_session_takes_the_windows_size() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    let small = grid(640, 400);
    window.run("stty size", &format!("{} {}", small.rows, small.cols));

    window.surface.size = (900, 520);
    window.event(Event::Resized {
        width: 900,
        height: 520,
    });
    let large = grid(900, 520);
    assert_ne!(small, large);
    window.run(
        "clear; stty size",
        &format!("{} {}", large.rows, large.cols),
    );
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn an_idle_window_draws_nothing() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    window.run("echo settled", "settled");
    // Let the last output arrive and be drawn.
    window.pump(Duration::from_millis(300));
    let frames = window.surface.frames;

    let idle = Instant::now() + Duration::from_millis(700);
    while Instant::now() < idle {
        window.pump(Duration::from_millis(50));
    }

    assert_eq!(window.surface.frames, frames, "frames drawn while idle");
    assert!(!window.surface.redraw, "a redraw was asked for while idle");
}

#[test]
fn closing_the_window_detaches_and_the_session_keeps_running() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();

    window.close();

    let sessions = window.host.sessions();
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(sessions[0]["state"], "running");
    assert_eq!(sessions[0]["attachers"], 0);
}

#[test]
fn the_window_closes_when_its_session_ends() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();

    window.type_text("exit\r");
    window.wait_until("the window to close", |w| w.next == Next::Close);

    window.close();
    assert_eq!(window.host.sessions(), Vec::<serde_json::Value>::new());
}

#[test]
fn a_host_that_cannot_be_reached_says_why() {
    let host = LocalHost::new();
    let launcher = Launcher::Local {
        program: "/nonexistent/neno-server".into(),
        env: host.env(),
    };
    let mut window = Window::open_with(host, launcher, &Look::default(), 640, 400);

    window.wait_for_text("Could not connect to lab");
    // Long lines wrap at the window's width.
    let unwrapped = window.shown().replace('\n', "");
    assert!(
        unwrapped.contains("cannot run /nonexistent/neno-server"),
        "{}",
        window.shown()
    );
    assert_eq!(window.next, Next::Open, "the window stays open to say why");
}

#[test]
fn the_session_is_drawn_in_the_windows_theme() {
    let latte = neno_theme::bundled_themes()
        .iter()
        .find(|bundled| bundled.theme().name() == "Catppuccin Latte")
        .expect("a bundled Theme")
        .theme()
        .clone();
    let look = Look {
        theme: latte,
        ..Look::default()
    };
    let host = LocalHost::new();
    let launcher = host.launcher();
    let mut window = Window::open_with(host, launcher, &look, 640, 400);
    window.wait_for_prompt();
    window.run("printf 'plain\\n'", "\nplain");
    window.pump(Duration::from_millis(200));

    // Catppuccin Latte's background (the Session's worker starts out in
    // Tokyo Night's), in the padding and behind the text.
    const LATTE_BACKGROUND: u32 = 0xeff1f5;
    let screen = &window.surface.screen;
    assert_eq!(
        format!("{:06x}", screen[0]),
        format!("{LATTE_BACKGROUND:06x}")
    );
    assert_eq!(screen[screen.len() - 1], LATTE_BACKGROUND);
    let text = screen
        .iter()
        .filter(|&&pixel| pixel != LATTE_BACKGROUND)
        .count();
    assert!(text > 100, "the text is drawn: {text} pixels");
}

#[test]
fn the_font_size_comes_from_the_config_file() {
    let look = look_of("[font]\nsize = 18\n");
    assert_eq!(
        look.font,
        FontSettings {
            family: None,
            size: 18.0
        }
    );
    assert_eq!(look_of("").font, FontSettings::default());

    let host = LocalHost::new();
    let launcher = host.launcher();
    let mut window = Window::open_with(host, launcher, &look, 640, 400);
    window.wait_for_prompt();

    let big = grid_in(&look.font, 640, 400);
    assert!(big.cols < grid(640, 400).cols, "{big:?}");
    window.run("stty size", &format!("{} {}", big.rows, big.cols));
}

#[test]
fn a_font_family_that_is_not_installed_falls_back_to_the_embedded_font_at_its_size() {
    let look = look_of("[font]\nfamily = \"No Such Font\"\nsize = 18\n");
    assert_eq!(look.font.family.as_deref(), Some("No Such Font"));

    let host = LocalHost::new();
    let launcher = host.launcher();
    let mut window = Window::open_with(host, launcher, &look, 640, 400);
    window.wait_for_prompt();

    let embedded = grid_in(
        &FontSettings {
            family: None,
            size: 18.0,
        },
        640,
        400,
    );
    window.run("stty size", &format!("{} {}", embedded.rows, embedded.cols));
}

#[test]
fn a_new_font_refits_the_window_and_its_session() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    let small = grid(640, 400);
    window.run("stty size", &format!("{} {}", small.rows, small.cols));

    let font = FontSettings {
        family: None,
        size: 18.0,
    };
    let connection = window.connection.as_mut().expect("open");
    connection.set_font(&font, &mut window.surface);
    window.draw();

    let big = grid_in(&font, 640, 400);
    assert_ne!(small, big);
    window.run("clear; stty size", &format!("{} {}", big.rows, big.cols));
    assert_eq!(window.surface.damage_misses, 0);
}
