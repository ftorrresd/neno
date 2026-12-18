//! Control: one attacher at a time may type into a Session and set its
//! size. The latest attach takes it, everyone else is read-only, and a
//! read-only attacher can take it back.
//!
//! Driven with two debug attach commands in real terminals, as a person
//! would; the fences on input (token, generation, input ID) are checked
//! over the worker's socket.

mod common;

use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use common::tty::Terminal;
use common::{Sandbox, wait_for};
use neno_proto::control::Control;
use neno_proto::{
    Appearance, Attach, Attached, Body, ControlChanged, Envelope, ErrorCode, Hello, Input,
    PROTOCOL_REVISION, PresentationFacts, Resized, TakeControl, read_frame, write_frame,
};

/// The key that takes Control back in a read-only debug attach: Ctrl+].
const TAKE_CONTROL_KEY: u8 = 0x1d;

const READ_ONLY: &str = "is read-only here";
const REFUSED: &str = "[refused:";
const IN_CONTROL: &str = "is here now";

#[test]
fn a_new_attach_takes_control_and_the_previous_holder_becomes_read_only() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut first = Terminal::attach(&sandbox, &session, 80, 24);
    first.type_bytes(b"echo typed-by-first\r");
    first.wait_for_line("the first attacher's command", |l| l == "typed-by-first");

    let mut second = Terminal::attach(&sandbox, &session, 80, 24);

    first.wait_for_notice("the first attacher to hear it is read-only", READ_ONLY, 1);
    first.type_bytes(b"echo from-read-only\r");
    first.wait_for_notice("the first attacher's keys to be refused", REFUSED, 1);
    second.type_bytes(b"echo from-control\r");
    second.wait_for_line("the second attacher's command", |l| l == "from-control");
    // Read-only attachers still see the Session live.
    first.wait_for_line("the second attacher's command", |l| l == "from-control");
    assert!(
        !second.output.text().contains("from-read-only"),
        "the read-only keys reached the shell:\n{}",
        second.output.text()
    );
}

/// Asks the shell for its terminal's size and waits for the answer, which
/// `terminal` shows as `<label> <rows> <cols>`.
fn session_size(terminal: &mut Terminal, label: &str) -> String {
    terminal.type_bytes(format!("echo {label} $(stty size)\r").as_bytes());
    let line = terminal.wait_for_line("the size", |line| {
        line.strip_prefix(label)
            .is_some_and(|rest| rest.split_whitespace().count() == 2)
    });
    line[label.len()..].trim().to_owned()
}

#[test]
fn the_session_size_follows_the_attacher_in_control_and_ctrl_bracket_takes_it_back() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut first = Terminal::attach(&sandbox, &session, 100, 30);
    let mut second = Terminal::attach(&sandbox, &session, 80, 24);
    first.wait_for_notice("the first attacher to hear it is read-only", READ_ONLY, 1);
    assert_eq!(session_size(&mut second, "size-1"), "24 80");

    // The read-only terminal's new size is refused.
    first.resize(120, 40);
    first.wait_for_notice("the read-only resize to be refused", REFUSED, 1);
    assert_eq!(session_size(&mut second, "size-2"), "24 80");

    // Taking Control back brings the Session to this terminal's size.
    first.press(TAKE_CONTROL_KEY);
    first.wait_for_notice("Control to come back", IN_CONTROL, 1);
    second.wait_for_notice("the second attacher to hear it is read-only", READ_ONLY, 1);
    assert_eq!(session_size(&mut first, "size-3"), "40 120");

    // Now the other one is read-only: its resize is refused, its keys too.
    second.resize(90, 20);
    second.wait_for_notice("the second attacher's resize to be refused", REFUSED, 1);
    second.type_bytes(b"echo from-second\r");
    assert_eq!(session_size(&mut first, "size-4"), "40 120");
    assert!(!first.output.text().contains("from-second"));
}

#[test]
fn when_the_holder_detaches_control_passes_back_with_its_size() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut first = Terminal::attach(&sandbox, &session, 100, 30);
    let mut second = Terminal::attach(&sandbox, &session, 80, 24);
    first.wait_for_notice("the first attacher to hear it is read-only", READ_ONLY, 1);

    second.press(common::DETACH_KEY);

    first.wait_for_notice("Control to pass back", IN_CONTROL, 1);
    assert_eq!(session_size(&mut first, "size"), "30 100");
}

/// A Client speaking the protocol over the worker's socket, reading
/// everything the worker sends in the background.
struct Client {
    stream: UnixStream,
    received: Arc<Mutex<Vec<Envelope>>>,
    next_request: u64,
    control: Control,
}

impl Client {
    /// Connects as the Client `client_id`, says hello and attaches at
    /// `cols` × `rows`, naming its computer `name`.
    fn attach(
        sandbox: &Sandbox,
        session: &str,
        client_id: u64,
        name: &str,
        cols: u32,
        rows: u32,
    ) -> Client {
        let mut client = Client::connect(sandbox, session, Control::new(client_id));
        client.attach_again(session, name, cols, rows);
        client
    }

    fn connect(sandbox: &Sandbox, session: &str, control: Control) -> Client {
        let stream = UnixStream::connect(sandbox.socket_path(session)).unwrap();
        let received = Arc::new(Mutex::new(Vec::new()));
        let mut reader = stream.try_clone().unwrap();
        let sink = received.clone();
        thread::spawn(move || {
            while let Ok(Some(envelope)) = read_frame(&mut reader) {
                sink.lock().unwrap().push(envelope);
            }
        });
        let mut client = Client {
            stream,
            received,
            next_request: 1,
            control,
        };
        let hello = client.request(Body::Hello(Hello {
            release_id: "test".to_owned(),
            protocol_revision: PROTOCOL_REVISION,
            ..Hello::default()
        }));
        client.reply(hello);
        client
    }

    fn attach_again(&mut self, session: &str, name: &str, cols: u32, rows: u32) {
        let client_id = self.control.client_id();
        let request = self.request(Body::Attach(Attach {
            session_id: session.to_owned(),
            cols,
            rows,
            client_name: name.to_owned(),
            client_id,
            ..Attach::default()
        }));
        match self.reply(request).body {
            Some(Body::Attached(attached)) => {
                assert_ne!(attached.control_token, 0, "the attach took Control");
                self.control.attached(&attached);
            }
            other => panic!("expected Attached, got {other:?}"),
        }
    }

    /// Attaches again by itself after a dropped link, as the Client
    /// `client_id`, and returns the worker's `Attached`.
    fn resume(&mut self, session: &str, name: &str, cols: u32, rows: u32) -> Attached {
        let client_id = self.control.client_id();
        let request = self.request(Body::Attach(Attach {
            session_id: session.to_owned(),
            cols,
            rows,
            client_name: name.to_owned(),
            client_id,
            resume: true,
            ..Attach::default()
        }));
        match self.reply(request).body {
            Some(Body::Attached(attached)) => {
                self.control.attached(&attached);
                attached
            }
            other => panic!("expected Attached, got {other:?}"),
        }
    }

    /// The connection breaks: whatever was sent may or may not have arrived.
    fn drop_connection(self) -> Control {
        self.stream.shutdown(Shutdown::Both).unwrap();
        let mut control = self.control;
        control.detached();
        control
    }

    fn send(&mut self, envelope: Envelope) {
        write_frame(&mut self.stream, &envelope).unwrap();
    }

    fn request(&mut self, body: Body) -> u64 {
        let request = self.next_request;
        self.next_request += 1;
        self.send(Envelope::request(request, body));
        request
    }

    fn send_input(&mut self, input: Input) {
        self.send(Envelope::event(Body::Input(input)));
    }

    /// Types `text`, with this Client's fences, and returns the input sent.
    fn type_text(&mut self, text: &str) -> Input {
        let input = self.control.input(text.as_bytes().to_vec());
        self.send_input(input.clone());
        input
    }

    fn received(&self) -> Vec<Envelope> {
        self.received.lock().unwrap().clone()
    }

    fn reply(&self, request: u64) -> Envelope {
        wait_for("a reply", || {
            self.received()
                .into_iter()
                .find(|envelope| envelope.request_id == request)
        })
    }

    /// The error codes of refusals of one-way messages, in order.
    fn refusals(&self) -> Vec<ErrorCode> {
        self.received()
            .into_iter()
            .filter(|envelope| envelope.request_id == 0)
            .filter_map(|envelope| match envelope.body {
                Some(Body::Error(error)) => Some(error.code()),
                _ => None,
            })
            .collect()
    }

    /// Waits for the `count`th refusal of a one-way message and returns
    /// every refusal so far.
    fn wait_for_refusals(&self, count: usize) -> Vec<ErrorCode> {
        wait_for("a refusal", || {
            let refusals = self.refusals();
            (refusals.len() >= count).then_some(refusals)
        })
    }

    /// The `ControlChanged` events so far.
    fn control_changes(&self) -> Vec<ControlChanged> {
        self.received()
            .into_iter()
            .filter(|envelope| envelope.request_id == 0)
            .filter_map(|envelope| match envelope.body {
                Some(Body::ControlChanged(changed)) => Some(changed),
                _ => None,
            })
            .collect()
    }

    fn wait_for_control_change(&mut self, count: usize) -> ControlChanged {
        let changed = wait_for("a Control change", || {
            self.control_changes().into_iter().nth(count - 1)
        });
        self.control.changed(&changed);
        changed
    }

    fn resizes(&self) -> Vec<(u32, u32)> {
        self.received()
            .into_iter()
            .filter_map(|envelope| match envelope.body {
                Some(Body::Resized(Resized { cols, rows, .. })) => Some((cols, rows)),
                _ => None,
            })
            .collect()
    }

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
    fn wait_for_line(&self, line: &str) {
        let deadline = Instant::now() + common::TIMEOUT;
        loop {
            let screen = common::screen_of(&self.output());
            if screen.lines().any(|l| l == line) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {line:?}; the screen:\n{screen}"
            );
            thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn output_text(&self) -> String {
        String::from_utf8_lossy(&self.output()).into_owned()
    }
}

#[test]
fn the_previous_holder_is_told_who_took_control() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut laptop = Client::attach(&sandbox, &session, 1, "laptop", 80, 24);
    assert!(laptop.control.in_control());

    let desktop = Client::attach(&sandbox, &session, 2, "desktop", 80, 24);

    assert_eq!(
        laptop.wait_for_control_change(1),
        ControlChanged {
            in_control: false,
            control_token: 0,
            holder: "desktop".to_owned(),
        }
    );
    assert!(!laptop.control.in_control());
    assert!(desktop.control_changes().is_empty(), "its Attached said so");
}

#[test]
fn input_resizes_and_facts_from_a_read_only_attacher_are_refused() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut first = Client::attach(&sandbox, &session, 1, "first", 80, 24);
    // What the first Client held before it lost Control.
    let mut earlier = first.control.clone();
    let mut second = Client::attach(&sandbox, &session, 2, "second", 100, 30);
    first.wait_for_control_change(1);

    let stale = earlier.input(b"echo stale-token\n".to_vec());
    first.send_input(stale.clone());
    let resize = earlier.resize(70, 20);
    first.send(Envelope::event(Body::Resize(resize)));
    let facts = first.request(Body::PresentationFacts(PresentationFacts {
        palette: vec![0; 256],
        cell_width: 8,
        cell_height: 16,
        appearance: Appearance::Dark as i32,
        ..PresentationFacts::default()
    }));
    // The holder's own connection, with a token that isn't its own.
    let forged = Input {
        control_token: stale.control_token,
        ..second.control.input(b"echo forged-token\n".to_vec())
    };
    second.send_input(forged);

    assert_eq!(
        first.wait_for_refusals(2),
        [ErrorCode::NotInControl, ErrorCode::NotInControl]
    );
    match first.reply(facts).body {
        Some(Body::Error(error)) => assert_eq!(error.code(), ErrorCode::NotInControl),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(second.wait_for_refusals(1), [ErrorCode::NotInControl]);
    second.type_text("echo accepted\n");
    second.wait_for_line("accepted");
    assert!(!second.output_text().contains("stale-token"));
    assert!(!second.output_text().contains("forged-token"));
    assert_eq!(second.resizes(), [], "the Session kept the holder's size");
}

#[test]
fn a_take_back_request_moves_control_and_the_session_size_to_the_read_only_attacher() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut laptop = Client::attach(&sandbox, &session, 1, "laptop", 100, 30);
    let mut desktop = Client::attach(&sandbox, &session, 2, "desktop", 80, 24);
    laptop.wait_for_control_change(1);

    let request = laptop.request(Body::TakeControl(TakeControl {
        cols: 100,
        rows: 30,
    }));

    let reply = match laptop.reply(request).body {
        Some(Body::ControlChanged(changed)) => changed,
        other => panic!("expected ControlChanged, got {other:?}"),
    };
    assert!(reply.in_control);
    assert_ne!(reply.control_token, 0);
    assert_eq!(reply.holder, "laptop");
    laptop.control.changed(&reply);
    assert_eq!(
        desktop.wait_for_control_change(1),
        ControlChanged {
            in_control: false,
            control_token: 0,
            holder: "laptop".to_owned(),
        }
    );
    wait_for("the Session to take the laptop's size", || {
        (desktop.resizes().last() == Some(&(100, 30))).then_some(())
    });
    laptop.type_text("echo size $(stty size)\n");
    laptop.wait_for_line("size 30 100");
    desktop.type_text("echo from-desktop\n");
    assert_eq!(desktop.wait_for_refusals(1), [ErrorCode::NotInControl]);
}

/// A read-only attacher can't use up the holder's input IDs: input it
/// sends under the holder's client ID is refused before its ID counts, so
/// the holder's next input isn't dropped as a repeat.
#[test]
fn a_read_only_attacher_cannot_use_up_the_holders_input_ids() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut watcher = Client::attach(&sandbox, &session, 1, "watcher", 80, 24);
    let mut holder = Client::attach(&sandbox, &session, 2, "holder", 80, 24);
    watcher.wait_for_control_change(1);

    let next = holder.control.input(Vec::new());
    let spoofed = Input {
        input_id: next.input_id + 1000,
        ..watcher.control.input(b"echo spoofed\n".to_vec())
    };
    let spoofed = Input {
        client_id: next.client_id,
        ..spoofed
    };
    watcher.send_input(spoofed);
    assert_eq!(watcher.wait_for_refusals(1), [ErrorCode::NotInControl]);

    holder.type_text("echo still-typed\n");
    holder.wait_for_line("still-typed");
    assert!(!holder.output_text().contains("spoofed"));
}

#[test]
fn the_worker_applies_each_input_once_even_when_it_is_sent_again() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut client = Client::attach(&sandbox, &session, 7, "laptop", 80, 24);

    let input = client.type_text("echo once-");
    client.send_input(input);
    client.type_text("twice\n");

    client.wait_for_line("once-twice");
}

#[test]
fn input_whose_delivery_was_uncertain_is_not_applied_again_over_a_new_connection() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut client = Client::attach(&sandbox, &session, 7, "laptop", 80, 24);
    client.type_text("echo before-");
    let uncertain = client.type_text("uncertain-");
    // The link breaks right after: the Client can't know if that arrived.
    let control = client.drop_connection();

    let mut client = Client::connect(&sandbox, &session, control);
    client.attach_again(&session, "laptop", 80, 24);
    // A Client that sends it again anyway, with its new token.
    let control_token = client.control.input(Vec::new()).control_token;
    client.send_input(Input {
        control_token,
        ..uncertain
    });
    client.type_text("after\n");

    client.wait_for_line("before-uncertain-after");
}

/// A read-only Client whose link dropped attaches again by itself: it stays
/// read-only, the Client in Control keeps it and hears nothing, and the
/// Session keeps the holder's size.
#[test]
fn a_resumed_attach_leaves_control_with_the_other_client() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut laptop = Client::attach(&sandbox, &session, 1, "laptop", 80, 24);
    let desktop = Client::attach(&sandbox, &session, 2, "desktop", 100, 30);
    laptop.wait_for_control_change(1);
    let control = laptop.drop_connection();

    let mut laptop = Client::connect(&sandbox, &session, control);
    let attached = laptop.resume(&session, "laptop", 120, 40);

    assert_eq!(attached.control_token, 0, "{attached:?}");
    assert_eq!(attached.holder, "desktop");
    assert_eq!((attached.cols, attached.rows), (100, 30));
    assert!(!laptop.control.in_control());
    assert_eq!(laptop.control.holder(), "desktop");
    laptop.type_text("echo from-laptop\n");
    assert_eq!(laptop.wait_for_refusals(1), [ErrorCode::NotInControl]);
    thread::sleep(std::time::Duration::from_millis(200));
    assert!(
        desktop.control_changes().is_empty(),
        "{:?}",
        desktop.received()
    );
    assert!(desktop.resizes().iter().all(|&size| size == (100, 30)));
}

/// A Client that held Control attaches again by itself while the worker
/// still has its dead connection: it takes Control back from that
/// connection, at its own size.
#[test]
fn a_resumed_attach_takes_control_back_from_the_clients_own_dead_connection() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut dead = Client::attach(&sandbox, &session, 3, "laptop", 80, 24);
    // The old connection stays open, as one whose link went silent does.
    let mut laptop = Client::connect(&sandbox, &session, Control::new(3));
    let attached = laptop.resume(&session, "laptop", 90, 20);

    assert_ne!(attached.control_token, 0, "{attached:?}");
    assert_eq!((attached.cols, attached.rows), (90, 20));
    assert!(!dead.wait_for_control_change(1).in_control);
    laptop.type_text("echo back-$((2+3))\n");
    laptop.wait_for_line("back-5");
}

/// A resumed attach with nobody else attached takes Control and sets the
/// Session's size, like any attach.
#[test]
fn a_resumed_attach_takes_control_when_nobody_holds_it() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut laptop = Client::connect(&sandbox, &session, Control::new(4));
    let attached = laptop.resume(&session, "laptop", 70, 22);

    assert_ne!(attached.control_token, 0, "{attached:?}");
    assert_eq!((attached.cols, attached.rows), (70, 22));
}

#[test]
fn input_for_another_generation_is_refused() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut client = Client::attach(&sandbox, &session, 7, "laptop", 80, 24);
    let generation = client.control.generation();

    let mut newer = client.control.input(b"echo wrong-generation\n".to_vec());
    newer.generation = generation + 1;
    client.send_input(newer);
    let mut none = client.control.input(b"echo no-generation\n".to_vec());
    none.generation = 0;
    client.send_input(none);
    client.type_text("echo right-generation\n");

    client.wait_for_line("right-generation");
    assert_eq!(
        client.refusals(),
        [ErrorCode::GenerationMismatch, ErrorCode::GenerationMismatch]
    );
    assert!(!client.output_text().contains("wrong-generation"));
    assert!(!client.output_text().contains("no-generation"));
}

#[test]
fn input_without_a_client_or_input_id_and_bad_client_names_are_refused() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut client = Client::attach(&sandbox, &session, 7, "laptop", 80, 24);
    let input = client.control.input(b"echo unnamed\n".to_vec());

    client.send_input(Input {
        client_id: 0,
        ..input.clone()
    });
    client.send_input(Input {
        input_id: 0,
        ..input
    });
    assert_eq!(
        client.wait_for_refusals(2),
        [ErrorCode::InvalidArgument, ErrorCode::InvalidArgument]
    );

    for name in ["bad\u{1b}[2Jname".to_owned(), "x".repeat(257)] {
        let mut other = Client::connect(&sandbox, &session, Control::new(8));
        let request = other.request(Body::Attach(Attach {
            session_id: session.clone(),
            client_name: name,
            ..Attach::default()
        }));
        match other.reply(request).body {
            Some(Body::Error(error)) => assert_eq!(error.code(), ErrorCode::InvalidArgument),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
    assert!(client.control_changes().is_empty(), "Control never moved");
}
