//! Developer example, not a product feature: a window running a shell on
//! this machine through a local PTY, to see the renderer and keyboard
//! input working without a Host.
//!
//! ```sh
//! cargo run --release -p neno-platform --example local-shell        # Wayland if available
//! WAYLAND_DISPLAY= cargo run --release -p neno-platform --example local-shell   # X11
//! ```
//!
//! Options (environment): `NENO_FONT_FAMILY`, `NENO_FONT_SIZE` (points),
//! `NENO_EXIT_AFTER_FIRST_FRAME=1` (print the time to the first frame and
//! quit), `NENO_DUMP_FRAME=<file.png>` (write the last frame there when the
//! shell exits, for scripted checks under Xvfb).
//!
//! Not here (they need the Session and its effects): terminal replies to
//! queries (DA, cursor position), clipboard, mouse, scrollback.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use neno_platform::{App, Event, Platform, Waker, WindowId, WindowOptions};
use neno_render::{FontSettings, Fonts, GridSize, TerminalRenderer, UiState};
use neno_vt::{DefaultColors, KeyEncoder, RenderState, Rgb, Terminal};
use rustix::fs::{Mode, OFlags};
use rustix::pty::OpenptFlags;
use rustix::termios::{InputModes, OptionalActions, Winsize};

fn main() {
    let start = Instant::now();
    let app = LocalShell::new(start);
    if let Err(e) = neno_platform::run(app) {
        eprintln!("local-shell: {e}");
        std::process::exit(1);
    }
}

/// The PTY's master side and the shell on its slave side.
struct Pty {
    master: File,
    shell: Child,
}

impl Pty {
    /// Opens a PTY of `size` and starts the user's shell on it, as a
    /// session leader with the PTY as its controlling terminal (via
    /// util-linux `setsid --ctty`, as `pre_exec` would need `unsafe`).
    fn spawn(size: Winsize) -> std::io::Result<(Pty, File)> {
        let master =
            rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
        rustix::pty::grantpt(&master)?;
        rustix::pty::unlockpt(&master)?;
        let name = rustix::pty::ptsname(&master, Vec::new())?;
        let slave: OwnedFd = rustix::fs::open(
            name.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        // A new PTY lacks IUTF8, which cooked-mode backspace needs.
        let mut termios = rustix::termios::tcgetattr(&slave)?;
        termios.input_modes |= InputModes::IUTF8;
        rustix::termios::tcsetattr(&slave, OptionalActions::Now, &termios)?;
        rustix::termios::tcsetwinsize(&master, size)?;

        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
        let child = Command::new("setsid")
            .args(["--ctty", &shell, "-l"])
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave))
            .spawn()?;
        let master = File::from(master);
        let reader = master.try_clone()?;
        Ok((
            Pty {
                master,
                shell: child,
            },
            reader,
        ))
    }

    fn resize(&self, size: Winsize) {
        let _ = rustix::termios::tcsetwinsize(&self.master, size);
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.shell.kill();
        let _ = self.shell.wait();
    }
}

/// Reads the PTY on its own thread and wakes the event loop for each
/// chunk; `None` when the shell is gone.
fn read_pty(mut reader: File, tx: Sender<Option<Vec<u8>>>, waker: Waker) {
    std::thread::spawn(move || {
        let mut buf = vec![0; 64 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => {
                    let _ = tx.send(None);
                    waker.wake();
                    return;
                }
                Ok(n) => {
                    if tx.send(Some(buf[..n].to_vec())).is_err() {
                        return;
                    }
                    waker.wake();
                }
            }
        }
    });
}

struct LocalShell {
    start: Instant,
    first_frame: bool,
    exit_after_first_frame: bool,
    font: FontSettings,
    window: Option<WindowId>,
    renderer: Option<TerminalRenderer>,
    terminal: Terminal,
    state: RenderState,
    encoder: KeyEncoder,
    grid: GridSize,
    pty: Option<Pty>,
    rx: Receiver<Option<Vec<u8>>>,
    tx: Sender<Option<Vec<u8>>>,
    focused: bool,
    keys: Vec<u8>,
}

impl LocalShell {
    fn new(start: Instant) -> LocalShell {
        let font = FontSettings {
            family: std::env::var("NENO_FONT_FAMILY").ok(),
            size: std::env::var("NENO_FONT_SIZE")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(12.0),
        };
        let mut terminal = Terminal::new(80, 24).expect("terminal");
        // Tokyo Night.
        terminal
            .set_default_colors(&DefaultColors {
                foreground: Rgb::new(0xc0, 0xca, 0xf5),
                background: Rgb::new(0x1a, 0x1b, 0x26),
                cursor: Some(Rgb::new(0xc0, 0xca, 0xf5)),
                palette: None,
            })
            .expect("colours");
        let (tx, rx) = channel();
        LocalShell {
            start,
            first_frame: true,
            exit_after_first_frame: std::env::var_os("NENO_EXIT_AFTER_FIRST_FRAME")
                .is_some_and(|v| v == "1"),
            font,
            window: None,
            renderer: None,
            terminal,
            state: RenderState::new().expect("render state"),
            encoder: KeyEncoder::new().expect("key encoder"),
            grid: GridSize { cols: 80, rows: 24 },
            pty: None,
            rx,
            tx,
            focused: true,
            keys: Vec::new(),
        }
    }

    fn winsize(&self) -> Winsize {
        let cell = self.renderer.as_ref().map(|r| r.cell_size());
        let (w, h) = cell.map_or((0, 0), |c| (c.width, c.height));
        Winsize {
            ws_row: self.grid.rows,
            ws_col: self.grid.cols,
            ws_xpixel: (u32::from(self.grid.cols) * w).min(u32::from(u16::MAX)) as u16,
            ws_ypixel: (u32::from(self.grid.rows) * h).min(u32::from(u16::MAX)) as u16,
        }
    }

    /// Fits the terminal and the PTY to a surface of `width × height`.
    fn fit(&mut self, width: u32, height: u32) {
        let Some(renderer) = &self.renderer else {
            return;
        };
        let grid = renderer.grid_size(width, height);
        let cell = renderer.cell_size();
        if grid != self.grid {
            self.grid = grid;
            let _ =
                self.terminal
                    .resize_with_cell_size(grid.cols, grid.rows, cell.width, cell.height);
            if let Some(pty) = &self.pty {
                pty.resize(self.winsize());
            }
        }
    }

    fn redraw(&mut self, platform: &mut Platform<'_>, id: WindowId) {
        let (Some(window), Some(renderer)) = (platform.window(id), self.renderer.as_mut()) else {
            return;
        };
        let (width, height) = window.size();
        if self.state.update(&mut self.terminal).is_err() {
            return;
        }
        let ui = UiState {
            width,
            height,
            focused: self.focused,
            cursor_blink_on: true,
        };
        let damage = renderer.render(&ui, &mut self.state);
        if let Err(e) = window.present(renderer.frame(), &damage) {
            eprintln!("local-shell: {e}");
        }
        if self.first_frame && !damage.is_empty() {
            self.first_frame = false;
            eprintln!(
                "local-shell: first frame {}x{} after {:?} ({}, scale {})",
                width,
                height,
                self.start.elapsed(),
                if platform.is_wayland() {
                    "Wayland"
                } else {
                    "X11"
                },
                renderer.scale(),
            );
            if self.exit_after_first_frame {
                platform.exit();
            }
        }
    }

    /// Draws the terminal as it is now and writes it to `NENO_DUMP_FRAME`.
    fn dump_frame(&mut self) {
        let (Some(path), Some(renderer)) =
            (std::env::var_os("NENO_DUMP_FRAME"), self.renderer.as_mut())
        else {
            return;
        };
        let frame = renderer.frame();
        let ui = UiState {
            width: frame.width(),
            height: frame.height(),
            focused: self.focused,
            cursor_blink_on: true,
        };
        if self.state.update(&mut self.terminal).is_ok() {
            renderer.render(&ui, &mut self.state);
        }
        match neno_render::golden::write_png(std::path::Path::new(&path), renderer.frame()) {
            Ok(()) => eprintln!("local-shell: wrote {}", path.to_string_lossy()),
            Err(e) => eprintln!("local-shell: {e}"),
        }
    }

    fn request_redraw(&self, platform: &mut Platform<'_>) {
        if let Some(window) = self.window.and_then(|id| platform.window(id)) {
            window.request_redraw();
        }
    }
}

impl App for LocalShell {
    fn started(&mut self, platform: &mut Platform<'_>) {
        let options = WindowOptions {
            title: "neno local shell (developer example)".to_owned(),
            width: 820.0,
            height: 520.0,
            app_id: "neno-local-shell".to_owned(),
            ..WindowOptions::default()
        };
        let id = match platform.open_window(&options) {
            Ok(id) => id,
            Err(e) => {
                eprintln!("local-shell: {e}");
                platform.exit();
                return;
            }
        };
        self.window = Some(id);
        let window = platform.window(id).expect("just opened");
        let scale = window.scale_factor();
        let (width, height) = window.size();
        window.enable_ime((0, 0, 1, 1));
        let renderer = match TerminalRenderer::new(Fonts::with_system_fonts(), &self.font, scale) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("local-shell: {e}; using the embedded font");
                TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), scale)
                    .expect("embedded font")
            }
        };
        self.renderer = Some(renderer);
        self.fit(width, height);
        if self.exit_after_first_frame {
            // Draw without a shell.
            self.terminal.write(b"neno local-shell: first frame");
        } else {
            match Pty::spawn(self.winsize()) {
                Ok((pty, reader)) => {
                    read_pty(reader, self.tx.clone(), platform.waker());
                    self.pty = Some(pty);
                }
                Err(e) => {
                    eprintln!("local-shell: can't start a shell: {e}");
                    platform.exit();
                    return;
                }
            }
        }
        self.request_redraw(platform);
    }

    fn event(&mut self, platform: &mut Platform<'_>, id: WindowId, event: Event) {
        match event {
            Event::Resized { width, height } => {
                self.fit(width, height);
                self.request_redraw(platform);
            }
            Event::ScaleChanged(scale) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_scale(scale);
                }
            }
            Event::Redraw => self.redraw(platform, id),
            Event::Key(key) => {
                self.encoder.sync(&self.terminal);
                self.keys.clear();
                if self.encoder.encode(&key, &mut self.keys).is_ok()
                    && !self.keys.is_empty()
                    && let Some(pty) = &mut self.pty
                {
                    let _ = pty.master.write_all(&self.keys);
                }
            }
            Event::ImeCommit(text) => {
                if let Some(pty) = &mut self.pty {
                    let _ = pty.master.write_all(text.as_bytes());
                }
            }
            Event::Focused(focused) => {
                // The cursor changes between solid and outline.
                self.focused = focused;
                self.request_redraw(platform);
            }
            Event::CloseRequested => {
                self.dump_frame();
                platform.exit();
            }
            _ => {}
        }
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        let mut changed = false;
        while let Ok(chunk) = self.rx.try_recv() {
            match chunk {
                Some(bytes) => {
                    self.terminal.write(&bytes);
                    changed = true;
                }
                None => {
                    self.dump_frame();
                    platform.exit();
                    return;
                }
            }
        }
        if changed {
            self.request_redraw(platform);
        }
    }
}
