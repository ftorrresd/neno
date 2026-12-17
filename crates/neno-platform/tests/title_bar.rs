//! Display test (Seam 3) of what neno's own title bar asks of a window: it
//! opens without the desktop's decorations, is maximised (it fills more of
//! the screen and says it is maximised), and is restored.
//!
//! Skipped unless `NENO_DISPLAY_TESTS=1`. Run it once with
//! `WAYLAND_DISPLAY` set and once with `WAYLAND_DISPLAY=` (X11). Moving,
//! resizing from an edge and the window menu need a pointer button held
//! down by a person, so they are not tested here.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use neno_platform::{App, Event, Platform, WindowId, WindowOptions};
use neno_render::Frame;

fn main() {
    if std::env::var_os("NENO_DISPLAY_TESTS").is_none_or(|v| v != "1") {
        println!("title_bar: skipped (set NENO_DISPLAY_TESTS=1 to run)");
        return;
    }
    let done = Arc::new(AtomicBool::new(false));
    let test = TitleBar {
        window: None,
        step: Step::FirstFrame,
        normal: (0, 0),
        maximized: (0, 0),
        done: done.clone(),
    };
    neno_platform::run(test).expect("run");
    assert!(
        done.load(Ordering::Acquire),
        "title_bar: the window was never maximised and restored within 10 s"
    );
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    FirstFrame,
    Maximizing,
    Restoring,
}

struct TitleBar {
    window: Option<WindowId>,
    step: Step,
    normal: (u32, u32),
    maximized: (u32, u32),
    done: Arc<AtomicBool>,
}

impl App for TitleBar {
    fn started(&mut self, platform: &mut Platform<'_>) {
        let options = WindowOptions {
            title: "neno title bar test".to_owned(),
            width: 400.0,
            height: 200.0,
            decorations: false,
            ..WindowOptions::default()
        };
        let id = platform.open_window(&options).expect("open a window");
        self.window = Some(id);
        platform.window(id).unwrap().request_redraw();
        // Give up if the display never answers.
        let waker = platform.waker();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(10));
            waker.wake();
        });
    }

    fn event(&mut self, platform: &mut Platform<'_>, id: WindowId, event: Event) {
        let window = platform.window(id).unwrap();
        match event {
            Event::Redraw => {
                let (width, height) = window.size();
                let frame =
                    Frame::from_pixels(width, height, vec![0x1a1b26; (width * height) as usize]);
                let damage = neno_render::Damage::full(width, height);
                window.present(&frame, &damage).expect("present");
                if self.step == Step::FirstFrame {
                    self.normal = (width, height);
                    assert!(!window.is_maximized(), "it opens restored");
                    self.step = Step::Maximizing;
                    window.set_maximized(true);
                }
            }
            Event::Resized { width, height } => {
                // X11 may say it is maximised before the size changes.
                let bigger = width > self.normal.0 && height > self.normal.1;
                if self.step == Step::Maximizing && window.is_maximized() && bigger {
                    self.maximized = (width, height);
                    self.step = Step::Restoring;
                    window.set_maximized(false);
                } else if self.step == Step::Restoring && !window.is_maximized() {
                    println!(
                        "title_bar: {} {:?} → maximised {:?} → restored {:?}",
                        if platform.is_wayland() {
                            "Wayland"
                        } else {
                            "X11"
                        },
                        self.normal,
                        self.maximized,
                        (width, height)
                    );
                    self.done.store(true, Ordering::Release);
                    platform.exit();
                }
            }
            _ => {}
        }
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        if !self.done.load(Ordering::Acquire) {
            eprintln!("title_bar: still {:?} after 10 s", self.step);
        }
        platform.exit();
    }
}
