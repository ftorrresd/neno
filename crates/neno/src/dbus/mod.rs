//! Just enough D-Bus to show desktop notifications, spoken natively: the
//! Client links no D-Bus library (spec: runtime dependency contract).
//!
//! - Addresses: `DBUS_SESSION_BUS_ADDRESS` (`unix:path=…` and
//!   `unix:abstract=…`, `%`-escapes, the first usable entry), else
//!   `$XDG_RUNTIME_DIR/bus`.
//! - Authentication: `EXTERNAL` with the process's user ID (no file
//!   descriptor passing).
//! - Messages: the little-endian wire format of the D-Bus specification
//!   (we send little-endian; we read either), with the types the
//!   notification calls need: `y b u i s o g`, arrays, structs, dict
//!   entries and variants of those.
//! - [`Bus::call`] sends a method call and waits for its reply (a method
//!   return or an error), skipping signals and other traffic.
//!
//! [`notify`] and [`capabilities`] are the calls of the Desktop
//! Notifications Specification (`org.freedesktop.Notifications`).

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::time::Duration;

/// The most bytes of a message we accept (the bus allows 128 MiB; the
/// replies we read are tiny).
const MAX_MESSAGE_LEN: usize = 1 << 20;

/// How long a reply may take.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// The kinds of message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    MethodCall = 1,
    MethodReturn = 2,
    Error = 3,
    Signal = 4,
}

/// One message: its header and its body (marshalled, in `big_endian`
/// order when read from a big-endian sender).
#[derive(Clone, Debug, Default)]
pub(crate) struct Message {
    pub kind: Option<Kind>,
    pub flags: u8,
    pub serial: u32,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error_name: Option<String>,
    pub reply_serial: Option<u32>,
    pub destination: Option<String>,
    pub sender: Option<String>,
    pub signature: String,
    pub body: Vec<u8>,
    pub big_endian: bool,
}

impl Message {
    /// A method call (the serial is set when it is sent).
    pub fn method_call(destination: &str, path: &str, interface: &str, member: &str) -> Message {
        Message {
            kind: Some(Kind::MethodCall),
            path: Some(path.to_owned()),
            interface: Some(interface.to_owned()),
            member: Some(member.to_owned()),
            destination: Some(destination.to_owned()),
            ..Message::default()
        }
    }

    #[cfg(test)]
    /// The reply to `call`, with `body` of type `signature`.
    pub fn method_return(call: &Message, signature: &str, body: Vec<u8>) -> Message {
        Message {
            kind: Some(Kind::MethodReturn),
            reply_serial: Some(call.serial),
            destination: call.sender.clone(),
            signature: signature.to_owned(),
            body,
            ..Message::default()
        }
    }

    /// The same message with a body of type `signature`.
    pub fn with_body(mut self, signature: &str, body: Vec<u8>) -> Message {
        self.signature = signature.to_owned();
        self.body = body;
        self
    }

    /// A reader of the body.
    pub fn reader(&self) -> Reader<'_> {
        Reader::new(&self.body, self.big_endian)
    }

    /// The message on the wire (little-endian).
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.u8(b'l');
        w.u8(self.kind.map_or(0, |kind| kind as u8));
        w.u8(self.flags);
        w.u8(1);
        w.u32(self.body.len() as u32);
        w.u32(self.serial);
        w.array(8, |w| {
            let field = |w: &mut Writer, code: u8, sig: &str, value: &dyn Fn(&mut Writer)| {
                w.pad(8);
                w.u8(code);
                w.signature(sig);
                value(w);
            };
            if let Some(path) = &self.path {
                field(w, 1, "o", &|w| w.string(path));
            }
            if let Some(interface) = &self.interface {
                field(w, 2, "s", &|w| w.string(interface));
            }
            if let Some(member) = &self.member {
                field(w, 3, "s", &|w| w.string(member));
            }
            if let Some(name) = &self.error_name {
                field(w, 4, "s", &|w| w.string(name));
            }
            if let Some(serial) = self.reply_serial {
                field(w, 5, "u", &|w| w.u32(serial));
            }
            if let Some(destination) = &self.destination {
                field(w, 6, "s", &|w| w.string(destination));
            }
            if let Some(sender) = &self.sender {
                field(w, 7, "s", &|w| w.string(sender));
            }
            if !self.signature.is_empty() {
                field(w, 8, "g", &|w| w.signature(&self.signature));
            }
        });
        w.pad(8);
        let mut bytes = w.into_bytes();
        bytes.extend_from_slice(&self.body);
        bytes
    }

    /// Reads one message from `stream`.
    pub fn read(stream: &mut impl Read) -> io::Result<Message> {
        let mut fixed = [0u8; 16];
        stream.read_exact(&mut fixed)?;
        let big_endian = match fixed[0] {
            b'l' => false,
            b'B' => true,
            _ => return Err(invalid("not a D-Bus message")),
        };
        let number = |at: usize| {
            let bytes = [fixed[at], fixed[at + 1], fixed[at + 2], fixed[at + 3]];
            if big_endian {
                u32::from_be_bytes(bytes)
            } else {
                u32::from_le_bytes(bytes)
            }
        };
        let (body_len, fields_len) = (number(4) as usize, number(12) as usize);
        let header_len = (16 + fields_len).next_multiple_of(8);
        if header_len + body_len > MAX_MESSAGE_LEN {
            return Err(invalid("a D-Bus message too large"));
        }
        let mut bytes = fixed.to_vec();
        bytes.resize(header_len + body_len, 0);
        stream.read_exact(&mut bytes[16..])?;
        let mut message = Message {
            kind: match fixed[1] {
                1 => Some(Kind::MethodCall),
                2 => Some(Kind::MethodReturn),
                3 => Some(Kind::Error),
                4 => Some(Kind::Signal),
                _ => None,
            },
            flags: fixed[2],
            serial: number(8),
            big_endian,
            body: bytes[header_len..].to_vec(),
            ..Message::default()
        };
        let mut r = Reader::new(&bytes[..16 + fields_len], big_endian);
        r.pos = 16;
        while r.pos < 16 + fields_len {
            r.align(8)?;
            let code = r.u8()?;
            let sig = r.signature()?;
            match (code, sig.as_str()) {
                (1, "o") => message.path = Some(r.string()?),
                (2, "s") => message.interface = Some(r.string()?),
                (3, "s") => message.member = Some(r.string()?),
                (4, "s") => message.error_name = Some(r.string()?),
                (5, "u") => message.reply_serial = Some(r.u32()?),
                (6, "s") => message.destination = Some(r.string()?),
                (7, "s") => message.sender = Some(r.string()?),
                (8, "g") => message.signature = r.signature()?,
                // Unknown fields are skipped.
                (_, "s" | "o") => {
                    r.string()?;
                }
                (_, "g") => {
                    r.signature()?;
                }
                (_, "u" | "i") => {
                    r.u32()?;
                }
                (_, "y") => {
                    r.u8()?;
                }
                _ => return Err(invalid("a D-Bus header field of an unknown type")),
            }
        }
        Ok(message)
    }
}

/// Marshals values, aligned as they would be from the start of a message
/// (a body starts at an offset that is a multiple of 8).
#[derive(Default)]
pub(crate) struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn pad(&mut self, align: usize) {
        while !self.bytes.len().is_multiple_of(align) {
            self.bytes.push(0);
        }
    }

    pub fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    pub fn u32(&mut self, value: u32) {
        self.pad(4);
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn i32(&mut self, value: i32) {
        self.pad(4);
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    /// A string or an object path (D-Bus strings hold no NUL; one would
    /// end it early on the other side, so NULs are dropped).
    pub fn string(&mut self, value: &str) {
        let value: Vec<u8> = value.bytes().filter(|&b| b != 0).collect();
        self.u32(value.len() as u32);
        self.bytes.extend_from_slice(&value);
        self.bytes.push(0);
    }

    pub fn signature(&mut self, value: &str) {
        self.bytes.push(value.len() as u8);
        self.bytes.extend_from_slice(value.as_bytes());
        self.bytes.push(0);
    }

    /// An array whose elements align to `align` (8 for structs and dict
    /// entries), written by `elements`.
    pub fn array(&mut self, align: usize, elements: impl FnOnce(&mut Writer)) {
        self.u32(0);
        let length_at = self.bytes.len() - 4;
        self.pad(align);
        let start = self.bytes.len();
        elements(self);
        let len = (self.bytes.len() - start) as u32;
        self.bytes[length_at..length_at + 4].copy_from_slice(&len.to_le_bytes());
    }

    /// A string variant.
    pub fn variant_string(&mut self, value: &str) {
        self.signature("s");
        self.string(value);
    }

    /// A byte variant.
    pub fn variant_u8(&mut self, value: u8) {
        self.signature("y");
        self.u8(value);
    }
}

/// Unmarshals values from a body.
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    big_endian: bool,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8], big_endian: bool) -> Reader<'a> {
        Reader {
            bytes,
            pos: 0,
            big_endian,
        }
    }

    pub fn align(&mut self, align: usize) -> io::Result<()> {
        let next = self.pos.next_multiple_of(align);
        if next > self.bytes.len() {
            return Err(short());
        }
        self.pos = next;
        Ok(())
    }

    fn take(&mut self, len: usize) -> io::Result<&'a [u8]> {
        let end = self.pos.checked_add(len).ok_or_else(short)?;
        let taken = self.bytes.get(self.pos..end).ok_or_else(short)?;
        self.pos = end;
        Ok(taken)
    }

    pub fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn u32(&mut self) -> io::Result<u32> {
        self.align(4)?;
        let bytes: [u8; 4] = self.take(4)?.try_into().map_err(|_| short())?;
        Ok(if self.big_endian {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    }

    #[cfg(test)]
    pub fn i32(&mut self) -> io::Result<i32> {
        Ok(self.u32()? as i32)
    }

    pub fn string(&mut self) -> io::Result<String> {
        let len = self.u32()? as usize;
        let text = self.take(len)?;
        self.take(1)?;
        String::from_utf8(text.to_vec()).map_err(|_| invalid("a D-Bus string isn't UTF-8"))
    }

    pub fn signature(&mut self) -> io::Result<String> {
        let len = usize::from(self.u8()?);
        let text = self.take(len)?;
        self.take(1)?;
        String::from_utf8(text.to_vec()).map_err(|_| invalid("a D-Bus signature isn't ASCII"))
    }

    /// An array: calls `element` for each element (aligned to `align`).
    pub fn array(
        &mut self,
        align: usize,
        mut element: impl FnMut(&mut Reader<'a>) -> io::Result<()>,
    ) -> io::Result<()> {
        let len = self.u32()? as usize;
        self.align(align)?;
        let end = self.pos.checked_add(len).ok_or_else(short)?;
        if end > self.bytes.len() {
            return Err(short());
        }
        while self.pos < end {
            element(self)?;
        }
        Ok(())
    }

    #[cfg(test)]
    /// A variant holding a string or a byte, as text (other types are an
    /// error).
    pub fn variant(&mut self) -> io::Result<String> {
        match self.signature()?.as_str() {
            "s" | "o" => self.string(),
            "y" => Ok(self.u8()?.to_string()),
            "b" | "u" => Ok(self.u32()?.to_string()),
            "i" => Ok(self.i32()?.to_string()),
            _ => Err(invalid("a D-Bus variant of a type neno doesn't read")),
        }
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn short() -> io::Error {
    invalid("a D-Bus message ends early")
}

/// Where the session bus is: `DBUS_SESSION_BUS_ADDRESS`, else
/// `$XDG_RUNTIME_DIR/bus`.
pub(crate) fn session_bus_address() -> Option<String> {
    std::env::var("DBUS_SESSION_BUS_ADDRESS")
        .ok()
        .filter(|address| !address.is_empty())
        .or_else(|| {
            let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
            let path = std::path::Path::new(&runtime).join("bus");
            path.exists()
                .then(|| format!("unix:path={}", path.to_string_lossy()))
        })
}

/// The socket addresses a D-Bus address names, in order (entries of other
/// transports are skipped).
pub(crate) fn socket_addresses(address: &str) -> Vec<SocketAddr> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::ffi::OsStrExt;
    let mut found = Vec::new();
    for entry in address.split(';') {
        let Some(keys) = entry.strip_prefix("unix:") else {
            continue;
        };
        for pair in keys.split(',') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            let Some(value) = unescape(value) else {
                continue;
            };
            let addr = match key {
                "path" => SocketAddr::from_pathname(std::ffi::OsStr::from_bytes(&value)),
                "abstract" => SocketAddr::from_abstract_name(&value),
                _ => continue,
            };
            if let Ok(addr) = addr {
                found.push(addr);
            }
        }
    }
    found
}

/// A D-Bus address value with its `%xx` escapes decoded.
fn unescape(value: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        if b == b'%' {
            let hex = std::str::from_utf8(tail.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(b);
            rest = tail;
        }
    }
    Some(bytes)
}

/// A connection to a message bus.
pub(crate) struct Bus {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    serial: u32,
    /// The bus's name for this connection.
    pub unique_name: String,
}

impl Bus {
    /// Connects to the session bus.
    pub fn session() -> io::Result<Bus> {
        let address = session_bus_address().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no session bus (DBUS_SESSION_BUS_ADDRESS is unset)",
            )
        })?;
        Bus::connect(&address)
    }

    /// Connects to the bus at a D-Bus `address`, authenticates and says
    /// Hello.
    pub fn connect(address: &str) -> io::Result<Bus> {
        let mut last = io::Error::new(
            io::ErrorKind::NotFound,
            format!("no usable unix socket in the D-Bus address {address:?}"),
        );
        for addr in socket_addresses(address) {
            match UnixStream::connect_addr(&addr) {
                Ok(stream) => return Bus::start(stream),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    /// Authenticates over a connected stream and says Hello.
    pub fn start(stream: UnixStream) -> io::Result<Bus> {
        stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
        stream.set_write_timeout(Some(REPLY_TIMEOUT))?;
        let mut writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream);
        let uid = std::fs::metadata("/proc/self")?.uid();
        let hex: String = uid
            .to_string()
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect();
        writer.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
        let mut line = String::new();
        (&mut reader).take(512).read_line(&mut line)?;
        if !line.starts_with("OK ") {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("the bus refused neno: {}", line.trim()),
            ));
        }
        writer.write_all(b"BEGIN\r\n")?;
        let mut bus = Bus {
            reader,
            writer,
            serial: 0,
            unique_name: String::new(),
        };
        let hello = Message::method_call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "Hello",
        );
        let reply = bus.call(hello)?;
        bus.unique_name = reply.reader().string()?;
        Ok(bus)
    }

    /// Sends a message; returns its serial.
    pub fn send(&mut self, mut message: Message) -> io::Result<u32> {
        self.serial = self.serial.wrapping_add(1).max(1);
        message.serial = self.serial;
        self.writer.write_all(&message.encode())?;
        Ok(message.serial)
    }

    /// Reads the next message.
    pub fn receive(&mut self) -> io::Result<Message> {
        Message::read(&mut self.reader)
    }

    /// Sends a method call and waits for its reply. An error reply is an
    /// error, with the error's name and message.
    pub fn call(&mut self, call: Message) -> io::Result<Message> {
        let serial = self.send(call)?;
        loop {
            let message = self.receive()?;
            if message.reply_serial != Some(serial) {
                continue;
            }
            return match message.kind {
                Some(Kind::Error) => {
                    let text = message.reader().string().unwrap_or_default();
                    Err(io::Error::other(format!(
                        "{}: {text}",
                        message.error_name.as_deref().unwrap_or("error")
                    )))
                }
                _ => Ok(message),
            };
        }
    }
}

/// The notification service's name, object and interface.
pub(crate) const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
pub(crate) const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

/// What the notification service can do (`GetCapabilities`), such as
/// `body-markup`.
pub(crate) fn capabilities(bus: &mut Bus) -> io::Result<Vec<String>> {
    let call = Message::method_call(
        NOTIFICATIONS,
        NOTIFICATIONS_PATH,
        NOTIFICATIONS,
        "GetCapabilities",
    );
    let reply = bus.call(call)?;
    let mut reader = reply.reader();
    let mut found = Vec::new();
    reader.array(4, |r| {
        found.push(r.string()?);
        Ok(())
    })?;
    Ok(found)
}

/// A desktop notification, as `Notify` takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notify {
    pub app_name: String,
    /// The notification it replaces (0: none).
    pub replaces_id: u32,
    pub summary: String,
    pub body: String,
}

impl Notify {
    /// The `Notify` call's arguments (`susssasa{sv}i`): no icon and no
    /// actions, normal urgency, the server's own timeout.
    pub fn body(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.string(&self.app_name);
        w.u32(self.replaces_id);
        w.string("");
        w.string(&self.summary);
        w.string(&self.body);
        w.array(4, |_| {});
        w.array(8, |w| {
            w.pad(8);
            w.string("urgency");
            w.variant_u8(1);
            w.pad(8);
            w.string("desktop-entry");
            w.variant_string("neno");
        });
        w.i32(-1);
        w.into_bytes()
    }

    #[cfg(test)]
    /// Reads the `Notify` call's arguments, hints as text (the other side
    /// of [`Notify::body`]).
    pub fn read(message: &Message) -> io::Result<(Notify, Vec<(String, String)>)> {
        let mut r = message.reader();
        let app_name = r.string()?;
        let replaces_id = r.u32()?;
        let _icon = r.string()?;
        let summary = r.string()?;
        let body = r.string()?;
        r.array(4, |r| r.string().map(drop))?;
        let mut hints = Vec::new();
        r.array(8, |r| {
            r.align(8)?;
            let key = r.string()?;
            let value = r.variant()?;
            hints.push((key, value));
            Ok(())
        })?;
        let _timeout = r.i32()?;
        Ok((
            Notify {
                app_name,
                replaces_id,
                summary,
                body,
            },
            hints,
        ))
    }
}

/// Shows a desktop notification; returns its ID.
pub(crate) fn notify(bus: &mut Bus, notification: &Notify) -> io::Result<u32> {
    let call = Message::method_call(NOTIFICATIONS, NOTIFICATIONS_PATH, NOTIFICATIONS, "Notify")
        .with_body("susssasa{sv}i", notification.body());
    bus.call(call)?.reader().u32()
}

/// `text` with `&`, `<` and `>` escaped, for a server that reads markup in
/// bodies.
pub(crate) fn escape_markup(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            _ => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests;
