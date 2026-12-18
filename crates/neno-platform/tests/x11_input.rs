//! X11 input smoke test (spec, Seam 3): real key and pointer events from
//! an X server reach the app as neno's events. A private Xvfb (no TCP)
//! gets a US International keyboard with a compose key; XTEST types on it
//! and moves, clicks and drags the pointer in a window. Checked: physical keys
//! with their side, Kitty keyboard protocol reports of them, dead keys and
//! compose sequences (through libxkbcommon without an input method, and
//! through XIM with one), buttons, the wheel and a drag.
//!
//! Skipped unless `NENO_DISPLAY_TESTS=1`, and when `Xvfb` or `xkbcomp`
//! isn't installed. The test runs itself again as the app, on the private
//! display: `cargo test -p neno-platform --test x11_input`.

use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neno_platform::{App, Event, Platform, ScrollDelta, Waker, WindowId, WindowOptions};
use neno_render::ui::{PointerButton, PointerEvent};
use neno_vt::{Key, KeyAction, KeyEncoder, KeyEvent, Mods, Terminal};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{ConnectionExt as _, InputFocus, MapState, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::{DefaultStream, RustConnection};

/// Set in the app's environment: run as the app.
const CHILD: &str = "NENO_X11_INPUT_APP";

/// US International (dead keys on ' ` ~ ^ "), Menu as the compose key.
const KEYMAP: &str = r#"xkb_keymap {
    xkb_keycodes { include "evdev+aliases(qwerty)" };
    xkb_types { include "complete" };
    xkb_compat { include "complete" };
    xkb_symbols { include "pc+us(intl)+inet(evdev)+compose(menu)" };
    xkb_geometry { include "pc(pc105)" };
};
"#;

// X keycodes: evdev codes + 8.
const A: u8 = 38;
const C: u8 = 54;
const E: u8 = 26;
const O: u8 = 32;
const APOSTROPHE: u8 = 48; // dead_acute in us(intl)
const SHIFT_L: u8 = 50;
const SHIFT_R: u8 = 62;
const CONTROL_R: u8 = 105;
const MENU: u8 = 135; // Multi_key

/// Where in the window the pointer goes.
const AT: (i16, i16) = (50, 40);

/// How many 5-pixel steps a drag takes.
const DRAG_STEPS: i16 = 8;

fn main() {
    if std::env::var_os("NENO_DISPLAY_TESTS").is_none_or(|v| v != "1") {
        println!("x11_input: skipped (set NENO_DISPLAY_TESTS=1 to run)");
        return;
    }
    if std::env::var_os(CHILD).is_some() {
        app();
        return;
    }
    let (Some(xvfb), Some(xkbcomp)) = (find("Xvfb"), find("xkbcomp")) else {
        println!("x11_input: skipped (needs Xvfb and xkbcomp)");
        return;
    };

    let (mut server, display) = start_xvfb(&xvfb);

    let keymap = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("x11_input.xkb");
    std::fs::write(&keymap, KEYMAP).unwrap();
    let loaded = Command::new(xkbcomp)
        .args(["-w", "0"])
        .arg(&keymap)
        .arg(&display)
        .status()
        .expect("run xkbcomp");

    let status = loaded.success().then(|| {
        Command::new(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .env("DISPLAY", &display)
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("XMODIFIERS")
            .env("LC_ALL", "en_US.UTF-8")
            .status()
            .expect("run the app")
    });
    let _ = server.kill();
    let _ = server.wait();
    assert!(loaded.success(), "xkbcomp failed");
    assert!(status.unwrap().success(), "x11_input failed");
    println!("x11_input: ok");
}

/// Starts Xvfb on a free display. (Not `-displayfd`: where the socket
/// directory is read-only, as on WSLg, it gives up instead of using only
/// the abstract socket.)
fn start_xvfb(xvfb: &Path) -> (Child, String) {
    let first = 100 + std::process::id() % 400;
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
                // That display is taken.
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
    panic!("x11_input: Xvfb didn't start");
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

/// What the app saw, by phase of the script.
#[derive(Default)]
struct Seen {
    /// 0: keys without an input method; 1: with one (XIM); 2: pointer;
    /// 3: a drag; 4: done.
    phase: u8,
    events: Vec<(u8, Event)>,
}

struct Recorder {
    seen: Arc<Mutex<Seen>>,
    window: Option<WindowId>,
    started: bool,
    ime: bool,
}

impl App for Recorder {
    fn started(&mut self, platform: &mut Platform<'_>) {
        let options = WindowOptions {
            title: "neno x11 input".to_owned(),
            width: 300.0,
            height: 200.0,
            ..WindowOptions::default()
        };
        let id = platform.open_window(&options).expect("open a window");
        self.window = Some(id);
        platform.window(id).unwrap().request_redraw();
        // Give up if the script never finishes.
        let waker = platform.waker();
        let seen = self.seen.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(30));
            seen.lock().unwrap().phase = 4;
            waker.wake();
        });
    }

    fn event(&mut self, platform: &mut Platform<'_>, _: WindowId, event: Event) {
        if event == Event::Redraw && !self.started {
            self.started = true;
            let waker = platform.waker();
            let seen = self.seen.clone();
            std::thread::spawn(move || script(&seen, &waker));
        }
        let mut seen = self.seen.lock().unwrap();
        let phase = seen.phase;
        seen.events.push((phase, event));
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        let phase = self.seen.lock().unwrap().phase;
        if phase >= 1 && !self.ime {
            self.ime = true;
            let id = self.window.unwrap();
            platform.window(id).unwrap().enable_ime((0, 0, 10, 20));
        }
        if phase >= 4 {
            platform.exit();
        }
    }
}

fn app() {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let recorder = Recorder {
        seen: seen.clone(),
        window: None,
        started: false,
        ime: false,
    };
    neno_platform::run(recorder).expect("run the event loop");
    let seen = seen.lock().unwrap();
    check(&seen.events);
}

/// Types and clicks with XTEST, phase by phase.
fn script(seen: &Mutex<Seen>, waker: &Waker) {
    let display = std::env::var("DISPLAY").unwrap();
    let stream = connect(&display).expect("connect to Xvfb");
    let (stream, _) = DefaultStream::from_unix_stream(stream).unwrap();
    let conn = RustConnection::connect_to_stream(stream, 0).expect("an X connection");
    let root = conn.setup().roots[0].root;

    // No window manager: focus the window ourselves.
    let window = our_window(&conn, root);
    conn.set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)
        .unwrap();
    conn.flush().unwrap();
    let origin = conn
        .translate_coordinates(window, root, 0, 0)
        .unwrap()
        .reply()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));

    let fake = |kind: u8, detail: u8, x: i16, y: i16| {
        conn.xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, root, x, y, 0)
            .unwrap();
        conn.flush().unwrap();
        std::thread::sleep(Duration::from_millis(40));
    };
    let down = |key: u8| fake(x11rb::protocol::xproto::KEY_PRESS_EVENT, key, 0, 0);
    let up = |key: u8| fake(x11rb::protocol::xproto::KEY_RELEASE_EVENT, key, 0, 0);
    let tap = |key: u8| {
        down(key);
        up(key);
    };
    let compose = || {
        // ' then e: é. Compose, o, c: ©.
        tap(APOSTROPHE);
        tap(E);
        tap(MENU);
        tap(O);
        tap(C);
    };
    let next_phase = |phase: u8| {
        std::thread::sleep(Duration::from_millis(300));
        seen.lock().unwrap().phase = phase;
        waker.wake();
        std::thread::sleep(Duration::from_millis(300));
    };

    // Without an input method.
    tap(A);
    tap(SHIFT_R);
    down(SHIFT_L);
    tap(A);
    up(SHIFT_L);
    down(CONTROL_R);
    tap(A);
    up(CONTROL_R);
    compose();

    // With an input method (XIM's built-in one: compose sequences).
    next_phase(1);
    compose();
    tap(A);

    // The pointer.
    next_phase(2);
    let (x, y) = (origin.dst_x + AT.0, origin.dst_y + AT.1);
    fake(x11rb::protocol::xproto::MOTION_NOTIFY_EVENT, 0, x, y);
    for button in [1, 3, 4, 5] {
        fake(x11rb::protocol::xproto::BUTTON_PRESS_EVENT, button, 0, 0);
        fake(x11rb::protocol::xproto::BUTTON_RELEASE_EVENT, button, 0, 0);
    }
    // A drag.
    next_phase(3);
    fake(x11rb::protocol::xproto::BUTTON_PRESS_EVENT, 1, 0, 0);
    for step in 1..=DRAG_STEPS {
        fake(
            x11rb::protocol::xproto::MOTION_NOTIFY_EVENT,
            0,
            x + step * 5,
            y,
        );
    }
    fake(x11rb::protocol::xproto::BUTTON_RELEASE_EVENT, 1, 0, 0);
    next_phase(4);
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
    panic!("x11_input: the window never showed");
}

fn check(events: &[(u8, Event)]) {
    let keys = |phase: u8| -> Vec<KeyEvent> {
        events
            .iter()
            .filter(|(p, _)| *p == phase)
            .filter_map(|(_, e)| match e {
                Event::Key(k) => Some(k.clone()),
                _ => None,
            })
            .collect()
    };
    let commits = |phase: u8| -> Vec<String> {
        events
            .iter()
            .filter(|(p, _)| *p == phase)
            .filter_map(|(_, e)| match e {
                Event::ImeCommit(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    let typed = |keys: &[KeyEvent]| -> String {
        keys.iter()
            .filter(|k| k.action == KeyAction::Press)
            .map(|k| k.text.as_str())
            .collect()
    };
    let presses = |keys: &[KeyEvent], key: Key| -> Vec<KeyEvent> {
        keys.iter()
            .filter(|k| k.key == key && k.action == KeyAction::Press)
            .cloned()
            .collect()
    };
    let dump = || format!("{events:#?}");

    // Phase 0: libxkbcommon does the dead key and the compose sequence.
    let phase0 = keys(0);
    assert_eq!(typed(&phase0), "aAaé©", "phase 0: {}", dump());
    let shift_r = presses(&phase0, Key::ShiftRight);
    assert_eq!(shift_r.len(), 1, "{}", dump());
    assert!(
        shift_r[0].mods.contains(Mods::SHIFT | Mods::SHIFT_RIGHT),
        "{:?}",
        shift_r[0]
    );
    let ctrl_a = &presses(&phase0, Key::A)[2];
    assert!(
        ctrl_a.mods.contains(Mods::CTRL | Mods::CTRL_RIGHT),
        "{ctrl_a:?}"
    );
    // The same keys as a program using the Kitty keyboard protocol (all
    // keys as escape codes, with event types) receives them.
    let mut terminal = Terminal::new(80, 24).unwrap();
    terminal.write(b"\x1b[>11u");
    let mut encoder = KeyEncoder::new().unwrap();
    encoder.sync(&terminal);
    let mut kitty = Vec::new();
    for key in phase0.iter().take_while(|k| k.key != Key::ShiftLeft) {
        encoder.encode(key, &mut kitty).unwrap();
    }
    assert_eq!(
        String::from_utf8_lossy(&kitty),
        "\x1b[97u\x1b[97;1:3u\x1b[57447;2u\x1b[57447;1:3u",
        "{}",
        dump()
    );
    // Composing sends nothing; the result is text.
    let mut legacy = Vec::new();
    let mut plain = KeyEncoder::new().unwrap();
    plain.sync(&Terminal::new(80, 24).unwrap());
    let after_ctrl = phase0
        .iter()
        .skip_while(|k| k.key != Key::ControlRight)
        .skip_while(|k| k.key == Key::ControlRight || k.key == Key::A);
    for key in after_ctrl {
        plain.encode(key, &mut legacy).unwrap();
    }
    assert_eq!(String::from_utf8_lossy(&legacy), "é©", "{}", dump());

    // Phase 1: the input method composes; keys outside a sequence still
    // come as keys.
    assert_eq!(commits(1).concat(), "é©", "phase 1: {}", dump());
    assert_eq!(typed(&keys(1)), "a", "phase 1: {}", dump());

    println!(
        "x11_input: typed {:?} without an input method, {:?} composed with XIM",
        typed(&phase0),
        commits(1).concat()
    );

    // Phase 2: the pointer, where it moved to; the wheel with its notches.
    let at = (f64::from(AT.0), f64::from(AT.1));
    let pointer: Vec<_> = events
        .iter()
        .filter(|(p, _)| *p == 2)
        .filter_map(|(_, e)| match e {
            Event::Pointer { event, scroll, .. } => Some((*event, *scroll)),
            _ => None,
        })
        .filter(|(event, _)| !matches!(event, PointerEvent::Moved { .. }))
        .collect();
    let time = |i: usize| match pointer.get(i) {
        Some((PointerEvent::Pressed { time, .. }, _)) => *time,
        _ => Duration::ZERO,
    };
    let (x, y) = at;
    assert_eq!(
        pointer,
        [
            (
                PointerEvent::Pressed {
                    x,
                    y,
                    button: PointerButton::Left,
                    time: time(0),
                },
                None
            ),
            (
                PointerEvent::Released {
                    x,
                    y,
                    button: PointerButton::Left
                },
                None
            ),
            (
                PointerEvent::Pressed {
                    x,
                    y,
                    button: PointerButton::Right,
                    time: time(2),
                },
                None
            ),
            (
                PointerEvent::Released {
                    x,
                    y,
                    button: PointerButton::Right
                },
                None
            ),
            (
                PointerEvent::Scrolled { x, y, lines: 1.0 },
                Some(ScrollDelta::Lines { x: 0.0, y: 1.0 })
            ),
            (
                PointerEvent::Scrolled { x, y, lines: -1.0 },
                Some(ScrollDelta::Lines { x: 0.0, y: -1.0 })
            ),
        ],
        "{}",
        dump()
    );

    // Phase 3: a drag comes as the press, every move with the button held,
    // and the release where it ended (what selecting text needs).
    let drag: Vec<_> = events
        .iter()
        .filter(|(p, _)| *p == 3)
        .filter_map(|(_, e)| match e {
            Event::Pointer { event, .. } => Some(*event),
            _ => None,
        })
        .collect();
    let mut expected = vec![PointerEvent::Pressed {
        x,
        y,
        button: PointerButton::Left,
        time: match drag.first() {
            Some(PointerEvent::Pressed { time, .. }) => *time,
            _ => Duration::ZERO,
        },
    }];
    let end = x + f64::from(DRAG_STEPS) * 5.0;
    for step in 1..=DRAG_STEPS {
        expected.push(PointerEvent::Moved {
            x: x + f64::from(step) * 5.0,
            y,
        });
    }
    expected.push(PointerEvent::Released {
        x: end,
        y,
        button: PointerButton::Left,
    });
    assert_eq!(drag, expected, "phase 3: {}", dump());
}
