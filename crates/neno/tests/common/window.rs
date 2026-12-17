//! A Host's window (its Connection) drawn into a headless surface instead
//! of a display (Seam 2), on a Host on this computer: `neno-server bridge`
//! started directly, without SSH.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use neno::app::{Connection, Connector, Core, Look, Next, Surface};
use neno_client_core::bridge::{BridgeOptions, ClientIdentity};
use neno_client_core::config::Host;
use neno_platform::Event;
use neno_render::{Damage, FontSettings, Fonts, Frame, TerminalRenderer};

use super::keys::typing;
use super::local::LocalHost;

pub const TIMEOUT: Duration = Duration::from_secs(20);

/// A window without a display: it keeps what would be on screen, updated
/// only through the damage of each frame presented.
pub struct Headless {
    pub size: (u32, u32),
    pub redraw: bool,
    pub screen: Vec<u32>,
    pub frames: u32,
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
        self.frames += 1;
        Ok(())
    }
}

/// A window on a Host on this computer.
pub struct Window {
    pub host: LocalHost,
    _core: Core,
    wakes: Receiver<()>,
    pub surface: Headless,
    connection: Connection,
    pub next: Next,
}

impl Window {
    pub fn open(width: u32, height: u32) -> Window {
        let host = LocalHost::new();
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
        let mut surface = Headless {
            size: (width, height),
            redraw: false,
            screen: Vec::new(),
            frames: 0,
        };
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
            connection,
            next: Next::Open,
        };
        window.draw();
        window
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn event(&mut self, event: Event) {
        let next = self.connection.event(event, &mut self.surface);
        self.record(next);
        self.draw();
    }

    fn record(&mut self, next: Next) {
        if next == Next::Close {
            self.next = Next::Close;
        }
    }

    /// Draws a frame if one was asked for, as the event loop would.
    pub fn draw(&mut self) {
        if std::mem::take(&mut self.surface.redraw) {
            let next = self.connection.event(Event::Redraw, &mut self.surface);
            self.record(next);
        }
    }

    /// Waits up to `wait` for the client core to wake the window, then
    /// handles what it sent and draws.
    pub fn pump(&mut self, wait: Duration) {
        if self.wakes.recv_timeout(wait).is_ok() {
            while self.wakes.try_recv().is_ok() {}
            let next = self.connection.woken(&mut self.surface);
            self.record(next);
            self.draw();
        }
    }

    pub fn shown(&self) -> String {
        self.connection.shown_text()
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

    /// Waits for the shell's prompt (`$ `; lines come without trailing
    /// spaces) on the last line.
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
}

/// The renderer a window at scale 1 with the default font draws with: its
/// cell size and padding place pointer events on cells.
pub fn renderer() -> TerminalRenderer {
    TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap()
}
