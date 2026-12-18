//! X11 expose test (spec, Seam 3): when a window on top of neno's goes
//! away on an X server without a compositor (Xvfb here; plain window
//! managers, VNC and X2Go desktops), the area it uncovers is repainted,
//! though nothing in the app changed. A private Xvfb (no TCP); this test
//! covers the app's window with a window of its own, then destroys it.
//!
//! The app presents a whole red frame once, then only empty damage, as an
//! app with nothing new to show does: the redraw the X server asked for
//! must still put the whole frame back.
//!
//! Skipped unless `NENO_DISPLAY_TESTS=1`, and when `Xvfb` isn't installed.
//! The test runs itself again as the app, on the private display:
//! `cargo test -p neno-platform --test x11_expose`.

use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neno_platform::{App, Event, Platform, WindowId, WindowOptions};
use neno_render::{Damage, Frame};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    ConnectionExt as _, CreateWindowAux, ImageFormat, MapState, Window, WindowClass,
};
use x11rb::rust_connection::{DefaultStream, RustConnection};

/// Set in the app's environment: run as the app.
const CHILD: &str = "NENO_X11_EXPOSE_APP";

/// What the app draws.
const RED: u32 = 0x00ff_0000;

/// The covering window's colour.
const BLUE: u32 = 0x0000_00ff;

fn main() {
    if std::env::var_os("NENO_DISPLAY_TESTS").is_none_or(|v| v != "1") {
        println!("x11_expose: skipped (set NENO_DISPLAY_TESTS=1 to run)");
        return;
    }
    if std::env::var_os(CHILD).is_some() {
        app();
        return;
    }
    let Some(xvfb) = find("Xvfb") else {
        println!("x11_expose: skipped (needs Xvfb)");
        return;
    };
    let (mut server, display) = start_xvfb(&xvfb);
    let status = Command::new(std::env::current_exe().unwrap())
        .env(CHILD, "1")
        .env("DISPLAY", &display)
        .env_remove("WAYLAND_DISPLAY")
        .status()
        .expect("run the app");
    let _ = server.kill();
    let _ = server.wait();
    assert!(status.success(), "x11_expose failed");
    println!("x11_expose: ok");
}

/// Starts Xvfb on a free display (as `x11_input` does).
fn start_xvfb(xvfb: &Path) -> (Child, String) {
    let first = 100 + (std::process::id() + 307) % 400;
    for number in first..first + 50 {
        let display = format!(":{number}");
        let mut server = Command::new(xvfb)
            .arg(&display)
            .args(["-nolisten", "tcp", "-noreset", "-screen", "0", "800x600x24"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start Xvfb");
        for _ in 0..50 {
            if server.try_wait().unwrap().is_some() {
                break;
            }
            if connect(&display).is_some() {
                return (server, display);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = server.kill();
        let _ = server.wait();
    }
    panic!("x11_expose: Xvfb didn't start");
}

fn connect(display: &str) -> Option<UnixStream> {
    let path = format!("/tmp/.X11-unix/X{}", display.trim_start_matches(':'));
    let addr = SocketAddr::from_abstract_name(&path).ok()?;
    UnixStream::connect_addr(&addr)
        .or_else(|_| UnixStream::connect(&path))
        .ok()
}

fn find(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|p| p.is_file())
}

#[derive(Default)]
struct Seen {
    /// The screen's pixel in the middle of the app's window: while covered
    /// and after it was uncovered.
    covered: Option<u32>,
    uncovered: Option<u32>,
    done: bool,
}

struct Expose {
    seen: Arc<Mutex<Seen>>,
    frame: Option<Frame>,
}

impl App for Expose {
    fn started(&mut self, platform: &mut Platform<'_>) {
        let options = WindowOptions {
            title: "neno x11 expose".to_owned(),
            width: 300.0,
            height: 200.0,
            ..WindowOptions::default()
        };
        let id = platform.open_window(&options).expect("open a window");
        platform.window(id).unwrap().request_redraw();
        let waker = platform.waker();
        let seen = self.seen.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(30));
            seen.lock().unwrap().done = true;
            waker.wake();
        });
    }

    fn event(&mut self, platform: &mut Platform<'_>, id: WindowId, event: Event) {
        if event != Event::Redraw {
            return;
        }
        let window = platform.window(id).unwrap();
        let (width, height) = window.size();
        if self.frame.is_none() {
            let frame =
                Frame::from_pixels(width, height, vec![RED; width as usize * height as usize]);
            window
                .present(&frame, &Damage::full(width, height))
                .expect("present");
            self.frame = Some(frame);
            let waker = platform.waker();
            let seen = self.seen.clone();
            std::thread::spawn(move || {
                script(&seen);
                seen.lock().unwrap().done = true;
                waker.wake();
            });
            return;
        }
        // Nothing changed since.
        let frame = self.frame.as_ref().unwrap();
        window.present(frame, &Damage::of([])).expect("present");
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        if self.seen.lock().unwrap().done {
            platform.exit();
        }
    }
}

fn app() {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let app = Expose {
        seen: seen.clone(),
        frame: None,
    };
    neno_platform::run(app).expect("run the event loop");
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.covered,
        Some(BLUE),
        "the covering window wasn't on screen"
    );
    assert_eq!(
        seen.uncovered,
        Some(RED),
        "the uncovered window wasn't repainted"
    );
}

/// Covers the app's window with a blue one, then destroys that.
fn script(seen: &Mutex<Seen>) {
    let display = std::env::var("DISPLAY").unwrap();
    let stream = connect(&display).expect("connect to Xvfb");
    let (stream, _) = DefaultStream::from_unix_stream(stream).unwrap();
    let conn = RustConnection::connect_to_stream(stream, 0).expect("an X connection");
    let screen = &conn.setup().roots[0];
    let root = screen.root;
    let window = our_window(&conn, root);
    let geometry = conn.get_geometry(window).unwrap().reply().unwrap();
    let origin = conn
        .translate_coordinates(window, root, 0, 0)
        .unwrap()
        .reply()
        .unwrap();
    let middle = (
        origin.dst_x + geometry.width as i16 / 2,
        origin.dst_y + geometry.height as i16 / 2,
    );
    std::thread::sleep(Duration::from_millis(300));

    let cover = conn.generate_id().unwrap();
    conn.create_window(
        screen.root_depth,
        cover,
        root,
        origin.dst_x,
        origin.dst_y,
        geometry.width,
        geometry.height,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new()
            .background_pixel(BLUE)
            .override_redirect(1),
    )
    .unwrap();
    conn.map_window(cover).unwrap();
    conn.flush().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let covered = pixel(&conn, root, middle);

    conn.destroy_window(cover).unwrap();
    conn.flush().unwrap();
    std::thread::sleep(Duration::from_millis(1000));
    let uncovered = pixel(&conn, root, middle);

    let mut seen = seen.lock().unwrap();
    seen.covered = Some(covered);
    seen.uncovered = Some(uncovered);
}

/// The screen's pixel at `(x, y)`, as `0x00RRGGBB`.
fn pixel(conn: &RustConnection, root: Window, (x, y): (i16, i16)) -> u32 {
    let image = conn
        .get_image(ImageFormat::Z_PIXMAP, root, x, y, 1, 1, !0)
        .unwrap()
        .reply()
        .unwrap();
    // 24-bit depth in 32 bits, least significant byte first: B, G, R, X.
    let d = &image.data;
    u32::from_le_bytes([d[0], d[1], d[2], 0])
}

/// The app's top-level window: the only one mapped (no window manager).
fn our_window(conn: &RustConnection, root: Window) -> Window {
    for _ in 0..50 {
        let tree = conn.query_tree(root).unwrap().reply().unwrap();
        let mapped = tree.children.iter().rev().find(|&&child| {
            conn.get_window_attributes(child)
                .unwrap()
                .reply()
                .is_ok_and(|a| a.map_state == MapState::VIEWABLE)
        });
        if let Some(&window) = mapped {
            return window;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("x11_expose: the window never showed");
}
