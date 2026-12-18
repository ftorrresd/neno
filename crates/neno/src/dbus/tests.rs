use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;

use super::*;

#[test]
fn a_hello_call_is_laid_out_as_the_specification_says() {
    let mut hello = Message::method_call(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "Hello",
    );
    hello.serial = 1;
    let bytes = hello.encode();

    // Fixed header: little-endian, method call, no flags, version 1, no
    // body, serial 1, then 109 bytes of header fields.
    assert_eq!(&bytes[..16], b"l\x01\x00\x01\0\0\0\0\x01\0\0\0\x6d\0\0\0");
    // PATH (1, 'o') at 16: the string's length at 20, its text at 24.
    assert_eq!(&bytes[16..24], b"\x01\x01o\0\x15\0\0\0");
    assert_eq!(&bytes[24..46], b"/org/freedesktop/DBus\0");
    // INTERFACE (2, 's') aligned to 48.
    assert_eq!(&bytes[46..56], b"\0\0\x02\x01s\0\x14\0\0\0");
    assert_eq!(&bytes[56..77], b"org.freedesktop.DBus\0");
    // MEMBER (3, 's') at 80.
    assert_eq!(&bytes[77..94], b"\0\0\0\x03\x01s\0\x05\0\0\0Hello\0");
    // DESTINATION (6, 's') at 96, and padding to 128 (no body).
    assert_eq!(&bytes[94..104], b"\0\0\x06\x01s\0\x14\0\0\0");
    assert_eq!(&bytes[104..125], b"org.freedesktop.DBus\0");
    assert_eq!(bytes.len(), 128);
}

#[test]
fn addresses_take_paths_abstract_names_and_escapes() {
    let found = socket_addresses(
        "tcp:host=localhost,port=1;unix:path=/run/user/1000/b%75s;unix:abstract=/tmp/dbus-x,guid=1",
    );
    assert_eq!(found.len(), 2);
    assert_eq!(
        found[0].as_pathname(),
        Some(std::path::Path::new("/run/user/1000/bus"))
    );
    use std::os::linux::net::SocketAddrExt;
    assert_eq!(found[1].as_abstract_name(), Some(&b"/tmp/dbus-x"[..]));
    assert!(socket_addresses("unix:path=/x%zz").is_empty());
}

#[test]
fn markup_is_escaped() {
    assert_eq!(
        escape_markup("<b>a & b</b>"),
        "&lt;b&gt;a &amp; b&lt;/b&gt;"
    );
}

/// A `Notify` call's arguments and hints.
type Received = (Notify, Vec<(String, String)>);

/// A bus of one: it authenticates the Client, answers Hello, and plays the
/// notification service, keeping what `Notify` got.
fn fake_bus(socket: &std::path::Path) -> std::thread::JoinHandle<Vec<Received>> {
    let listener = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = Vec::new();
        reader.read_until(b'\n', &mut line).unwrap();
        let uid = std::fs::metadata("/proc/self").unwrap().uid();
        let hex: String = uid
            .to_string()
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(line, format!("\0AUTH EXTERNAL {hex}\r\n").into_bytes());
        writer
            .write_all(b"OK 0123456789abcdef0123456789abcdef\r\n")
            .unwrap();
        line.clear();
        reader.read_until(b'\n', &mut line).unwrap();
        assert_eq!(line, b"BEGIN\r\n");
        let mut got = Vec::new();
        let mut serial = 100;
        while let Ok(mut call) = Message::read(&mut reader) {
            call.sender = Some(":1.9".to_owned());
            let mut w = Writer::default();
            let signature = match call.member.as_deref() {
                Some("Hello") => {
                    w.string(":1.9");
                    "s"
                }
                Some("GetCapabilities") => {
                    w.array(4, |w| {
                        w.string("body");
                        w.string("body-markup");
                    });
                    "as"
                }
                Some("Notify") => {
                    got.push(Notify::read(&call).unwrap());
                    w.u32(41 + got.len() as u32);
                    "u"
                }
                other => panic!("unexpected call {other:?}"),
            };
            // Something else first, as a bus may send (NameAcquired).
            let signal = Message {
                kind: Some(Kind::Signal),
                serial,
                path: Some("/org/freedesktop/DBus".to_owned()),
                interface: Some("org.freedesktop.DBus".to_owned()),
                member: Some("NameAcquired".to_owned()),
                ..Message::default()
            };
            serial += 1;
            let mut body = Writer::default();
            body.string(":1.9");
            let signal = signal.with_body("s", body.into_bytes());
            writer.write_all(&signal.encode()).unwrap();
            let mut reply = Message::method_return(&call, signature, w.into_bytes());
            reply.serial = serial;
            serial += 1;
            writer.write_all(&reply.encode()).unwrap();
        }
        got
    })
}

#[test]
fn notify_goes_through_a_bus_and_returns_the_notifications_id() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("bus");
    let server = fake_bus(&socket);

    let mut bus = Bus::connect(&format!("unix:path={}", socket.display())).unwrap();
    assert_eq!(bus.unique_name, ":1.9");
    assert_eq!(capabilities(&mut bus).unwrap(), ["body", "body-markup"]);
    let shown = Notify {
        app_name: "neno".to_owned(),
        replaces_id: 0,
        summary: "build on lab".to_owned(),
        body: "Agent: Needs your input".to_owned(),
    };
    assert_eq!(notify(&mut bus, &shown).unwrap(), 42);
    drop(bus);

    let got = server.join().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, shown);
    assert_eq!(
        got[0].1,
        [
            ("urgency".to_owned(), "1".to_owned()),
            ("desktop-entry".to_owned(), "neno".to_owned())
        ]
    );
}

/// Against the desktop's real session bus (`NENO_DISPLAY_TESTS=1`): this
/// test owns `org.freedesktop.Notifications` on its own connection (unless
/// a notification service runs, which then shows one notification) and
/// checks what a second connection's `Notify` delivers.
#[test]
fn notify_works_on_the_desktops_session_bus() {
    if std::env::var_os("NENO_DISPLAY_TESTS").is_none_or(|v| v != "1") {
        eprintln!("skipped: set NENO_DISPLAY_TESTS=1");
        return;
    }
    let mut service = Bus::session().expect("the session bus");
    let mut w = Writer::default();
    w.string(NOTIFICATIONS);
    w.u32(4); // DO_NOT_QUEUE
    let request = Message::method_call(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
    )
    .with_body("su", w.into_bytes());
    let owned = service.call(request).unwrap().reader().u32().unwrap() == 1;
    let mut client = Bus::session().unwrap();
    let shown = Notify {
        app_name: "neno".to_owned(),
        replaces_id: 0,
        summary: "neno test".to_owned(),
        body: "A notification from neno's tests".to_owned(),
    };
    if !owned {
        eprintln!("a notification service runs: it shows the notification");
        assert!(notify(&mut client, &shown).unwrap() > 0);
        return;
    }
    let sender = std::thread::spawn(move || notify(&mut client, &shown).map(|id| (id, shown)));
    let call = loop {
        let message = service.receive().unwrap();
        if message.member.as_deref() == Some("Notify") {
            break message;
        }
    };
    let (got, hints) = Notify::read(&call).unwrap();
    let mut w = Writer::default();
    w.u32(7);
    service
        .send(Message::method_return(&call, "u", w.into_bytes()))
        .unwrap();
    let (id, shown) = sender.join().unwrap().unwrap();
    assert_eq!(id, 7);
    assert_eq!(got, shown);
    assert_eq!(hints[0], ("urgency".to_owned(), "1".to_owned()));
}
