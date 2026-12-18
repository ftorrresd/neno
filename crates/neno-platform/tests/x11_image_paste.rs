//! X11 image paste smoke test (spec, Seam 3; ticket 34): a paste
//! ([`neno_platform::Window::read_paste`]) takes the clipboard's text when
//! it has some, else its PNG image ([`Event::ClipboardImage`]); an image
//! in another format, or data that isn't a PNG file, is refused. A private
//! Xvfb (no TCP); this test plays the screenshot tool, owning the
//! `CLIPBOARD` selection from a window of its own and answering
//! `TARGETS` and the data asked for.
//!
//! Skipped unless `NENO_DISPLAY_TESTS=1`, and when `Xvfb` isn't installed.
//! The test runs itself again as the app, on the private display:
//! `cargo test -p neno-platform --test x11_image_paste`.

use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use neno_platform::{
    App, Clipboard, ClipboardImageError, Event, Platform, Waker, WindowId, WindowOptions,
};
use x11rb::connection::Connection as _;
use x11rb::protocol::Event as XEvent;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
    SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, WindowClass,
};
use x11rb::rust_connection::{DefaultStream, RustConnection};
use x11rb::wrapper::ConnectionExt as _;

/// Set in the app's environment: run as the app.
const CHILD: &str = "NENO_X11_IMAGE_PASTE_APP";

/// A PNG file's start (signature and IHDR chunk), then `size` bytes in
/// all: the app never decodes it.
fn png(size: usize) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    bytes.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
    bytes.extend((0..size - bytes.len()).map(|i| (i % 251) as u8));
    bytes
}

/// What the clipboard offers: (MIME type or X target, data) pairs.
type Offer = Vec<(&'static str, Vec<u8>)>;

/// Each case: what the clipboard offers, and the paste's answer.
fn cases() -> Vec<(Offer, Event)> {
    let shot = png(1024 * 1024);
    vec![
        (
            vec![("image/png", shot.clone())],
            Event::ClipboardImage { image: Ok(shot) },
        ),
        (
            vec![("image/bmp", b"BM....".to_vec())],
            Event::ClipboardImage {
                image: Err(ClipboardImageError::NotPng),
            },
        ),
        (
            vec![("image/png", b"not a png at all".to_vec())],
            Event::ClipboardImage {
                image: Err(ClipboardImageError::NotPng),
            },
        ),
        (
            vec![
                ("UTF8_STRING", "pasted text ✓".as_bytes().to_vec()),
                (
                    "text/plain;charset=utf-8",
                    "pasted text ✓".as_bytes().to_vec(),
                ),
                ("image/png", png(64)),
            ],
            Event::ClipboardText {
                clipboard: Clipboard::Standard,
                text: Some("pasted text ✓".to_owned()),
            },
        ),
    ]
}

fn main() {
    if std::env::var_os("NENO_DISPLAY_TESTS").is_none_or(|v| v != "1") {
        println!("x11_image_paste: skipped (set NENO_DISPLAY_TESTS=1 to run)");
        return;
    }
    if std::env::var_os(CHILD).is_some() {
        app();
        return;
    }
    let Some(xvfb) = find("Xvfb") else {
        println!("x11_image_paste: skipped (needs Xvfb)");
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
    assert!(status.success(), "x11_image_paste failed");
    println!("x11_image_paste: ok");
}

/// Starts Xvfb on a free display (as `x11_drop` does).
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
    panic!("x11_image_paste: Xvfb didn't start");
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

struct Test {
    cases: Vec<(Offer, Event)>,
    /// The case being tried.
    case: usize,
    /// Offers for the clipboard owner.
    offers: Sender<Offer>,
    window: Option<WindowId>,
    /// A paste waiting for its answer.
    asked: bool,
    /// The last answer that didn't match, for the failure message.
    last: Option<Event>,
    started: Instant,
    case_started: Instant,
}

impl Test {
    fn next_case(&mut self) {
        self.case_started = Instant::now();
        if let Some((offer, _)) = self.cases.get(self.case) {
            self.offers.send(offer.clone()).unwrap();
        }
    }
}

impl App for Test {
    fn started(&mut self, platform: &mut Platform<'_>) {
        let options = WindowOptions {
            title: "neno x11 image paste".to_owned(),
            width: 300.0,
            height: 200.0,
            ..WindowOptions::default()
        };
        self.window = Some(platform.open_window(&options).expect("open a window"));
        let waker = platform.waker();
        tick(waker);
        self.next_case();
    }

    fn event(&mut self, _: &mut Platform<'_>, _: WindowId, event: Event) {
        if !matches!(
            event,
            Event::ClipboardText { .. } | Event::ClipboardImage { .. }
        ) {
            return;
        }
        self.asked = false;
        if event == self.cases[self.case].1 {
            println!("x11_image_paste: case {} answered as expected", self.case);
            self.case += 1;
            self.last = None;
            self.next_case();
        } else {
            // winit learns of a new owner a moment later: ask again.
            self.last = Some(event);
        }
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        if self.case == self.cases.len() {
            platform.exit();
            return;
        }
        if self.started.elapsed() > Duration::from_secs(30)
            || self.case_started.elapsed() > Duration::from_secs(10)
        {
            let last = format!("{:?}", self.last)
                .chars()
                .take(300)
                .collect::<String>();
            panic!(
                "x11_image_paste: case {} never answered as expected; last answer: {last}",
                self.case
            );
        }
        // Give the new owner a moment before asking.
        if !self.asked && self.case_started.elapsed() > Duration::from_millis(200) {
            self.asked = true;
            platform.window(self.window.unwrap()).unwrap().read_paste();
        }
    }
}

/// Wakes the app every 100 ms.
fn tick(waker: Waker) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(100));
            waker.wake();
        }
    });
}

fn app() {
    let (offers, receive) = channel();
    std::thread::spawn(move || own_clipboard(receive));
    let now = Instant::now();
    neno_platform::run(Test {
        cases: cases(),
        case: 0,
        offers,
        window: None,
        asked: false,
        last: None,
        started: now,
        case_started: now,
    })
    .expect("run the event loop");
}

/// Plays a screenshot tool: owns `CLIPBOARD` with each offer it is sent
/// and answers what is asked of it.
fn own_clipboard(offers: Receiver<Offer>) {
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
    let clipboard = atom("CLIPBOARD");
    let targets = atom("TARGETS");
    let new_owner = || {
        let owner = conn.generate_id().unwrap();
        conn.create_window(
            0,
            owner,
            screen.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new(),
        )
        .unwrap();
        owner
    };
    let mut offer: Vec<(Atom, Vec<u8>)> = Vec::new();
    loop {
        match offers.try_recv() {
            Ok(next) => {
                offer = next
                    .into_iter()
                    .map(|(name, data)| (atom(name), data))
                    .collect();
                // A new owner each time (as a new program copying), so
                // winit asks for TARGETS again.
                conn.set_selection_owner(new_owner(), clipboard, x11rb::CURRENT_TIME)
                    .unwrap();
                conn.flush().unwrap();
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => return,
        }
        let Some(event) = conn.poll_for_event().unwrap() else {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        let XEvent::SelectionRequest(request) = event else {
            continue;
        };
        let property = if request.target == targets {
            let mut list = vec![targets];
            list.extend(offer.iter().map(|(atom, _)| *atom));
            conn.change_property32(
                PropMode::REPLACE,
                request.requestor,
                request.property,
                AtomEnum::ATOM,
                &list,
            )
            .unwrap();
            request.property
        } else if let Some((target, data)) = offer.iter().find(|(atom, _)| *atom == request.target)
        {
            conn.change_property8(
                PropMode::REPLACE,
                request.requestor,
                request.property,
                *target,
                data,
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
}
