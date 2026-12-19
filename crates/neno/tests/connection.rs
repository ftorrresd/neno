//! A Host's window (its Connection) drawn into a headless surface instead
//! of a display (Seam 2: frames from the window's state), showing a
//! Session on a Host on this computer: `neno-server bridge` started
//! directly, without SSH. The display test runs the same app on a real
//! display against a container Host over SSH.

mod common;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use common::keys::{ctrl, ctrl_shift, release, typing};
use common::local::LocalHost;
use neno::app::{AppConfig, Closing, Connector, Core, HostWindow, Look, Next, Surface};
use neno_client_core::bridge::{BridgeOptions, ClientIdentity, Launcher};
use neno_client_core::config::{CheckContext, Config, Host, LiveConfig, Reload};
use neno_platform::Event;
use neno_render::{Damage, FontSettings, Fonts, Frame, GridSize, TerminalRenderer};
use neno_vt::KeyEvent;

const TIMEOUT: Duration = Duration::from_secs(20);

/// A window without a display: it keeps what would be on screen, updated
/// only through the damage of each frame presented.
struct Headless {
    size: (u32, u32),
    title: String,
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
            title: String::new(),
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

    fn set_title(&mut self, title: &str) {
        self.title = title.to_owned();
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
    core: Core,
    wakes: Receiver<()>,
    surface: Headless,
    host_window: Option<HostWindow>,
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
        let connection = HostWindow::open(
            &core,
            Host::alias("lab"),
            Fonts::embedded(),
            look,
            &mut surface,
        );
        let mut window = Window {
            host,
            core,
            wakes,
            surface,
            host_window: Some(connection),
            next: Next::Open,
        };
        window.draw();
        window
    }

    fn host_window(&self) -> &HostWindow {
        self.host_window.as_ref().expect("open")
    }

    fn event(&mut self, event: Event) {
        let connection = self.host_window.as_mut().expect("open");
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

    /// Takes the commands and keys of the config file, and shows its
    /// problem, as the app does for each window after a reload.
    fn configure(&mut self, config: &AppConfig) {
        let connection = self.host_window.as_mut().expect("open");
        connection.configure(config, &mut self.surface);
        self.draw();
    }

    /// Runs a program in the Session that records the bytes of the next
    /// key it gets, sends `keys`, and returns those bytes in hex. `run`
    /// tells this run's output from earlier ones.
    fn record_key(&mut self, run: u32, keys: &[KeyEvent]) -> String {
        let ready = format!("ready-{}", 1000 + run);
        self.type_text(&format!(
            "stty raw -echo; echo ready-$((1000+{run})); \
             x=$(dd bs=64 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'); \
             stty sane; echo \"got{run}-$x-end\"\r"
        ));
        self.wait_until(&ready, |w| {
            w.shown().lines().any(|line| line.trim() == ready)
        });
        for key in keys {
            self.event(Event::Key(key.clone()));
        }
        let recorded = |w: &Window| {
            w.shown().lines().find_map(|line| {
                let hex = line.trim().strip_prefix(&format!("got{run}-"))?;
                let hex = hex.strip_suffix("-end")?;
                hex.chars()
                    .all(|c| c.is_ascii_hexdigit())
                    .then(|| hex.to_owned())
            })
        };
        self.wait_until("the recorded key", |w| recorded(w).is_some());
        let bytes = recorded(self).expect("recorded");
        self.wait_for_prompt();
        bytes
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

/// The height of neno's own title bar at scale 1.
const TITLE_BAR: u32 = 38;

/// What fits in a window of `width × height` pixels at scale 1 with the
/// default font, below the title bar: the renderer's own rule.
fn grid(width: u32, height: u32) -> GridSize {
    grid_in(&FontSettings::default(), width, height)
}

/// What fits below the title bar with the embedded font at `font`'s size.
fn grid_in(font: &FontSettings, width: u32, height: u32) -> GridSize {
    TerminalRenderer::new(Fonts::embedded(), font, 1.0)
        .unwrap()
        .grid_size(width, height - TITLE_BAR)
}

/// The Look of a window with this config file.
fn look_of(config: &str) -> Look {
    let config = Config::parse(config, &CheckContext::default())
        .expect("a valid config")
        .config;
    Look::from_config(&config, &neno_theme::ThemeCatalogue::bundled())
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
fn a_window_joining_a_connected_host_opens_its_tab_at_once() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();

    // Another Window on the same Connection, which has long been
    // connected: it hears no event saying so, and opens its Tab anyway.
    let mut surface = Headless::new(640, 400);
    let mut other = window.host_window().join(
        &window.core,
        Fonts::embedded(),
        &Look::default(),
        &mut surface,
    );
    let deadline = Instant::now() + TIMEOUT;
    while other
        .shown_text()
        .lines()
        .rev()
        .find(|line| !line.is_empty())
        != Some("$")
    {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the joining window's prompt; it shows:\n{}",
            other.shown_text()
        );
        let _ = window.wakes.recv_timeout(Duration::from_millis(50));
        other.woken(&mut surface);
        window.pump(Duration::ZERO);
    }
    assert_eq!(other.ui().title_bar().tabs().len(), 1);
    assert_eq!(window.host.sessions().len(), 2);

    // Closing it leaves the Connection to the Window that opened it.
    let closing = other.close();
    let deadline = Instant::now() + TIMEOUT;
    while !closing.is_done() {
        assert!(
            Instant::now() < deadline,
            "the joining window never detached"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    window.run("echo still here", "still here");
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
    // Tokyo Night's), in the padding and behind the text, below the title
    // bar.
    const LATTE_BACKGROUND: u32 = 0xeff1f5;
    let screen = &window.surface.screen;
    let terminal = &screen[(TITLE_BAR * 640) as usize..];
    assert_eq!(
        format!("{:06x}", terminal[0]),
        format!("{LATTE_BACKGROUND:06x}")
    );
    assert_eq!(screen[screen.len() - 1], LATTE_BACKGROUND);
    let text = terminal
        .iter()
        .filter(|&&pixel| pixel != LATTE_BACKGROUND)
        .count();
    assert!(text > 100, "the text is drawn: {text} pixels");
}

/// A config file in a folder of its own, watched like the app watches it.
struct ConfigFile {
    dir: tempfile::TempDir,
    config: AppConfig,
    changes: Receiver<()>,
}

impl ConfigFile {
    fn new(text: &str) -> ConfigFile {
        ConfigFile::with_themes(text, &[])
    }

    /// A config file, with `themes` (file name, contents) in the themes
    /// folder next to it.
    fn with_themes(text: &str, themes: &[(&str, &str)]) -> ConfigFile {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("neno/config.toml");
        std::fs::create_dir_all(path.with_file_name("themes")).unwrap();
        for (file, contents) in themes {
            std::fs::write(path.with_file_name("themes").join(file), contents).unwrap();
        }
        std::fs::write(&path, text).unwrap();
        let mut config = AppConfig::new(LiveConfig::load_with_ssh_config(&path, None));
        let (tx, changes) = channel();
        config
            .watch(Arc::new(move || {
                let _ = tx.send(());
            }))
            .expect("watch the config file");
        ConfigFile {
            dir,
            config,
            changes,
        }
    }

    /// Saves the file, and reloads it once the watcher says it changed.
    fn save(&mut self, text: &str) -> Reload {
        let path = self.dir.path().join("neno/config.toml");
        self.save_file(&path, text)
    }

    /// Saves a file of the themes folder, and reloads once the watcher
    /// says it changed.
    fn save_theme(&mut self, file: &str, text: &str) -> Reload {
        let path = self.dir.path().join("neno/themes").join(file);
        self.save_file(&path, text)
    }

    fn save_file(&mut self, path: &std::path::Path, text: &str) -> Reload {
        std::fs::write(path, text).unwrap();
        let deadline = Instant::now() + TIMEOUT;
        loop {
            assert!(Instant::now() < deadline, "the save was never noticed");
            if self.changes.recv_timeout(Duration::from_millis(50)).is_ok()
                && let Some(reload) = self.config.reload_if_changed()
                && reload != Reload::Unchanged
            {
                return reload;
            }
        }
    }
}

/// What the program in the Session gets for each key when no command has
/// it, in hex: the legacy encoding of a terminal in its default modes,
/// which sends Ctrl+Shift+letter as `CSI 99;6u` (fixterms).
const CTRL_P: &str = "10";
const CTRL_SHIFT_C: &str = "1b5b39393b3675";
const X: &str = "78";

#[test]
fn keys_bound_to_commands_never_reach_the_session_and_other_keys_do() {
    let config = ConfigFile::new("");
    let mut window = Window::open(640, 400);
    window.configure(&config.config);
    window.wait_for_prompt();

    // Ctrl+P is the previous command in bash and more: no command has it.
    assert_eq!(window.record_key(1, &[ctrl('p')]), CTRL_P);
    // Ctrl+Shift+C is clipboard.copy's: the program gets only the key
    // after it.
    let copy = ctrl_shift('c');
    let keys = [copy.clone(), release(&copy), typing("x")[0].clone()];
    assert_eq!(window.record_key(2, &keys), X);
}

#[test]
fn after_unbinding_a_command_its_key_reaches_the_session() {
    let mut config = ConfigFile::new("[keys]\n\"clipboard.copy\" = \"Ctrl+P\"\n");
    let mut window = Window::open(640, 400);
    window.configure(&config.config);
    window.wait_for_prompt();
    assert_eq!(
        window.record_key(1, &[ctrl('p'), typing("x")[0].clone()]),
        X
    );
    assert_eq!(window.record_key(2, &[ctrl_shift('c')]), CTRL_SHIFT_C);

    assert_eq!(
        config.save("[keys]\n\"clipboard.copy\" = []\n"),
        Reload::Applied
    );
    window.configure(&config.config);

    assert_eq!(window.record_key(3, &[ctrl('p')]), CTRL_P);
    assert_eq!(window.record_key(4, &[ctrl_shift('c')]), CTRL_SHIFT_C);
}

#[test]
fn a_bad_keys_table_keeps_the_last_good_bindings_and_the_window_shows_why() {
    let mut config = ConfigFile::new("[keys]\n\"clipboard.copy\" = []\n");
    let mut window = Window::open(640, 400);
    window.configure(&config.config);
    window.wait_for_prompt();
    let title = window.surface.title.clone();
    assert_eq!(title, "lab — neno");

    let saved = config.save("[keys]\n\"clipboard.copy\" = [\"Ctrl+Shift+C\"]\n\"tab.nwe\" = []\n");
    assert_eq!(saved, Reload::Rejected);
    window.configure(&config.config);

    let shown = window.host_window().config_problem().expect("a problem");
    assert!(shown.contains("line 3: keys.\"tab.nwe\""), "{shown}");
    assert!(
        window
            .surface
            .title
            .starts_with("lab — neno — config file error"),
        "{}",
        window.surface.title
    );
    // The last good table still frees Ctrl+Shift+C.
    assert_eq!(window.record_key(1, &[ctrl_shift('c')]), CTRL_SHIFT_C);

    assert_eq!(
        config.save("[keys]\n\"clipboard.copy\" = \"Ctrl+Shift+C\"\n"),
        Reload::Applied
    );
    window.configure(&config.config);
    assert_eq!(window.host_window().config_problem(), None);
    assert_eq!(window.surface.title, title);
    let copy = ctrl_shift('c');
    assert_eq!(window.record_key(2, &[copy, typing("x")[0].clone()]), X);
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
    let connection = window.host_window.as_mut().expect("open");
    connection.set_font(&font, &mut window.surface);
    window.draw();

    let big = grid_in(&font, 640, 400);
    assert_ne!(small, big);
    window.run("clear; stty size", &format!("{} {}", big.rows, big.cols));
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn a_saved_font_applies_to_an_open_window() {
    let mut config = ConfigFile::new("");
    let mut window = Window::open(640, 400);
    window.configure(&config.config);
    window.wait_for_prompt();
    let small = grid(640, 400);
    window.run("stty size", &format!("{} {}", small.rows, small.cols));

    assert_eq!(config.save("[font]\nsize = 18\n"), Reload::Applied);
    window.configure(&config.config);

    let big = grid_in(&look_of("[font]\nsize = 18\n").font, 640, 400);
    assert_ne!(small, big);
    window.run("clear; stty size", &format!("{} {}", big.rows, big.cols));
}

/// A bundled Theme.
fn theme(name: &str) -> &'static neno_theme::Theme {
    neno_theme::bundled_theme(name).unwrap_or_else(|| panic!("{name} is bundled"))
}

/// A colour as the frame holds it: `0x00RRGGBB`.
fn packed(colour: neno_theme::Rgb) -> u32 {
    u32::from(colour.r) << 16 | u32::from(colour.g) << 8 | u32::from(colour.b)
}

impl Window {
    /// The pixels below the title bar: the terminal's.
    fn terminal_pixels(&self) -> &[u32] {
        let width = self.surface.size.0 as usize;
        &self.surface.screen[TITLE_BAR as usize * width..]
    }

    /// The terminal's top-left pixel (padding, so its background), below
    /// the title bar and any banner.
    fn corner(&mut self) -> u32 {
        let area = self.host_window.as_mut().expect("open").layout().terminal;
        self.surface.screen[(area.y * self.surface.size.0 + area.x) as usize]
    }

    /// How many of the terminal's pixels are exactly `colour`.
    fn pixels_of(&self, colour: u32) -> usize {
        self.terminal_pixels()
            .iter()
            .filter(|&&pixel| pixel == colour)
            .count()
    }

    /// Writes `bytes` to a file in the Host's home, prints it in the
    /// Session after clearing the screen, and waits for the prompt.
    fn show(&mut self, file: &str, bytes: &[u8]) {
        std::fs::write(self.host.home.join(file), bytes).unwrap();
        self.run(
            &format!("clear; cat {file}; echo shown-$((40+2))"),
            "shown-42",
        );
        self.wait_for_prompt();
        // Let the last output arrive and be drawn.
        self.pump(Duration::from_millis(300));
    }

    /// The Session's ID; the Host has only this one.
    fn session_id(&self) -> String {
        let sessions = self.host.sessions();
        assert_eq!(sessions.len(), 1, "{sessions:?}");
        assert_eq!(sessions[0]["attachers"], 1, "{sessions:?}");
        sessions[0]["session_id"].as_str().unwrap().to_owned()
    }
}

#[test]
fn the_theme_and_bold_brightening_come_from_the_config_file() {
    let look = look_of("theme = \"catppuccin latte\"\nbold-is-bright = true\n");
    assert_eq!(look.theme.name(), "Catppuccin Latte");
    assert!(look.bold_is_bright);

    let default = look_of("");
    assert_eq!(default.theme.name(), "Tokyo Night");
    assert!(!default.bold_is_bright);
}

#[test]
fn a_saved_theme_repaints_the_window_scrollback_included_without_reconnecting() {
    let (tokyo, latte) = (theme("Tokyo Night"), theme("Catppuccin Latte"));
    let mut config = ConfigFile::new("");
    let mut window = Window::open(640, 400);
    window.configure(&config.config);
    window.wait_for_prompt();
    // A line on colour 1 (red), then enough lines to scroll it off.
    let mut bytes = b"\x1b[41mscrolled off\x1b[0m\r\n".to_vec();
    for n in 0..grid(640, 400).rows {
        bytes.extend(format!("line {n}\r\n").bytes());
    }
    window.show("scroll", &bytes);
    assert_eq!(window.corner(), packed(tokyo.background()));
    assert_eq!(
        window.pixels_of(packed(tokyo.palette()[1])),
        0,
        "scrolled off"
    );
    let session = window.session_id();

    assert_eq!(
        config.save("theme = \"Catppuccin Latte\"\n"),
        Reload::Applied
    );
    window.configure(&config.config);

    // The whole window, at once.
    assert_eq!(window.corner(), packed(latte.background()));
    assert_eq!(window.pixels_of(packed(tokyo.background())), 0);
    assert!(window.pixels_of(packed(latte.foreground())) > 100);
    // A taller window brings the scrolled-off line back: in Latte's red.
    window.surface.size = (640, 800);
    window.event(Event::Resized {
        width: 640,
        height: 800,
    });
    window.wait_until("the scrolled-off line", |w| {
        w.pixels_of(packed(latte.palette()[1])) > 0
    });
    assert_eq!(window.pixels_of(packed(tokyo.palette()[1])), 0);
    // The same Session, never reattached.
    assert_eq!(window.session_id(), session);
    window.run("echo still-$((2+3))", "still-5");
    assert_eq!(window.surface.damage_misses, 0);
}

/// Saving a Theme repaints every Tab, not only the one shown: a Tab in the
/// background, scrollback included, is in the new Theme when it is shown.
#[test]
fn a_saved_theme_repaints_a_background_tab_scrollback_included() {
    let (tokyo, latte) = (theme("Tokyo Night"), theme("Catppuccin Latte"));
    let mut config = ConfigFile::new("");
    let mut window = Window::open(640, 400);
    window.configure(&config.config);
    window.wait_for_prompt();
    // The first Tab: a line on colour 1 (red), scrolled off.
    let mut bytes = b"\x1b[41mscrolled off\x1b[0m\r\n".to_vec();
    for n in 0..grid(640, 400).rows {
        bytes.extend(format!("line {n}\r\n").bytes());
    }
    window.show("scroll", &bytes);
    assert_eq!(window.pixels_of(packed(tokyo.palette()[1])), 0);

    // A second Tab, shown: the first is in the background.
    let tab_count = |w: &Window| w.host_window().ui().title_bar().tabs().len();
    window.event(Event::Key(ctrl_shift('t')));
    window.wait_until("a second Tab", |w| tab_count(w) == 2);
    window.wait_for_prompt();
    window.run("echo second-$((1+1))", "second-2");
    assert_eq!(window.corner(), packed(tokyo.background()));

    assert_eq!(
        config.save("theme = \"Catppuccin Latte\"\n"),
        Reload::Applied
    );
    window.configure(&config.config);
    assert_eq!(window.corner(), packed(latte.background()));

    // Back to the first Tab: in Latte at once.
    let mut previous = common::keys::press(neno_vt::Key::PageUp, "", None);
    previous.mods = neno_vt::Mods::CTRL;
    window.event(Event::Key(previous));
    window.wait_until("the first Tab", |w| {
        w.shown().contains("shown-42") && !w.shown().contains("second-2")
    });
    assert_eq!(window.corner(), packed(latte.background()));
    assert_eq!(window.pixels_of(packed(tokyo.background())), 0);
    assert!(window.pixels_of(packed(latte.foreground())) > 100);
    // Its scrolled-off line comes back in Latte's red.
    window.surface.size = (640, 800);
    window.event(Event::Resized {
        width: 640,
        height: 800,
    });
    window.wait_until("the scrolled-off line", |w| {
        w.pixels_of(packed(latte.palette()[1])) > 0
    });
    assert_eq!(window.pixels_of(packed(tokyo.palette()[1])), 0);
    assert_eq!(window.surface.damage_misses, 0);
}

#[test]
fn colours_a_program_set_survive_a_theme_switch() {
    let latte = theme("Catppuccin Latte");
    const PROGRAM_BACKGROUND: u32 = 0x123456;
    const PROGRAM_RED: u32 = 0x00ff00;
    let mut config = ConfigFile::new("");
    let mut window = Window::open(640, 400);
    window.configure(&config.config);
    window.wait_for_prompt();
    // OSC 11 sets the background, OSC 4 colour 1; then a line on colour 1.
    window.show(
        "colours",
        b"\x1b]11;#123456\x07\x1b]4;1;#00ff00\x07\x1b[41mred\x1b[0m\r\n",
    );
    assert_eq!(window.corner(), PROGRAM_BACKGROUND);
    assert!(window.pixels_of(PROGRAM_RED) > 0);

    assert_eq!(
        config.save("theme = \"Catppuccin Latte\"\n"),
        Reload::Applied
    );
    window.configure(&config.config);

    assert_eq!(window.corner(), PROGRAM_BACKGROUND);
    assert!(window.pixels_of(PROGRAM_RED) > 0);
    assert_eq!(window.pixels_of(packed(latte.palette()[1])), 0);
    assert_eq!(window.pixels_of(packed(latte.background())), 0);
    // What the program left alone takes the Theme: the text colour.
    let text = window.pixels_of(packed(latte.foreground()));
    assert!(text > 40, "{text} pixels of text");
}

#[test]
fn a_missing_theme_draws_the_default_one_and_the_window_shows_why() {
    let dracula = theme("Dracula");
    let default = theme("Tokyo Night");
    let mut config = ConfigFile::new("theme = \"Dracula\"\n");
    let mut window = Window::open(640, 400);
    window.configure(&config.config);
    window.wait_for_prompt();
    assert_eq!(window.corner(), packed(dracula.background()));

    assert_eq!(config.save("theme = \"Draculla\"\n"), Reload::Applied);
    window.configure(&config.config);

    assert_eq!(window.corner(), packed(default.background()));
    assert_eq!(window.host_window().config_problem(), None);
    // A banner above the terminal says why.
    let banners = window.host_window().ui().banners();
    assert_eq!(banners.len(), 1);
    assert!(
        banners[0]
            .text
            .contains("line 1: warning: theme: there is no Theme named \"Draculla\""),
        "{}",
        banners[0].text
    );

    assert_eq!(config.save("theme = \"Dracula\"\n"), Reload::Applied);
    window.configure(&config.config);
    assert_eq!(window.corner(), packed(dracula.background()));
    assert!(window.host_window().ui().banners().is_empty());
}

/// What the golden images show: the 16 colours as text, bold text in
/// colours 0–7, the 16 colours as backgrounds, and styles over the
/// Theme's default colours. The prompt and the cursor follow.
fn colour_chart() -> Vec<u8> {
    let mut bytes = b"normal ".to_vec();
    for i in 0..8 {
        bytes.extend(format!("\x1b[3{i}m {i}").bytes());
    }
    bytes.extend(b"\x1b[0m\r\nbright ");
    for i in 0..8 {
        bytes.extend(format!("\x1b[9{i}m {}", i + 8).bytes());
    }
    bytes.extend(b"\x1b[0m\r\nbold   ");
    for i in 0..8 {
        bytes.extend(format!("\x1b[1;3{i}m {i}").bytes());
    }
    bytes.extend(b"\x1b[0m \x1b[1mbold\x1b[0m\r\nback   ");
    for i in 0..8 {
        bytes.extend(format!("\x1b[4{i}m  ").bytes());
    }
    for i in 0..8 {
        bytes.extend(format!("\x1b[10{i}m  ").bytes());
    }
    bytes.extend(
        b"\x1b[0m\r\nstyles \x1b[7minverse\x1b[0m \x1b[2mfaint\x1b[0m \
          \x1b[4munderline\x1b[0m plain\r\n",
    );
    bytes
}

/// A window drawn with `config`, showing the colour chart.
fn chart_window(config: &str) -> Window {
    chart_window_with_themes(config, &[])
}

/// A window drawn with `config` and the Theme files `themes`, showing the
/// colour chart.
fn chart_window_with_themes(config: &str, themes: &[(&str, &str)]) -> Window {
    let config = ConfigFile::with_themes(config, themes);
    let mut window = Window::open(480, 200);
    window.configure(&config.config);
    window.wait_for_prompt();
    window.show("chart", &colour_chart());
    window
}

/// Compares the window's screen with `tests/golden/<name>.png` (`cargo
/// xtask golden --update` rewrites it).
fn check_golden(window: &Window, name: &str) {
    assert_eq!(window.surface.damage_misses, 0);
    let (width, height) = window.surface.size;
    let frame = Frame::from_pixels(width, height, window.surface.screen.clone());
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    if let Err(error) = neno_render::golden::check(&dir, name, &frame) {
        panic!("{error}");
    }
}

#[test]
fn tokyo_night_colours_the_terminal_golden() {
    let window = chart_window("");
    check_golden(&window, "theme_tokyo_night");
}

#[test]
fn catppuccin_latte_colours_the_terminal_golden() {
    let window = chart_window("theme = \"Catppuccin Latte\"\n");
    check_golden(&window, "theme_catppuccin_latte");
}

#[test]
fn bold_text_keeps_its_colour_by_default_golden() {
    // The default chart already has bold brightening off.
    let window = chart_window("bold-is-bright = false\n");
    check_golden(&window, "theme_tokyo_night");
}

#[test]
fn bold_is_bright_draws_bold_text_in_bright_colours_golden() {
    let window = chart_window("bold-is-bright = true\n");
    check_golden(&window, "bold_is_bright_on");
}

/// A deliberately low-contrast Theme (grey on grey) applied to a window:
/// the title bar and its Tab come out readable, their text adjusted to
/// 4.5:1.
#[test]
fn a_low_contrast_theme_gets_readable_chrome_golden() {
    let mut window = chart_window("");
    let murky = neno_theme::read_toml_theme(
        "Murky",
        "background = \"#6b6b6b\"\nforeground = \"#7a7a7a\"\n\
         selection-background = \"#707070\"\n[palette]\n3 = \"#757060\"\n4 = \"#666a75\"\n",
    )
    .unwrap()
    .theme;
    let look = Look {
        theme: murky,
        ..Look::default()
    };
    let connection = window.host_window.as_mut().expect("open");
    connection.set_look(&look, &mut window.surface);
    window.draw();
    check_golden(&window, "theme_low_contrast");
}

const PROD_RED: &str = "background = \"#300000\"\nforeground = \"#ffd0d0\"\n";

#[test]
fn a_saved_theme_file_applies_at_once() {
    let mut config =
        ConfigFile::with_themes("theme = \"Prod Red\"\n", &[("Prod Red.toml", PROD_RED)]);
    let mut window = Window::open(640, 400);
    window.configure(&config.config);
    window.wait_for_prompt();
    assert_eq!(window.corner(), 0x300000);

    let saved = config.save_theme(
        "Prod Red.toml",
        "background = \"#400010\"\nforeground = \"#ffd0d0\"\n",
    );
    assert_eq!(saved, Reload::Applied);
    window.configure(&config.config);

    assert_eq!(window.corner(), 0x400010);
    assert_eq!(window.host_window().theme_problem(), None);
}

#[test]
fn a_user_theme_replaces_the_bundled_one_of_the_same_name() {
    let config = ConfigFile::with_themes(
        "theme = \"dracula\"\n",
        &[("Dracula", "background = 300000\nforeground = ffd0d0\n")],
    );
    let mut window = Window::open(640, 400);
    window.configure(&config.config);
    window.wait_for_prompt();

    assert_eq!(window.corner(), 0x300000);
}

#[test]
fn a_broken_theme_file_keeps_the_last_good_colours_and_the_window_shows_why() {
    let mut config =
        ConfigFile::with_themes("theme = \"Prod Red\"\n", &[("Prod Red.toml", PROD_RED)]);
    let mut window = Window::open(640, 400);
    window.configure(&config.config);
    window.wait_for_prompt();
    let title = window.surface.title.clone();

    let saved = config.save_theme(
        "Prod Red.toml",
        "background = \"#400010\"\nforeground = \"pink\"\n",
    );
    assert_eq!(saved, Reload::Applied, "the config file itself is fine");
    window.configure(&config.config);

    assert_eq!(window.corner(), 0x300000, "the last good colours stay");
    let shown = window.host_window().theme_problem().expect("a problem");
    assert!(shown.contains("Prod Red.toml, line 2: "), "{shown}");
    assert!(
        window
            .surface
            .title
            .starts_with("lab — neno — Theme file error"),
        "{}",
        window.surface.title
    );
    let banners = window.host_window().ui().banners();
    assert_eq!(banners.len(), 1);
    assert!(
        banners[0]
            .text
            .starts_with("The Theme file isn't applied: "),
        "{}",
        banners[0].text
    );

    config.save_theme("Prod Red.toml", PROD_RED);
    window.configure(&config.config);
    assert_eq!(window.host_window().theme_problem(), None);
    assert_eq!(window.surface.title, title);
    assert!(window.host_window().ui().banners().is_empty());
}

/// A TOML Theme that states some chrome colours: those are drawn exactly,
/// the rest worked out.
#[test]
fn a_toml_theme_with_explicit_chrome_golden() {
    let window = chart_window_with_themes(
        "theme = \"Harbour\"\n",
        &[(
            "Harbour.toml",
            "background = \"#0b2230\"\nforeground = \"#d8e4ea\"\n\
             [palette]\n1 = \"#e06c75\"\n2 = \"#98c379\"\n4 = \"#61afef\"\n\
             [chrome]\ntitle-bar = \"#5a1e2a\"\ntitle-bar-text = \"#fff0d0\"\n\
             tab-strip = \"#5a1e2a\"\nactive-tab = \"#0b2230\"\n",
        )],
    );
    check_golden(&window, "theme_user_toml_chrome");
}

/// A Ghostty theme file as downloaded, with keys neno ignores.
#[test]
fn a_ghostty_theme_file_golden() {
    let window = chart_window_with_themes(
        "theme = \"Night Owl\"\n",
        &[(
            "Night Owl",
            "palette = 0=#011627\npalette = 1=#ef5350\npalette = 2=#22da6e\n\
             palette = 3=#addb67\npalette = 4=#82aaff\npalette = 5=#c792ea\n\
             palette = 6=#21c7a8\npalette = 7=#ffffff\npalette = 8=#575656\n\
             palette = 9=#ef5350\npalette = 10=#22da6e\npalette = 11=#ffeb95\n\
             palette = 12=#82aaff\npalette = 13=#c792ea\npalette = 14=#7fdbca\n\
             palette = 15=#ffffff\nbackground = #011627\nforeground = #bdbdbd\n\
             cursor-color = #7e57c2\ncursor-text = #ffffff\n\
             selection-background = #5f7e97\nselection-foreground = #dfe5ee\n\
             font-family = Iosevka\n",
        )],
    );
    check_golden(&window, "theme_ghostty_file");
}
