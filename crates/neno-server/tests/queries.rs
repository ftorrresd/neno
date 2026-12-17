//! Programs in a Session get answers to their terminal queries from the
//! worker (ADR 0006), attached or not. The attacher in Control tells the
//! worker its colours, cell size and light/dark value; nobody on the attach
//! side ever answers. Clipboard writes go to the attacher in Control, and
//! clipboard reads get nothing.
//!
//! A probe program (`programs/query-probe.sh`) runs in the Session, sends
//! each query and records the replies to a file.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::{Sandbox, wait_for};
use neno_proto::control::Control;
use neno_proto::{
    Appearance, Attach, Body, ClipboardContent, ClipboardLocation, ClipboardWrite, Detach,
    Envelope, ErrorCode, Hello, PROTOCOL_REVISION, PresentationFacts, read_frame, write_frame,
};

const PROBE: &str = include_str!("programs/query-probe.sh");

/// What the probe records: query name → reply bytes.
type Replies = BTreeMap<String, String>;

/// The probe, installed in the sandbox's home (the shell's working
/// directory).
fn install_probe(sandbox: &Sandbox) {
    fs::write(sandbox.home.join("query-probe.sh"), PROBE).unwrap();
}

/// The command line that runs the probe, writing to `out` once `go` exists.
fn probe_command(out: &str, go: Option<&str>) -> String {
    format!("bash query-probe.sh {out} {}\n", go.unwrap_or(""))
}

fn wait_for_replies(sandbox: &Sandbox, out: &str) -> Replies {
    let path = sandbox.home.join(out);
    let text = wait_for("the probe's replies", || fs::read_to_string(&path).ok());
    text.lines()
        .map(|line| {
            let (name, reply) = line.split_once('\t').expect("name<TAB>reply");
            (name.to_owned(), reply.to_owned())
        })
        .collect()
}

/// The answers that don't depend on presentation facts or size.
fn assert_fixed_answers(replies: &Replies) {
    assert_eq!(replies["da1"], "\x1b[?62;22c", "{replies:#?}");
    assert_eq!(replies["da2"], "\x1b[>1;0;0c");
    assert_eq!(replies["status"], "\x1b[0n");
    assert_eq!(replies["cursor-position"], "\x1b[5;7R");
    assert_eq!(replies["kitty-keyboard"], "\x1b[?0u");
    assert_eq!(replies["wraparound-mode"], "\x1b[?7;1$y");
    assert_eq!(replies["version"], "\x1bP>|libghostty\x1b\\");
    assert_eq!(replies["clipboard-read"], "", "clipboard reads are refused");
    assert_eq!(replies["leftover"], "", "each query got exactly one reply");
}

/// `rgb:rrrr/gggg/bbbb`, the form colour replies take.
fn xterm_rgb(rgb: u32) -> String {
    let [_, r, g, b] = rgb.to_be_bytes();
    format!("rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}")
}

fn colour_reply(code: &str, rgb: u32) -> String {
    format!("\x1b]{code};{}\x07", xterm_rgb(rgb))
}

/// A Theme unlike the default one: light, with a recognisable palette.
fn light_facts() -> PresentationFacts {
    PresentationFacts {
        background: 0xf0f1f2,
        foreground: 0x101112,
        cursor: 0xff8800,
        palette: (0..256u32)
            .map(|i| (i << 16) | 0x4000 | (255 - i))
            .collect(),
        cell_width: 9,
        cell_height: 18,
        appearance: Appearance::Light as i32,
    }
}

/// A client ID no other Client in this test process uses.
fn new_client_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A Client speaking the protocol over the worker's socket. It reads
/// everything the worker sends in the background and never answers a
/// query.
struct Client {
    stream: UnixStream,
    received: Arc<Mutex<Vec<Envelope>>>,
    next_request: u64,
    control: Control,
}

impl Client {
    /// Connects, says hello and attaches at `cols` × `rows`.
    fn attach(sandbox: &Sandbox, session: &str, cols: u32, rows: u32) -> Client {
        let mut client = Client::connect(sandbox, session);
        client.hello();
        let id = client.request(Body::Attach(Attach {
            session_id: session.to_owned(),
            cols,
            rows,
            ..Attach::default()
        }));
        let reply = client.wait_for("the attach reply", |envelope| {
            envelope.request_id == id && matches!(envelope.body, Some(Body::Attached(_)))
        });
        if let Some(Body::Attached(attached)) = reply.body {
            client.control.attached(&attached);
        }
        client
    }

    fn connect(sandbox: &Sandbox, session: &str) -> Client {
        let stream = UnixStream::connect(sandbox.socket_path(session)).unwrap();
        let received = Arc::new(Mutex::new(Vec::new()));
        let mut reader = stream.try_clone().unwrap();
        let sink = received.clone();
        thread::spawn(move || {
            while let Ok(Some(envelope)) = read_frame(&mut reader) {
                sink.lock().unwrap().push(envelope);
            }
        });
        Client {
            stream,
            received,
            next_request: 1,
            control: Control::new(new_client_id()),
        }
    }

    fn hello(&mut self) {
        let id = self.request(Body::Hello(Hello {
            release_id: "test".to_owned(),
            protocol_revision: PROTOCOL_REVISION,
            ..Hello::default()
        }));
        self.wait_for("hello", |envelope| envelope.request_id == id);
    }

    /// Sends a request and returns its ID.
    fn request(&mut self, body: Body) -> u64 {
        let id = self.next_request;
        self.next_request += 1;
        write_frame(&mut self.stream, &Envelope::request(id, body)).unwrap();
        id
    }

    fn send_facts(&mut self, facts: PresentationFacts) -> u64 {
        self.request(Body::PresentationFacts(facts))
    }

    fn type_text(&mut self, text: &str) {
        let input = Envelope::event(Body::Input(self.control.input(text.as_bytes().to_vec())));
        write_frame(&mut self.stream, &input).unwrap();
    }

    fn detach(mut self) {
        let id = self.request(Body::Detach(Detach {}));
        self.wait_for("the detach reply", |envelope| envelope.request_id == id);
    }

    fn received(&self) -> Vec<Envelope> {
        self.received.lock().unwrap().clone()
    }

    fn wait_for(&self, what: &str, matches: impl Fn(&Envelope) -> bool) -> Envelope {
        wait_for(what, || self.received().into_iter().find(&matches))
    }

    /// Everything the Session's programs wrote while attached.
    fn output(&self) -> Vec<u8> {
        self.received()
            .into_iter()
            .filter_map(|envelope| match envelope.body {
                Some(Body::Output(output)) => Some(output.data),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// Waits until a line of the screen the output draws is `line`.
    fn wait_for_line(&self, what: &str, line: &str) {
        let deadline = Instant::now() + common::TIMEOUT;
        loop {
            let screen = common::screen_of(&self.output());
            if screen.lines().any(|l| l == line) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; the screen:\n{screen}\nreceived: {:?}",
                self.received()
                    .iter()
                    .filter(|e| !matches!(e.body, Some(Body::Output(_))))
                    .collect::<Vec<_>>()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn clipboard_writes(&self) -> Vec<ClipboardWrite> {
        self.received()
            .into_iter()
            .filter_map(|envelope| match envelope.body {
                Some(Body::ClipboardWrite(write)) => Some(write),
                _ => None,
            })
            .collect()
    }

    fn expect_error(&self, request_id: u64, code: ErrorCode) {
        let reply = self.wait_for("an error reply", |envelope| {
            envelope.request_id == request_id
        });
        match reply.body {
            Some(Body::Error(error)) => assert_eq!(error.code(), code, "{}", error.message),
            other => panic!("expected {code:?}, got {other:?}"),
        }
    }
}

fn session_record(sandbox: &Sandbox, session: &str) -> serde_json::Value {
    let machines = sandbox.state_home.join("neno/machines");
    let machine = fs::read_dir(&machines).unwrap().next().unwrap().unwrap();
    let path: PathBuf = machine
        .path()
        .join("sessions")
        .join(session)
        .join("session.json");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn a_program_in_a_session_no_client_ever_configured_gets_the_default_theme() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    install_probe(&sandbox);

    // Start the probe, detach, then let it run with nothing attached.
    let mut attacher = sandbox.attach(&session);
    attacher.type_bytes(probe_command("replies", Some("go")).as_bytes());
    attacher.detach();
    fs::write(sandbox.home.join("go"), "").unwrap();
    let replies = wait_for_replies(&sandbox, "replies");

    assert_fixed_answers(&replies);
    // The Client's default Theme, and a cell size guessed at 8×16 pixels.
    let theme = neno_theme::default_theme();
    let rgb = |c: neno_theme::Rgb| u32::from_be_bytes([0, c.r, c.g, c.b]);
    assert_eq!(
        replies["background"],
        colour_reply("11", rgb(theme.background()))
    );
    assert_eq!(
        replies["foreground"],
        colour_reply("10", rgb(theme.foreground()))
    );
    assert_eq!(
        replies["cursor-colour"],
        colour_reply("12", rgb(theme.cursor()))
    );
    assert_eq!(
        replies["colour-1"],
        colour_reply("4;1", rgb(theme.palette()[1]))
    );
    assert_eq!(
        replies["colour-200"],
        colour_reply("4;200", rgb(theme.palette()[200]))
    );
    assert_eq!(replies["light-or-dark"], "\x1b[?997;1n", "dark");
    assert_eq!(replies["cell-size"], "\x1b[6;16;8t");
    assert_eq!(replies["text-area-pixels"], "\x1b[4;384;640t");
    assert_eq!(replies["text-area-cells"], "\x1b[8;24;80t");
}

#[test]
fn replies_follow_the_facts_of_the_attacher_in_control_attached_and_detached() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    install_probe(&sandbox);

    let mut client = Client::attach(&sandbox, &session, 100, 30);
    client.send_facts(light_facts());
    client.type_text(&probe_command("attached", None));
    let attached = wait_for_replies(&sandbox, "attached");

    assert_fixed_answers(&attached);
    assert_eq!(attached["background"], "\x1b]11;rgb:f0f0/f1f1/f2f2\x07");
    assert_eq!(attached["foreground"], "\x1b]10;rgb:1010/1111/1212\x07");
    assert_eq!(attached["cursor-colour"], "\x1b]12;rgb:ffff/8888/0000\x07");
    assert_eq!(attached["colour-1"], "\x1b]4;1;rgb:0101/4040/fefe\x07");
    assert_eq!(attached["colour-200"], "\x1b]4;200;rgb:c8c8/4040/3737\x07");
    assert_eq!(attached["light-or-dark"], "\x1b[?997;2n", "light");
    assert_eq!(attached["cell-size"], "\x1b[6;18;9t");
    assert_eq!(attached["text-area-pixels"], "\x1b[4;540;900t");
    assert_eq!(attached["text-area-cells"], "\x1b[8;30;100t");
    // The attacher saw the queries go by, and answered none of them.
    let output = client.output();
    assert!(output.windows(3).any(|w| w == b"\x1b[c"), "DA1 reached it");

    // Detached, the last facts still answer, and they are in the Session's
    // metadata.
    client.type_text(&probe_command("detached", Some("go")));
    client.detach();
    fs::write(sandbox.home.join("go"), "").unwrap();
    let detached = wait_for_replies(&sandbox, "detached");

    assert_eq!(detached, attached);
    let record = session_record(&sandbox, &session);
    let presentation = &record["presentation"];
    assert_eq!(presentation["background"], "#f0f1f2", "{record:#}");
    assert_eq!(presentation["foreground"], "#101112");
    assert_eq!(presentation["cursor"], "#ff8800");
    assert_eq!(presentation["palette"][200], "#c84037");
    assert_eq!(presentation["palette"].as_array().unwrap().len(), 256);
    assert_eq!(presentation["cell_width"], 9);
    assert_eq!(presentation["cell_height"], 18);
    assert_eq!(presentation["appearance"], "light");
}

#[test]
fn the_latest_attacher_takes_control_of_the_facts() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    install_probe(&sandbox);
    let mut first = Client::attach(&sandbox, &session, 80, 24);
    first.send_facts(light_facts());

    let mut second = Client::attach(&sandbox, &session, 80, 24);
    let dark = PresentationFacts {
        background: 0x000000,
        appearance: Appearance::Dark as i32,
        ..light_facts()
    };
    second.send_facts(dark);
    // The first attacher no longer holds Control.
    let refused = first.send_facts(light_facts());
    first.expect_error(refused, ErrorCode::NotInControl);
    second.type_text(&probe_command("replies", None));
    let replies = wait_for_replies(&sandbox, "replies");

    assert_eq!(replies["background"], "\x1b]11;rgb:0000/0000/0000\x07");
    assert_eq!(replies["light-or-dark"], "\x1b[?997;1n", "dark");
}

#[test]
fn clipboard_writes_go_to_the_attacher_in_control_only() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let earlier = Client::attach(&sandbox, &session, 80, 24);
    let mut control = Client::attach(&sandbox, &session, 80, 24);

    // "hello" in base64, to the ordinary clipboard.
    control.type_text("printf '\\033]52;c;aGVsbG8=\\a'; echo copy-done\n");

    let write = wait_for("a clipboard write", || {
        control.clipboard_writes().into_iter().next()
    });
    assert_eq!(write.location(), ClipboardLocation::Standard);
    assert_eq!(
        write.contents,
        [ClipboardContent {
            mime: "text/plain".to_owned(),
            data: b"hello".to_vec(),
        }]
    );
    earlier.wait_for_line("the echo after the write", "copy-done");
    assert!(earlier.clipboard_writes().is_empty());
}

#[test]
fn a_program_that_asked_hears_when_the_colours_change() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    fs::write(
        sandbox.home.join("watch.sh"),
        "stty raw -echo\n\
         printf '\\033[?2031h'\n\
         touch ready\n\
         IFS= read -r -s -d n -t 10 report\n\
         stty sane\n\
         printf '%s' \"$report\" > report.part && mv report.part report\n",
    )
    .unwrap();
    let mut client = Client::attach(&sandbox, &session, 80, 24);
    client.type_text("bash watch.sh\n");
    wait_for("the program to ask for reports", || {
        sandbox.home.join("ready").exists().then_some(())
    });

    client.send_facts(light_facts());

    let report = wait_for("the colour-scheme report", || {
        fs::read_to_string(sandbox.home.join("report")).ok()
    });
    assert_eq!(report, "\x1b[?997;2");
}

#[test]
fn presentation_facts_are_checked() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();

    let mut unattached = Client::connect(&sandbox, &session);
    unattached.hello();
    let early = unattached.send_facts(light_facts());
    unattached.expect_error(early, ErrorCode::UnexpectedMessage);

    let mut client = Client::attach(&sandbox, &session, 80, 24);
    let invalid = [
        PresentationFacts {
            palette: vec![0; 255],
            ..light_facts()
        },
        PresentationFacts {
            background: 0x0100_0000,
            ..light_facts()
        },
        PresentationFacts {
            cell_width: 0,
            ..light_facts()
        },
        PresentationFacts {
            appearance: Appearance::Unspecified as i32,
            ..light_facts()
        },
    ];
    for facts in invalid {
        let id = client.send_facts(facts);
        client.expect_error(id, ErrorCode::InvalidArgument);
    }
    // The connection is still usable.
    client.type_text("echo still-here\n");
    client.wait_for_line("the shell", "still-here");
}

#[test]
fn the_debug_attach_keeps_queries_from_the_terminal_it_runs_in() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    install_probe(&sandbox);
    let mut attacher = sandbox.attach(&session);

    attacher.type_bytes(probe_command("replies", None).as_bytes());
    let replies = wait_for_replies(&sandbox, "replies");
    attacher.type_bytes(b"echo probe-finished\n");
    attacher.wait_for_line("the probe to finish", |line| line == "probe-finished");

    assert_fixed_answers(&replies);
    // The terminal showing the attach command never sees a query, so it
    // can't send a second answer into the Session.
    let shown = attacher.stdout.bytes();
    let queries: [&[u8]; 11] = [
        b"\x1b[c",
        b"\x1b[>c",
        b"\x1b[6n",
        b"\x1b[?996n",
        b"\x1b]11;?",
        b"\x1b]4;1;?",
        b"\x1b[16t",
        b"\x1b[?u",
        b"\x1b[?7$p",
        b"\x1b[>q",
        b"\x1b]52;c;?",
    ];
    for query in queries {
        assert!(
            !shown.windows(query.len()).any(|w| w == query),
            "{:?} reached the attach command's terminal",
            String::from_utf8_lossy(query)
        );
    }
    // Everything else still does, such as the probe's cursor movement.
    assert!(shown.windows(6).any(|w| w == b"\x1b[5;7H"));
}
