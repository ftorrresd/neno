//! The user's side of the X server: a private Xvfb, XTEST keys and
//! pointer, screenshots, an XDND drag source (a file manager) and a
//! `CLIPBOARD` owner (a screenshot tool).

use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use neno_render::Frame;
use x11rb::connection::Connection as _;
use x11rb::protocol::Event as XEvent;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux,
    EventMask, ImageFormat, InputFocus, MapState, PropMode, SELECTION_NOTIFY_EVENT,
    SelectionNotifyEvent, StackMode, Window, WindowClass,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::{DefaultStream, RustConnection};
use x11rb::wrapper::ConnectionExt as _;

pub const WIDTH: u16 = 1280;
pub const HEIGHT: u16 = 800;

/// A private Xvfb (no TCP), with a black root window.
pub struct Xvfb {
    server: Child,
    pub display: String,
}

impl Xvfb {
    pub fn start() -> Xvfb {
        let xvfb = find("Xvfb").expect("walkthrough: needs Xvfb");
        let first = 600 + std::process::id() % 300;
        for number in first..first + 50 {
            let display = format!(":{number}");
            let mut server = Command::new(&xvfb)
                .arg(&display)
                .args(["-nolisten", "tcp", "-noreset", "-br"])
                .args(["-screen", "0", &format!("{WIDTH}x{HEIGHT}x24")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start Xvfb");
            for _ in 0..50 {
                if server.try_wait().unwrap().is_some() {
                    break;
                }
                if x11_socket(&display).is_some() {
                    return Xvfb { server, display };
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = server.kill();
            let _ = server.wait();
        }
        panic!("walkthrough: Xvfb didn't start");
    }
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

fn x11_socket(display: &str) -> Option<UnixStream> {
    let path = format!("/tmp/.X11-unix/X{}", display.trim_start_matches(':'));
    let addr = SocketAddr::from_abstract_name(&path).ok()?;
    UnixStream::connect_addr(&addr)
        .or_else(|_| UnixStream::connect(&path))
        .ok()
}

pub fn connect(display: &str) -> RustConnection {
    let stream = x11_socket(display).expect("connect to Xvfb");
    let (stream, _) = DefaultStream::from_unix_stream(stream).unwrap();
    RustConnection::connect_to_stream(stream, 0).expect("an X connection")
}

pub fn find(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|p| p.is_file())
}

/// A top-level window: its title and where it is.
#[derive(Clone, Debug)]
pub struct TopLevel {
    pub id: Window,
    pub title: String,
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
}

/// The user at the keyboard and the mouse.
pub struct User {
    conn: RustConnection,
    root: Window,
    /// keysym → (keycode, with Shift)
    keys: Vec<(u32, u8, bool)>,
    display: String,
}

// X keysyms.
pub const RETURN: u32 = 0xff0d;
pub const ESCAPE: u32 = 0xff1b;
pub const TAB: u32 = 0xff09;
pub const BACKSPACE: u32 = 0xff08;
pub const DOWN: u32 = 0xff54;
pub const LEFT: u32 = 0xff51;
pub const RIGHT: u32 = 0xff53;
pub const PAGE_UP: u32 = 0xff55;
pub const PAGE_DOWN: u32 = 0xff56;
const SHIFT_L: u32 = 0xffe1;
const CONTROL_L: u32 = 0xffe3;
const ALT_L: u32 = 0xffe9;

impl User {
    pub fn new(display: &str) -> User {
        let conn = connect(display);
        let setup = conn.setup();
        let root = setup.roots[0].root;
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let mapping = conn
            .get_keyboard_mapping(min, max - min + 1)
            .unwrap()
            .reply()
            .unwrap();
        let per = mapping.keysyms_per_keycode as usize;
        let mut keys = Vec::new();
        for (i, syms) in mapping.keysyms.chunks(per).enumerate() {
            let code = min + i as u8;
            for (column, &sym) in syms.iter().take(2).enumerate() {
                if sym != 0 && !keys.iter().any(|&(s, _, _)| s == sym) {
                    keys.push((sym, code, column == 1));
                }
            }
        }
        User {
            conn,
            root,
            keys,
            display: display.to_owned(),
        }
    }

    pub fn display(&self) -> &str {
        &self.display
    }

    fn code(&self, keysym: u32) -> (u8, bool) {
        self.keys
            .iter()
            .find(|&&(s, _, _)| s == keysym)
            .map(|&(_, code, shift)| (code, shift))
            .unwrap_or_else(|| panic!("no key for keysym {keysym:#x}"))
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) {
        self.conn
            .xtest_fake_input(kind, detail, 0, self.root, x, y, 0)
            .unwrap();
        self.conn.flush().unwrap();
    }

    fn press(&self, code: u8) {
        self.fake(2, code, 0, 0);
    }

    fn release(&self, code: u8) {
        self.fake(3, code, 0, 0);
    }

    /// Presses `keysym` with the modifiers `combo` names (`ctrl`, `shift`,
    /// `alt`), as a person would.
    pub fn key_with(&self, mods: &[&str], keysym: u32) {
        let mut held = Vec::new();
        for m in mods {
            let sym = match *m {
                "ctrl" => CONTROL_L,
                "shift" => SHIFT_L,
                "alt" => ALT_L,
                other => panic!("modifier {other}"),
            };
            let (code, _) = self.code(sym);
            self.press(code);
            held.push(code);
        }
        let (code, needs_shift) = self.code(keysym);
        let shift = self.code(SHIFT_L).0;
        let add_shift = needs_shift && !held.contains(&shift);
        if add_shift {
            self.press(shift);
        }
        self.press(code);
        std::thread::sleep(Duration::from_millis(15));
        self.release(code);
        if add_shift {
            self.release(shift);
        }
        for code in held.into_iter().rev() {
            self.release(code);
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    pub fn key(&self, keysym: u32) {
        self.key_with(&[], keysym);
    }

    /// `Ctrl+Shift+<letter>`.
    pub fn ctrl_shift(&self, letter: char) {
        self.key_with(&["ctrl", "shift"], letter.to_ascii_lowercase() as u32);
    }

    /// Types ASCII text; `\n` is Return, `\t` is Tab.
    pub fn type_text(&self, text: &str) {
        for c in text.chars() {
            let sym = match c {
                '\n' => RETURN,
                '\t' => TAB,
                c if (' '..='~').contains(&c) => c as u32,
                other => panic!("can't type {other:?}"),
            };
            self.key(sym);
        }
    }

    pub fn hold_shift(&self, down: bool) {
        let (code, _) = self.code(SHIFT_L);
        if down {
            self.press(code)
        } else {
            self.release(code)
        }
    }

    pub fn move_to(&self, x: i16, y: i16) {
        self.fake(6, 0, x, y);
        std::thread::sleep(Duration::from_millis(30));
    }

    pub fn click(&self, x: i16, y: i16) {
        self.move_to(x, y);
        self.fake(4, 1, 0, 0);
        std::thread::sleep(Duration::from_millis(30));
        self.fake(5, 1, 0, 0);
        std::thread::sleep(Duration::from_millis(60));
    }

    /// Presses the left button at `from`, moves to `to` and lets go.
    pub fn drag(&self, from: (i16, i16), to: (i16, i16)) {
        self.move_to(from.0, from.1);
        self.fake(4, 1, 0, 0);
        std::thread::sleep(Duration::from_millis(50));
        for i in 1..=8 {
            let x = from.0 + (to.0 - from.0) * i / 8;
            let y = from.1 + (to.1 - from.1) * i / 8;
            self.move_to(x, y);
        }
        self.fake(5, 1, 0, 0);
        std::thread::sleep(Duration::from_millis(60));
    }

    /// The mapped top-level windows, bottom to top.
    pub fn windows(&self) -> Vec<TopLevel> {
        let Ok(tree) = self.conn.query_tree(self.root).unwrap().reply() else {
            return Vec::new();
        };
        let net_name = self.atom("_NET_WM_NAME");
        tree.children
            .iter()
            .filter_map(|&id| {
                let attrs = self.conn.get_window_attributes(id).ok()?.reply().ok()?;
                if attrs.map_state != MapState::VIEWABLE || attrs.override_redirect {
                    return None;
                }
                let geometry = self.conn.get_geometry(id).ok()?.reply().ok()?;
                if geometry.width <= 1 {
                    return None;
                }
                let title = self
                    .conn
                    .get_property(false, id, net_name, AtomEnum::ANY, 0, 1024)
                    .ok()?
                    .reply()
                    .ok()
                    .map(|p| String::from_utf8_lossy(&p.value).into_owned())
                    .unwrap_or_default();
                Some(TopLevel {
                    id,
                    title,
                    x: geometry.x,
                    y: geometry.y,
                    width: geometry.width,
                    height: geometry.height,
                })
            })
            .collect()
    }

    pub fn atom(&self, name: &str) -> Atom {
        self.conn
            .intern_atom(false, name.as_bytes())
            .unwrap()
            .reply()
            .unwrap()
            .atom
    }

    /// Raises `window` and gives it the keyboard (no window manager does).
    pub fn focus(&self, window: Window) {
        let _ = self.conn.configure_window(
            window,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        );
        let _ = self
            .conn
            .set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME);
        self.conn.flush().unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }

    /// Moves `window` to the screen's top-left corner, so windows
    /// opened one after another don't cover each other's corners oddly.
    pub fn place(&self, window: Window, x: i32, y: i32) {
        let _ = self
            .conn
            .configure_window(window, &ConfigureWindowAux::new().x(x).y(y));
        self.conn.flush().unwrap();
    }

    /// The whole screen.
    pub fn screenshot(&self, path: &Path) {
        let image = self
            .conn
            .get_image(ImageFormat::Z_PIXMAP, self.root, 0, 0, WIDTH, HEIGHT, !0)
            .unwrap()
            .reply()
            .expect("GetImage");
        let pixels: Vec<u32> = image
            .data
            .chunks_exact(4)
            .map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]]) & 0x00ff_ffff)
            .collect();
        let frame = Frame::from_pixels(WIDTH as u32, HEIGHT as u32, pixels);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).unwrap();
        }
        neno_render::golden::write_png(path, &frame).expect("write the screenshot");
    }

    /// Drags files onto `target` at (`x`, `y`) in it, as a file manager
    /// does over XDND, holding Shift if asked. Returns what happened.
    pub fn drop_files(
        &self,
        target: Window,
        at: (i16, i16),
        paths: &[&Path],
        shift: bool,
    ) -> Result<(), String> {
        let conn = connect(&self.display);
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
        let uris: String = paths
            .iter()
            .map(|p| format!("file://{}\r\n", p.display()))
            .collect();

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
        let version = conn
            .get_property(false, target, aware, AtomEnum::ATOM, 0, 1)
            .unwrap()
            .reply()
            .unwrap()
            .value32()
            .and_then(|mut v| v.next())
            .ok_or("the window isn't XdndAware")?
            .min(5);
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
        let (x, y) = ((origin.dst_x + at.0) as u32, (origin.dst_y + at.1) as u32);
        // The pointer is where the drop is, as in a real drag.
        self.move_to(x as i16, y as i16);
        if shift {
            self.hold_shift(true);
            std::thread::sleep(Duration::from_millis(100));
        }
        send(enter, [source, version << 24, uri_list, 0, 0]);
        send(position, [source, 0, (x << 16) | y, 0, copy]);
        let mut result = Err("never accepted".to_owned());
        let mut sent_drop = false;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let Some(event) = conn.poll_for_event().unwrap() else {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            };
            match event {
                XEvent::ClientMessage(message) if message.type_ == status => {
                    let accepted = message.data.as_data32()[1] & 1 == 1;
                    if !accepted {
                        send(leave, [source, 0, 0, 0, 0]);
                        result = Err("the window refused the drop".to_owned());
                        break;
                    }
                    if !sent_drop {
                        sent_drop = true;
                        send(dropped, [source, 0, 0, 0, 0]);
                    }
                }
                XEvent::ClientMessage(message) if message.type_ == finished => {
                    result = Ok(());
                    break;
                }
                XEvent::SelectionRequest(request) => {
                    let property = if request.target == uri_list {
                        conn.change_property8(
                            PropMode::REPLACE,
                            request.requestor,
                            request.property,
                            uri_list,
                            uris.as_bytes(),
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
                _ => {}
            }
        }
        if shift {
            std::thread::sleep(Duration::from_millis(200));
            self.hold_shift(false);
        }
        let _ = conn.destroy_window(source);
        let _ = conn.flush();
        result
    }
}

/// What the clipboard offers: (MIME type or X target, data) pairs.
pub type Offer = Vec<(&'static str, Vec<u8>)>;

/// Another program that owns `CLIPBOARD` and serves what it is given.
pub struct ClipboardOwner {
    offers: Sender<Offer>,
}

impl ClipboardOwner {
    pub fn start(display: &str) -> ClipboardOwner {
        let (offers, receiver) = channel();
        let display = display.to_owned();
        std::thread::spawn(move || own_clipboard(&display, receiver));
        ClipboardOwner { offers }
    }

    /// Copies `offer`, as a program does.
    pub fn copy(&self, offer: Offer) {
        self.offers.send(offer).unwrap();
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn own_clipboard(display: &str, offers: Receiver<Offer>) {
    let conn = connect(display);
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
