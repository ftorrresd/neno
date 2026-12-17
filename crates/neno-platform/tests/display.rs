//! Display smoke test (spec, Seam 3): a window opens on the display in the
//! environment (Wayland if `WAYLAND_DISPLAY` is set, else X11), a frame
//! drawn by neno-render is presented (and read back on X11), and nothing
//! is redrawn while idle.
//!
//! Skipped unless `NENO_DISPLAY_TESTS=1`. Under Xvfb:
//! `Xvfb :93 -nolisten tcp & DISPLAY=:93 WAYLAND_DISPLAY= NENO_DISPLAY_TESTS=1 cargo test -p neno-platform --test display`

use std::time::{Duration, Instant};

use neno_platform::{App, Event, Platform, WindowId, WindowOptions};
use neno_render::{FontSettings, Fonts, TerminalRenderer, UiState};
use neno_vt::{RenderState, Terminal};

fn main() {
    if std::env::var_os("NENO_DISPLAY_TESTS").is_none_or(|v| v != "1") {
        println!("display: skipped (set NENO_DISPLAY_TESTS=1 to run)");
        return;
    }
    let mut smoke = Smoke {
        start: Instant::now(),
        window: None,
        renderer: None,
        terminal: Terminal::new(40, 5).unwrap(),
        state: RenderState::new().unwrap(),
        first_frame: None,
        redraws_after_first: 0,
        read_back: None,
        failure: None,
    };
    smoke
        .terminal
        .write(b"neno display smoke test \xe2\x94\x80\xe2\x94\x80 \xee\x82\xb0");
    let result = neno_platform::run(Recorder(Some(smoke)));
    if let Err(e) = result {
        panic!("display: {e}");
    }
}

struct Recorder(Option<Smoke>);

struct Smoke {
    start: Instant,
    window: Option<WindowId>,
    renderer: Option<TerminalRenderer>,
    terminal: Terminal,
    state: RenderState,
    first_frame: Option<Duration>,
    redraws_after_first: u32,
    read_back: Option<bool>,
    failure: Option<String>,
}

impl App for Recorder {
    fn started(&mut self, platform: &mut Platform<'_>) {
        let smoke = self.0.as_mut().unwrap();
        let options = WindowOptions {
            title: "neno display smoke test".to_owned(),
            width: 400.0,
            height: 160.0,
            ..WindowOptions::default()
        };
        let id = platform.open_window(&options).expect("open a window");
        smoke.window = Some(id);
        let window = platform.window(id).unwrap();
        smoke.renderer = Some(
            TerminalRenderer::new(
                Fonts::embedded(),
                &FontSettings::default(),
                window.scale_factor(),
            )
            .unwrap(),
        );
        window.request_redraw();
        // Give up if no frame is ever drawn.
        let waker = platform.waker();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(10));
            waker.wake();
        });
    }

    fn event(&mut self, platform: &mut Platform<'_>, id: WindowId, event: Event) {
        let smoke = self.0.as_mut().unwrap();
        if event != Event::Redraw {
            return;
        }
        if smoke.first_frame.is_some() {
            smoke.redraws_after_first += 1;
        }
        let window = platform.window(id).unwrap();
        let (width, height) = window.size();
        let renderer = smoke.renderer.as_mut().unwrap();
        smoke.state.update(&mut smoke.terminal).unwrap();
        let damage = renderer.render(&UiState::new(width, height), &mut smoke.state);
        window.present(renderer.frame(), &damage).expect("present");
        if smoke.first_frame.is_none() && !damage.is_empty() {
            smoke.first_frame = Some(smoke.start.elapsed());
            smoke.read_back = window
                .read_back()
                .map(|pixels| pixels == renderer.frame().pixels());
            if smoke.read_back == Some(false) {
                smoke.failure = Some("the pixels read back differ from the frame".to_owned());
            }
            // Watch for idle redraws for a while, then finish.
            let waker = platform.waker();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(500));
                waker.wake();
            });
        }
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        let smoke = self.0.take().unwrap();
        platform.exit();
        let wayland = platform.is_wayland();
        let Some(first) = smoke.first_frame else {
            panic!("display: no frame was drawn within 10 s");
        };
        println!(
            "display: {} first frame after {first:?}; read back: {}; redraws while idle: {}",
            if wayland { "Wayland" } else { "X11" },
            match smoke.read_back {
                Some(true) => "matches",
                Some(false) => "DIFFERS",
                None => "not supported",
            },
            smoke.redraws_after_first,
        );
        if let Some(failure) = smoke.failure {
            panic!("display: {failure}");
        }
        // The display server may ask once more (expose after map); a
        // window that keeps redrawing while idle fails.
        assert!(smoke.redraws_after_first <= 1, "redraws while idle");
    }
}
