//! Wayland smoke test (spec, Seam 3; ticket 42): a window on Weston gets
//! real keys from a German keyboard (another layout than `x11_input`'s),
//! with a dead key and a compose sequence; text goes to and comes from the
//! clipboard through other Wayland clients (wl-clipboard); a PNG image on
//! the clipboard comes back as [`Event::ClipboardImage`]; and files dragged
//! from another Wayland client arrive as [`Event::FilesDropped`].
//!
//! Weston's headless backend has no seat (no keyboard, pointer or
//! clipboard), so Weston runs on its X11 backend inside a private Xvfb,
//! which nothing shows either: XTEST types and moves the pointer on Xvfb,
//! Weston turns that into Wayland input. Weston only speaks text-input v1
//! and winit v3, so input methods on Wayland are left to the release
//! checklist (`docs/release-checklist.md`).
//!
//! Skipped unless `NENO_DISPLAY_TESTS=1`, and when `Xvfb`, `setxkbmap`,
//! `weston`, `wl-copy` or `wl-paste` isn't installed. `cargo xtask ci
//! display` runs it in a container that has them all. The test runs
//! itself again as the app, and as the drag source, on the private Weston:
//! `cargo test -p neno-platform --test wayland_smoke`.

use std::io::{BufRead, BufReader, Write as _};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neno_platform::{App, Clipboard, Event, Platform, Waker, WindowId, WindowOptions};
use neno_render::{Damage, Frame};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{ConnectionExt as _, InputFocus, MapState, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::{DefaultStream, RustConnection};

/// Set in the app's environment: run as the app. Its value is the Xvfb
/// display that XTEST types on.
const CHILD: &str = "NENO_WAYLAND_SMOKE_APP";
/// Set in the drag source's environment.
const SOURCE: &str = "NENO_WAYLAND_SMOKE_SOURCE";

/// Weston's output, in pixels.
const OUTPUT: (i16, i16) = (800, 600);

// X keycodes (evdev codes + 8), German layout.
const Z: u8 = 29; // the key US layouts call Y
const O_UMLAUT: u8 = 47; // US ;
const DEAD_ACUTE: u8 = 21; // US =
const E: u8 = 26;
const O: u8 = 32;
const C: u8 = 54;
const MENU: u8 = 135; // Multi_key with compose:menu
const SHIFT_L: u8 = 50;
const A: u8 = 38;

/// What the drag source offers, and the paths that should arrive.
const DRAGGED: [&str; 2] = [
    "file:///tmp/neno%20drop/a.png",
    "file://localhost/etc/hostname",
];
const DROPPED: [&str; 2] = ["/tmp/neno drop/a.png", "/etc/hostname"];

const PASTED: &str = "pasted from Wayland ✓";
const COPIED: &str = "copied by neno ✓";

/// A PNG file's start (signature and IHDR chunk), then `size` bytes in
/// all: the app never decodes it.
fn png(size: usize) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    bytes.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
    bytes.extend((0..size - bytes.len()).map(|i| (i % 251) as u8));
    bytes
}

fn main() {
    if std::env::var_os("NENO_DISPLAY_TESTS").is_none_or(|v| v != "1") {
        println!("wayland_smoke: skipped (set NENO_DISPLAY_TESTS=1 to run)");
        return;
    }
    if std::env::var_os(SOURCE).is_some() {
        drag_source();
        return;
    }
    if std::env::var_os(CHILD).is_some() {
        app();
        return;
    }
    let needed = ["Xvfb", "setxkbmap", "weston", "wl-copy", "wl-paste"];
    let found: Vec<Option<PathBuf>> = needed.iter().map(|p| find(p)).collect();
    if let Some(missing) = needed.iter().zip(&found).find(|(_, f)| f.is_none()) {
        println!(
            "wayland_smoke: skipped (needs {}; {} is missing)",
            needed.join(", "),
            missing.0
        );
        return;
    }

    let runtime = PathBuf::from(format!("/tmp/neno-wayland-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&runtime);
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::set_permissions(
        &runtime,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();

    let (mut xvfb, display) = start_xvfb(found[0].as_ref().unwrap());
    // Weston builds its keymap from the names setxkbmap leaves on the root
    // window: German, Menu as the compose key.
    let layout = Command::new(found[1].as_ref().unwrap())
        .args([
            "-display",
            &display,
            "-layout",
            "de",
            "-option",
            "compose:menu",
        ])
        .status()
        .expect("run setxkbmap");
    let weston = layout.success().then(|| start_weston(&runtime, &display));
    let status = weston.as_ref().map(|_| {
        Command::new(std::env::current_exe().unwrap())
            .env(CHILD, &display)
            .env("WAYLAND_DISPLAY", "neno-smoke")
            .env("XDG_RUNTIME_DIR", &runtime)
            .env_remove("DISPLAY")
            .env("LC_ALL", "en_US.UTF-8")
            .env("XKB_LOG_LEVEL", "critical")
            .status()
            .expect("run the app")
    });
    if let Some(mut weston) = weston {
        let _ = weston.kill();
        let _ = weston.wait();
    }
    let _ = xvfb.kill();
    let _ = xvfb.wait();
    let log = std::fs::read_to_string(runtime.join("weston.log")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&runtime);
    assert!(layout.success(), "setxkbmap failed");
    let status = status.expect("Weston started");
    if !status.success() {
        eprintln!("Weston's log:\n{log}");
    }
    assert!(status.success(), "wayland_smoke failed");
    println!("wayland_smoke: ok");
}

/// Starts Xvfb on a free display (as `x11_input` does).
fn start_xvfb(xvfb: &Path) -> (Child, String) {
    let first = 100 + (std::process::id() + 97) % 400;
    for number in first..first + 50 {
        let display = format!(":{number}");
        let mut server = Command::new(xvfb)
            .arg(&display)
            .args([
                "-nolisten",
                "tcp",
                "-noreset",
                "-screen",
                "0",
                "1024x768x24",
            ])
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
    panic!("wayland_smoke: Xvfb didn't start");
}

/// Starts Weston on its X11 backend, in a window on `display`, with its
/// socket `neno-smoke` in `runtime`; waits for the socket.
fn start_weston(runtime: &Path, display: &str) -> Child {
    let config = runtime.join("weston.ini");
    // No panel: a window as big as the output opens at its top-left.
    std::fs::write(
        &config,
        "[core]\nidle-time=0\n[shell]\npanel-position=none\n",
    )
    .unwrap();
    let log = std::fs::File::create(runtime.join("weston.log")).unwrap();
    let mut weston = Command::new("weston")
        .arg("--backend=x11-backend.so")
        .arg("--use-pixman")
        .arg("--socket=neno-smoke")
        .arg(format!("--width={}", OUTPUT.0))
        .arg(format!("--height={}", OUTPUT.1))
        .arg(format!("--config={}", config.display()))
        .env("DISPLAY", display)
        .env("XDG_RUNTIME_DIR", runtime)
        .env_remove("WAYLAND_DISPLAY")
        .env("XKB_LOG_LEVEL", "critical")
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .expect("start weston");
    let socket = runtime.join("neno-smoke");
    let start = Instant::now();
    while !socket.exists() {
        if weston.try_wait().unwrap().is_some() || start.elapsed() > Duration::from_secs(20) {
            let _ = weston.kill();
            let log = std::fs::read_to_string(runtime.join("weston.log")).unwrap_or_default();
            panic!("wayland_smoke: Weston didn't start:\n{log}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Weston starts its shell's helpers after the socket.
    std::thread::sleep(Duration::from_millis(1500));
    weston
}

/// A connection to the X server's local socket (abstract, else the file).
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

/// The steps of the script; the app acts when it reaches one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Keys,
    /// Read the clipboard: text another client put there.
    PasteText,
    /// Put text on the clipboard for another client.
    Copy,
    /// Read the clipboard: a PNG image.
    PasteImage,
    Drop,
    Done,
}

#[derive(Default)]
struct Seen {
    step: Option<Step>,
    events: Vec<(Step, Event)>,
    /// What `wl-paste` read after the app's copy.
    copied: Option<String>,
    /// What went wrong in the script, if anything.
    failure: Option<String>,
}

struct Recorder {
    seen: Arc<Mutex<Seen>>,
    window: Option<WindowId>,
    started: bool,
    done: Option<Step>,
}

impl App for Recorder {
    fn started(&mut self, platform: &mut Platform<'_>) {
        // As big as the output: Weston puts it at the top-left (it places
        // smaller windows at random).
        let options = WindowOptions {
            title: "neno wayland smoke".to_owned(),
            width: f64::from(OUTPUT.0),
            height: f64::from(OUTPUT.1),
            ..WindowOptions::default()
        };
        let id = platform.open_window(&options).expect("open a window");
        self.window = Some(id);
        platform.window(id).unwrap().request_redraw();
        let waker = platform.waker();
        let seen = self.seen.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(60));
            let mut seen = seen.lock().unwrap();
            seen.failure.get_or_insert("timed out".to_owned());
            seen.step = Some(Step::Done);
            waker.wake();
        });
    }

    fn event(&mut self, platform: &mut Platform<'_>, id: WindowId, event: Event) {
        if event == Event::Redraw {
            let window = platform.window(id).unwrap();
            let (width, height) = window.size();
            let (width, height) = (width.max(1), height.max(1));
            let frame =
                Frame::from_pixels(width, height, vec![0x1a1b26; (width * height) as usize]);
            window
                .present(&frame, &Damage::full(width, height))
                .expect("present");
            if !self.started {
                self.started = true;
                let waker = platform.waker();
                let seen = self.seen.clone();
                std::thread::spawn(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        script(&seen, &waker)
                    }));
                    let mut seen = seen.lock().unwrap();
                    if let Err(e) = result {
                        let message = e
                            .downcast_ref::<String>()
                            .cloned()
                            .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                            .unwrap_or_default();
                        seen.failure.get_or_insert(message);
                    }
                    seen.step = Some(Step::Done);
                    waker.wake();
                });
            }
        }
        let mut seen = self.seen.lock().unwrap();
        if let Some(step) = seen.step {
            seen.events.push((step, event));
        }
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        let Some(step) = self.seen.lock().unwrap().step else {
            return;
        };
        if self.done == Some(step) {
            return;
        }
        self.done = Some(step);
        let window = platform.window(self.window.unwrap()).unwrap();
        match step {
            Step::PasteText | Step::PasteImage => window.read_paste(),
            Step::Copy => window.set_clipboard(Clipboard::Standard, COPIED.to_owned()),
            Step::Done => platform.exit(),
            Step::Keys | Step::Drop => {}
        }
    }
}

fn app() {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let recorder = Recorder {
        seen: seen.clone(),
        window: None,
        started: false,
        done: None,
    };
    neno_platform::run(recorder).expect("run the event loop");
    let seen = seen.lock().unwrap();
    check(&seen);
}

/// XTEST on the Xvfb under Weston.
struct Input {
    conn: RustConnection,
    root: Window,
    /// Weston's window on Xvfb, where its output is.
    origin: (i16, i16),
}

impl Input {
    fn new() -> Input {
        let display = std::env::var(CHILD).unwrap();
        let stream = connect(&display).expect("connect to Xvfb");
        let (stream, _) = DefaultStream::from_unix_stream(stream).unwrap();
        let conn = RustConnection::connect_to_stream(stream, 0).expect("an X connection");
        let root = conn.setup().roots[0].root;
        let weston = mapped_window(&conn, root);
        // No window manager: focus Weston's window ourselves.
        conn.set_input_focus(InputFocus::PARENT, weston, x11rb::CURRENT_TIME)
            .unwrap();
        conn.flush().unwrap();
        let origin = conn
            .translate_coordinates(weston, root, 0, 0)
            .unwrap()
            .reply()
            .unwrap();
        Input {
            conn,
            root,
            origin: (origin.dst_x, origin.dst_y),
        }
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) {
        self.conn
            .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, self.root, x, y, 0)
            .unwrap();
        self.conn.flush().unwrap();
        std::thread::sleep(Duration::from_millis(40));
    }

    fn down(&self, key: u8) {
        self.fake(x11rb::protocol::xproto::KEY_PRESS_EVENT, key, 0, 0);
    }

    fn up(&self, key: u8) {
        self.fake(x11rb::protocol::xproto::KEY_RELEASE_EVENT, key, 0, 0);
    }

    fn tap(&self, key: u8) {
        self.down(key);
        self.up(key);
    }

    /// Moves the pointer to `at` on Weston's output.
    fn move_to(&self, at: (i16, i16)) {
        let (x, y) = (self.origin.0 + at.0, self.origin.1 + at.1);
        self.fake(x11rb::protocol::xproto::MOTION_NOTIFY_EVENT, 0, x, y);
    }

    fn button(&self, pressed: bool) {
        let kind = if pressed {
            x11rb::protocol::xproto::BUTTON_PRESS_EVENT
        } else {
            x11rb::protocol::xproto::BUTTON_RELEASE_EVENT
        };
        self.fake(kind, 1, 0, 0);
    }
}

/// The only mapped top-level window (no window manager): Weston's.
fn mapped_window(conn: &RustConnection, root: Window) -> Window {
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
    panic!("wayland_smoke: Weston's window never showed");
}

/// Types, copies, pastes and drags, step by step.
fn script(seen: &Mutex<Seen>, waker: &Waker) {
    let input = Input::new();
    let step = |step: Step| {
        std::thread::sleep(Duration::from_millis(400));
        seen.lock().unwrap().step = Some(step);
        waker.wake();
        std::thread::sleep(Duration::from_millis(400));
    };
    let wait_for = |what: &str, done: &dyn Fn(&Seen) -> bool| {
        let start = Instant::now();
        while !done(&seen.lock().unwrap()) {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "wayland_smoke: no {what}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    // wl-copy and wl-paste take the keyboard focus for a moment, and only
    // the focused client hears of the clipboard: wait for Weston to give
    // the focus back (after `since` events).
    let refocused = |since: usize| {
        wait_for("focus back", &|s| {
            s.events[since..]
                .iter()
                .any(|(_, e)| *e == Event::Focused(true))
        });
    };
    let count = || seen.lock().unwrap().events.len();

    // The pointer in the window, then keys: z (US y), ö, a dead acute and
    // e, Compose o c, Shift+a.
    input.move_to((OUTPUT.0 / 2, OUTPUT.1 / 2));
    step(Step::Keys);
    for key in [Z, O_UMLAUT, DEAD_ACUTE, E, MENU, O, C] {
        input.tap(key);
    }
    input.down(SHIFT_L);
    input.tap(A);
    input.up(SHIFT_L);

    // Text another client copied.
    let since = count();
    run_wl_copy(&[PASTED], None);
    refocused(since);
    step(Step::PasteText);
    wait_for("paste of text", &|s| {
        s.events
            .iter()
            .any(|(step, e)| *step == Step::PasteText && matches!(e, Event::ClipboardText { .. }))
    });

    // Text the app copied, read by another client.
    // A copy is a key press (Ctrl+Shift+C): Weston takes the selection
    // only with the serial of an input newer than wl-copy's.
    input.tap(SHIFT_L);
    step(Step::Copy);
    let since = count();
    let copied = Command::new("wl-paste")
        .args(["--no-newline", "--type", "text/plain;charset=utf-8"])
        .stderr(Stdio::inherit())
        .output()
        .expect("run wl-paste");
    seen.lock().unwrap().copied = Some(String::from_utf8_lossy(&copied.stdout).into_owned());

    refocused(since);

    // A screenshot on the clipboard.
    let since = count();
    run_wl_copy(&["--type", "image/png"], Some(&png(256 * 1024)));
    refocused(since);
    step(Step::PasteImage);
    wait_for("paste of an image", &|s| {
        s.events
            .iter()
            .any(|(step, e)| *step == Step::PasteImage && matches!(e, Event::ClipboardImage { .. }))
    });

    // Files dragged from another client.
    step(Step::Drop);
    drag_files(&input);
    wait_for("drop", &|s| {
        s.events
            .iter()
            .any(|(_, e)| matches!(e, Event::FilesDropped { .. }))
    });
}

/// `wl-copy ARGS` with `stdin` as what it copies (else its arguments are
/// the text); it stays in the background serving the clipboard.
fn run_wl_copy(args: &[&str], stdin: Option<&[u8]>) {
    let mut command = Command::new("wl-copy");
    command
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null());
    let mut child = command.spawn().expect("run wl-copy");
    if let Some(bytes) = stdin {
        child.stdin.take().unwrap().write_all(bytes).unwrap();
    }
    let status = child.wait().unwrap();
    assert!(status.success(), "wl-copy {args:?} failed");
}

/// Starts the drag source, finds its window by moving the pointer over the
/// output, presses there and lets go far from it, over the app's window.
fn drag_files(input: &Input) {
    let mut source = Command::new(std::env::current_exe().unwrap())
        .env(SOURCE, "1")
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the drag source");
    let lines = lines(source.stdout.take().unwrap());
    let said = |what: &str, within: Duration| -> bool {
        let start = Instant::now();
        while let Some(left) = within.checked_sub(start.elapsed()) {
            match lines.recv_timeout(left) {
                Ok(line) if line == what => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        false
    };
    let result = (|| {
        if !said("shown", Duration::from_secs(10)) {
            return Err("the drag source never showed".to_owned());
        }
        // Weston placed it at random: look for it.
        let mut found = None;
        'sweep: for y in (20..OUTPUT.1).step_by(40) {
            for x in (20..OUTPUT.0).step_by(40) {
                input.move_to((x, y));
                if said("over", Duration::from_millis(30)) {
                    found = Some((x, y));
                    break 'sweep;
                }
            }
        }
        let Some((x, y)) = found else {
            return Err("the pointer never got over the drag source".to_owned());
        };
        // Into the source a little, press: it starts the drag.
        input.move_to((x + 10, y + 10));
        input.button(true);
        if !said("dragging", Duration::from_secs(5)) {
            input.button(false);
            return Err("the drag never started".to_owned());
        }
        // Away from the source (it is 120 pixels wide), over the app.
        let to = (
            if x < OUTPUT.0 / 2 { x + 300 } else { x - 300 },
            if y < OUTPUT.1 / 2 { y + 200 } else { y - 200 },
        );
        for i in 1..=10 {
            let at = (x + (to.0 - x) * i / 10, y + (to.1 - y) * i / 10);
            input.move_to(at);
        }
        std::thread::sleep(Duration::from_millis(200));
        input.button(false);
        if !said("dropped", Duration::from_secs(5)) {
            return Err("the drag source never heard of the drop".to_owned());
        }
        Ok(())
    })();
    // The source serves the data until the app has it.
    std::thread::sleep(Duration::from_millis(500));
    let _ = source.kill();
    let _ = source.wait();
    if let Err(e) = result {
        panic!("wayland_smoke: {e}");
    }
}

/// The lines a child writes, as they come.
fn lines(out: impl std::io::Read + Send + 'static) -> Receiver<String> {
    let (send, receive) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if send.send(line).is_err() {
                break;
            }
        }
    });
    receive
}

fn check(seen: &Seen) {
    // Every event but Redraw and Pointer, images as their size.
    let dump = || {
        let mut out = String::new();
        for (step, event) in &seen.events {
            match event {
                Event::Redraw | Event::Pointer { .. } => {}
                Event::ClipboardImage { image: Ok(bytes) } => {
                    out += &format!("{step:?}: ClipboardImage of {} bytes\n", bytes.len());
                }
                _ => out += &format!("{step:?}: {event:?}\n"),
            }
        }
        out
    };
    if let Some(failure) = &seen.failure {
        panic!("wayland_smoke: {failure}\n{}", dump());
    }
    let of = |step: Step| {
        seen.events
            .iter()
            .filter(move |(s, _)| *s == step)
            .map(|(_, e)| e)
    };

    // Keys: the German layout's letters, the dead key and the compose
    // sequence composed by libxkbcommon, Shift.
    let typed: String = of(Step::Keys)
        .filter_map(|e| match e {
            Event::Key(k) if k.action == neno_vt::KeyAction::Press => Some(k.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(typed, "zöé©A", "keys: {}", dump());

    let pasted = of(Step::PasteText).find_map(|e| match e {
        Event::ClipboardText { clipboard, text } => Some((*clipboard, text.clone())),
        _ => None,
    });
    assert_eq!(
        pasted,
        Some((Clipboard::Standard, Some(PASTED.to_owned()))),
        "paste: {}",
        dump()
    );
    assert_eq!(seen.copied.as_deref(), Some(COPIED), "copy: {}", dump());

    let image = of(Step::PasteImage).find_map(|e| match e {
        Event::ClipboardImage { image } => Some(image.clone()),
        _ => None,
    });
    assert_eq!(image, Some(Ok(png(256 * 1024))), "image: {}", dump());

    let dropped = of(Step::Drop).find_map(|e| match e {
        Event::FilesDropped { paths, .. } => Some(paths.clone()),
        _ => None,
    });
    let expected: Vec<PathBuf> = DROPPED.iter().map(PathBuf::from).collect();
    assert_eq!(dropped, Some(expected), "drop: {}", dump());

    println!(
        "wayland_smoke: typed {typed:?} on a German keyboard, pasted and copied text, pasted a PNG, dropped {} files",
        DROPPED.len()
    );
}

/// The drag source: a small window that drags [`DRAGGED`] when pressed.
/// Says `shown`, `over`, `dragging` and `dropped` on stdout.
fn drag_source() {
    use winit::application::ApplicationHandler;
    use winit::data_transfer::{DataTransferSendBuilder, SendData, TypeHint};
    use winit::dpi::LogicalSize;
    use winit::event::{ElementState, WindowEvent};
    use winit::event_loop::{ActiveEventLoop, DndAction, EventLoop, OwnedDisplayHandle};
    use winit::window::{Window as WinitWindow, WindowAttributes, WindowId as WinitId};

    type Surface = softbuffer::Surface<OwnedDisplayHandle, Box<dyn WinitWindow>>;

    #[derive(Default)]
    struct Source {
        surface: Option<Surface>,
        shown: bool,
        over: bool,
    }

    fn say(what: &str) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{what}");
        let _ = out.flush();
    }

    impl ApplicationHandler for Source {
        fn can_create_surfaces(&mut self, el: &dyn ActiveEventLoop) {
            if self.surface.is_some() {
                return;
            }
            let window = el
                .create_window(
                    WindowAttributes::default()
                        .with_title("neno drag source")
                        .with_surface_size(LogicalSize::new(120.0, 120.0)),
                )
                .expect("open the drag source's window");
            let context = softbuffer::Context::new(el.owned_display_handle()).unwrap();
            let surface = softbuffer::Surface::new(&context, window).unwrap();
            surface.window().request_redraw();
            self.surface = Some(surface);
        }

        fn window_event(&mut self, el: &dyn ActiveEventLoop, id: WinitId, event: WindowEvent) {
            match event {
                WindowEvent::RedrawRequested => {
                    let surface = self.surface.as_mut().unwrap();
                    let size = surface.window().surface_size();
                    let (Some(w), Some(h)) = (
                        std::num::NonZeroU32::new(size.width),
                        std::num::NonZeroU32::new(size.height),
                    ) else {
                        return;
                    };
                    surface.resize(w, h).unwrap();
                    surface.window().pre_present_notify();
                    let mut buffer = surface.buffer_mut().unwrap();
                    buffer.fill(0x00c0_4040);
                    buffer.present().unwrap();
                    if !self.shown {
                        self.shown = true;
                        say("shown");
                    }
                }
                WindowEvent::SurfaceResized(_) => {
                    self.surface.as_ref().unwrap().window().request_redraw();
                }
                WindowEvent::PointerMoved { .. } | WindowEvent::PointerEntered { .. } => {
                    if !self.over {
                        self.over = true;
                        say("over");
                    }
                }
                WindowEvent::PointerButton {
                    state: ElementState::Pressed,
                    ..
                } => {
                    let send = DataTransferSendBuilder::new(())
                        .with_type(TypeHint::UriList, |_, _| {
                            Some(SendData::Uris(
                                DRAGGED.iter().map(|s| (*s).to_owned()).collect(),
                            ))
                        })
                        .build();
                    match el.start_drag(id, send, &[DndAction::Copy], None) {
                        Ok(_) => say("dragging"),
                        Err(e) => say(&format!("no drag: {e}")),
                    }
                }
                WindowEvent::OutgoingDragDropped { .. } => say("dropped"),
                WindowEvent::OutgoingDragCanceled { .. } => say("canceled"),
                _ => {}
            }
        }
    }

    let event_loop = EventLoop::new().expect("a Wayland event loop");
    event_loop
        .run_app(Box::new(Source::default()))
        .expect("run the drag source");
}
