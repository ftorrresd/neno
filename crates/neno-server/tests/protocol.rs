//! The worker's socket speaks framed `neno-proto` messages and answers
//! anything invalid or unknown with a structured error code.

mod common;

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use common::Sandbox;
use neno_proto::{
    Attach, Body, Envelope, ErrorCode, Hello, Input, PROTOCOL_REVISION, read_frame, write_frame,
};

struct Connection {
    stream: UnixStream,
}

impl Connection {
    fn open(sandbox: &Sandbox, session: &str) -> Connection {
        let stream = UnixStream::connect(sandbox.socket_path(session)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        Connection { stream }
    }

    fn send(&mut self, envelope: Envelope) {
        write_frame(&mut self.stream, &envelope).unwrap();
    }

    fn send_raw(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).unwrap();
    }

    /// The next message that isn't terminal output.
    fn receive(&mut self) -> Envelope {
        loop {
            let envelope = read_frame(&mut self.stream)
                .unwrap()
                .expect("the worker closed the connection");
            if !matches!(envelope.body, Some(Body::Output(_))) {
                return envelope;
            }
        }
    }

    fn expect_error(&mut self, code: ErrorCode, request_id: u64) {
        let reply = self.receive();
        match reply.body {
            Some(Body::Error(error)) => {
                assert_eq!(error.code(), code, "{}", error.message);
                assert!(!error.message.is_empty());
            }
            other => panic!("expected {code:?}, got {other:?}"),
        }
        assert_eq!(reply.request_id, request_id);
    }

    fn hello(&mut self) -> Hello {
        self.send(Envelope::request(
            1,
            Body::Hello(Hello {
                release_id: "test".to_owned(),
                protocol_revision: PROTOCOL_REVISION,
                ..Hello::default()
            }),
        ));
        match self.receive().body {
            Some(Body::Hello(hello)) => hello,
            other => panic!("expected hello, got {other:?}"),
        }
    }

    /// Whether the worker has closed the connection.
    fn is_closed(&mut self) -> bool {
        let mut byte = [0u8; 1];
        matches!(self.stream.read(&mut byte), Ok(0))
    }
}

fn frame(payload: &[u8]) -> Vec<u8> {
    let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(payload);
    frame
}

#[test]
fn the_worker_says_which_release_and_protocol_it_speaks() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut connection = Connection::open(&sandbox, &session);

    let hello = connection.hello();

    assert!(
        hello.release_id.starts_with(env!("CARGO_PKG_VERSION")),
        "{hello:?}"
    );
    assert_eq!(hello.protocol_revision, 1);
    assert_eq!(hello.snapshot_format, "ghostty-vt-1.1.0/snapshot-v1");
}

#[test]
fn a_frame_over_one_mebibyte_is_refused_and_the_connection_closed() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut connection = Connection::open(&sandbox, &session);

    connection.send_raw(&(1024u32 * 1024 + 1).to_be_bytes());

    connection.expect_error(ErrorCode::FrameTooLarge, 0);
    assert!(connection.is_closed());
}

#[test]
fn a_malformed_frame_is_refused_and_the_next_one_is_read() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut connection = Connection::open(&sandbox, &session);

    connection.send_raw(&frame(&[0x0a, 0x7f, 0x01]));

    connection.expect_error(ErrorCode::MalformedFrame, 0);
    connection.hello();
}

#[test]
fn an_unknown_message_is_refused_with_its_request_id() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut connection = Connection::open(&sandbox, &session);

    // version 1, request 42, field 1000: a message from a future Release.
    connection.send_raw(&frame(&[0x08, 0x01, 0x10, 0x2a, 0xc2, 0x3e, 0x00]));

    connection.expect_error(ErrorCode::UnknownMessage, 42);
    connection.hello();
}

#[test]
fn another_envelope_version_is_refused() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut connection = Connection::open(&sandbox, &session);

    // version 2, request 5, detach.
    connection.send_raw(&frame(&[0x08, 0x02, 0x10, 0x05, 0x4a, 0x00]));

    connection.expect_error(ErrorCode::UnsupportedVersion, 5);
}

#[test]
fn messages_out_of_order_are_refused() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut connection = Connection::open(&sandbox, &session);
    let input = || {
        Envelope::request(
            7,
            Body::Input(Input {
                data: b"echo nope\n".to_vec(),
                ..Input::default()
            }),
        )
    };

    connection.send(input());
    connection.expect_error(ErrorCode::UnexpectedMessage, 7);

    connection.hello();
    connection.send(input());
    connection.expect_error(ErrorCode::UnexpectedMessage, 7);
}

#[test]
fn attaching_another_session_or_a_zero_width_is_refused() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut connection = Connection::open(&sandbox, &session);
    connection.hello();

    connection.send(Envelope::request(
        2,
        Body::Attach(Attach {
            session_id: "0000000000000000".to_owned(),
            cols: 80,
            rows: 24,
            ..Attach::default()
        }),
    ));
    connection.expect_error(ErrorCode::NoSuchSession, 2);

    connection.send(Envelope::request(
        3,
        Body::Attach(Attach {
            session_id: session.clone(),
            cols: 0,
            rows: 24,
            ..Attach::default()
        }),
    ));
    connection.expect_error(ErrorCode::InvalidArgument, 3);
}

#[test]
fn messages_only_a_worker_sends_are_refused() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut connection = Connection::open(&sandbox, &session);
    connection.hello();

    connection.send(Envelope::request(
        9,
        Body::Output(neno_proto::Output {
            data: b"spoofed".to_vec(),
            ..neno_proto::Output::default()
        }),
    ));

    connection.expect_error(ErrorCode::UnexpectedMessage, 9);
}
