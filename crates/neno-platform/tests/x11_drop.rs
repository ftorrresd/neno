//! X11 file drop smoke test (spec, Seam 3): files dragged from another X
//! client onto a window reach the app as [`Event::FilesDropped`], with
//! where they were let go. A private Xvfb (no TCP); this test plays the
//! file manager, speaking XDND (version 5) from a window of its own and
//! serving the `text/uri-list` it offers.
//!
//! Skipped unless `NENO_DISPLAY_TESTS=1`, and when `Xvfb` isn't installed.
//! The test runs itself again as the app, on the private display:
//! `cargo test -p neno-platform --test x11_drop`.

use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neno_platform::{App, Event, Platform, WindowId, WindowOptions};
use x11rb::connection::Connection as _;
use x11rb::protocol::Event as XEvent;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, MapState,
    PropMode, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, Window, WindowClass,
};
use x11rb::rust_connection::{DefaultStream, RustConnection};
use x11rb::wrapper::ConnectionExt as _;

/// Set in the app's environment: run as the app.
const CHILD: &str = "NENO_X11_DROP_APP";

/// Where in the window the files are let go.
const AT: (i16, i16) = (60, 50);

/// What the file manager offers.
const URIS: &str = "file:///tmp/neno%20drop/a.png\r\n# a comment\r\nfile://localhost/etc/hostname\r\nhttps://example.com/x\r\n";

fn main() {
    if std::env::var_os("NENO_DISPLAY_TESTS").is_none_or(|v| v != "1") {
        println!("x11_drop: skipped (set NENO_DISPLAY_TESTS=1 to run)");
        return;
    }
    if std::env::var_os(CHILD).is_some() {
        app();
        return;
    }
    let Some(xvfb) = find("Xvfb") else {
        println!("x11_drop: skipped (needs Xvfb)");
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
    assert!(status.success(), "x11_drop failed");
    println!("x11_drop: ok");
}

/// Starts Xvfb on a free display (as `x11_input` does).
fn start_xvfb(xvfb: &Path) -> (Child, String) {
    let first = 100 + (std::process::id() + 211) % 400;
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
    panic!("x11_drop: Xvfb didn't start");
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
    dropped: Option<Event>,
    done: bool,
    log: Vec<String>,
}

struct Recorder {
    seen: Arc<Mutex<Seen>>,
    started: bool,
}

impl App for Recorder {
    fn started(&mut self, platform: &mut Platform<'_>) {
        let options = WindowOptions {
            title: "neno x11 drop".to_owned(),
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

    fn event(&mut self, platform: &mut Platform<'_>, _: WindowId, event: Event) {
        if event == Event::Redraw && !self.started {
            self.started = true;
            let waker = platform.waker();
            let seen = self.seen.clone();
            std::thread::spawn(move || {
                let log = drag_and_drop();
                let mut seen = seen.lock().unwrap();
                seen.log = log;
                drop(seen);
                // Let the drop's events through, then stop.
                std::thread::sleep(Duration::from_millis(500));
                waker.wake();
            });
        }
        if matches!(event, Event::FilesDropped { .. }) {
            let mut seen = self.seen.lock().unwrap();
            seen.dropped = Some(event);
            seen.done = true;
            drop(seen);
            platform.exit();
        }
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        let seen = self.seen.lock().unwrap();
        if seen.done || !seen.log.is_empty() {
            platform.exit();
        }
    }
}

fn app() {
    let seen = Arc::new(Mutex::new(Seen::default()));
    neno_platform::run(Recorder {
        seen: seen.clone(),
        started: false,
    })
    .expect("run the event loop");
    let seen = seen.lock().unwrap();
    let Some(Event::FilesDropped { x, y, paths, .. }) = &seen.dropped else {
        panic!("x11_drop: no files were dropped; XDND: {:#?}", seen.log);
    };
    assert_eq!((*x, *y), (f64::from(AT.0), f64::from(AT.1)));
    assert_eq!(
        paths,
        &[
            PathBuf::from("/tmp/neno drop/a.png"),
            PathBuf::from("/etc/hostname")
        ]
    );
    println!("x11_drop: {paths:?} dropped at ({x}, {y})");
}

/// Plays a file manager: drags `URIS` onto the app's window and lets go.
/// Returns what happened, for the failure message.
fn drag_and_drop() -> Vec<String> {
    let mut log = Vec::new();
    let display = std::env::var("DISPLAY").unwrap();
    let stream = connect(&display).expect("connect to Xvfb");
    let (stream, _) = DefaultStream::from_unix_stream(stream).unwrap();
    let conn = RustConnection::connect_to_stream(stream, 0).expect("an X connection");
    let screen = conn.setup().roots[0].clone();
    let atom = |name: &str| -> Atom {
        conn.intern_atom(false, name.as_bytes())
            .unwrap()
            .reply()
            .unwrap()
            .atom
    };
    let aware = atom("XdndAware");
    let selection = atom("XdndSelection");
    let enter = atom("XdndEnter");
    let position = atom("XdndPosition");
    let status = atom("XdndStatus");
    let dropped = atom("XdndDrop");
    let finished = atom("XdndFinished");
    let leave = atom("XdndLeave");
    let copy = atom("XdndActionCopy");
    let uri_list = atom("text/uri-list");
    let type_list = atom("XdndTypeList");

    let target = our_window(&conn, screen.root);
    let source = conn.generate_id().unwrap();
    conn.create_window(
        0,
        source,
        screen.root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .unwrap();
    conn.change_property32(
        PropMode::REPLACE,
        source,
        type_list,
        AtomEnum::ATOM,
        &[uri_list],
    )
    .unwrap();
    conn.set_selection_owner(source, selection, x11rb::CURRENT_TIME)
        .unwrap();
    conn.flush().unwrap();

    // The window says which XDND version it speaks.
    let deadline = Instant::now() + Duration::from_secs(5);
    let version = loop {
        let reply = conn
            .get_property(false, target, aware, AtomEnum::ATOM, 0, 1)
            .unwrap()
            .reply()
            .unwrap();
        if let Some(version) = reply.value32().and_then(|mut v| v.next()) {
            break version.min(5);
        }
        assert!(Instant::now() < deadline, "the window isn't XdndAware");
        std::thread::sleep(Duration::from_millis(50));
    };
    log.push(format!("XdndAware {version}"));
    let origin = conn
        .translate_coordinates(target, screen.root, 0, 0)
        .unwrap()
        .reply()
        .unwrap();
    let send = |kind: Atom, data: [u32; 5]| {
        let event = ClientMessageEvent::new(32, target, kind, data);
        conn.send_event(false, target, EventMask::NO_EVENT, event)
            .unwrap();
        conn.flush().unwrap();
    };
    let (x, y) = ((origin.dst_x + AT.0) as u32, (origin.dst_y + AT.1) as u32);

    send(enter, [source, version << 24, uri_list, 0, 0]);
    send(position, [source, 0, (x << 16) | y, 0, copy]);
    let mut accepted = false;
    let mut sent_drop = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let Some(event) = conn.poll_for_event().unwrap() else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        match event {
            XEvent::ClientMessage(message) if message.type_ == status => {
                let data = message.data.as_data32();
                accepted = data[1] & 1 == 1;
                log.push(format!("XdndStatus accepted={accepted}"));
                if !accepted {
                    send(leave, [source, 0, 0, 0, 0]);
                    break;
                }
                if !sent_drop {
                    sent_drop = true;
                    send(dropped, [source, 0, 0, 0, 0]);
                    log.push("XdndDrop".to_owned());
                }
            }
            XEvent::ClientMessage(message) if message.type_ == finished => {
                log.push("XdndFinished".to_owned());
                break;
            }
            XEvent::SelectionRequest(request) => {
                log.push(format!("SelectionRequest target={}", request.target));
                let property = if request.target == uri_list {
                    conn.change_property8(
                        PropMode::REPLACE,
                        request.requestor,
                        request.property,
                        uri_list,
                        URIS.as_bytes(),
                    )
                    .unwrap();
                    request.property
                } else {
                    x11rb::NONE
                };
                let notify = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: request.time,
                    requestor: request.requestor,
                    selection: request.selection,
                    target: request.target,
                    property,
                };
                conn.send_event(false, request.requestor, EventMask::NO_EVENT, notify)
                    .unwrap();
                conn.flush().unwrap();
            }
            other => log.push(format!("{other:?}")),
        }
    }
    if !accepted {
        log.push("never accepted".to_owned());
    }
    log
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
    panic!("x11_drop: the window never showed");
}
