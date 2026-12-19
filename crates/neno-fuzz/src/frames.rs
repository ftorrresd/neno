//! A byte stream of protocol frames, read the way a Client reads the bridge
//! or a worker's socket ([`read_frame`]), from reads that may return a few
//! bytes at a time.
//!
//! Every envelope read must re-encode to an equal envelope, and a request
//! carrying an environment goes through a Local Host bridge's check. Each goes to a
//! replica, as an attached Client's do, and to the Client's view of
//! Control; when the replica can't follow any more, a fresh one takes
//! over, as after a re-attach.
//!
//! Input: one byte, the most bytes one read returns (0: no limit), then the
//! stream.

use std::io::{self, Read};

use neno_client_core::replica::Replica;
use neno_proto::control::Control;
use neno_proto::environment::{EnvVar, check_environment};
use neno_proto::{
    Attach, Attached, Body, ClipboardContent, ClipboardWrite, ControlChanged, CreateSession,
    Digest, Envelope, ErrorCode, FrameError, Hello, LENGTH_PREFIX_LEN, MAX_FRAME_LEN, MoveSession,
    Output, Resized, SessionChanged, SessionEnded, SnapshotBegin, SyncMethod, decode_payload,
    encode_frame, encode_snapshot, read_frame,
};
use neno_vt::Terminal;

use crate::input::Input;

/// A stream that returns at most `max` bytes per read.
struct Reads<'a> {
    data: &'a [u8],
    max: usize,
}

impl Read for Reads<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut len = buf.len().min(self.data.len());
        if self.max > 0 {
            len = len.min(self.max);
        }
        buf[..len].copy_from_slice(&self.data[..len]);
        self.data = &self.data[len..];
        Ok(len)
    }
}

pub fn run(data: &[u8]) {
    let mut input = Input::new(data);
    let max = usize::from(input.byte());
    let mut stream = Reads {
        data: input.rest(),
        max,
    };
    let mut replica = Replica::new();
    let mut control = Control::new(7);
    loop {
        let envelope = match read_frame(&mut stream) {
            Ok(Some(envelope)) => envelope,
            Ok(None) => break,
            Err(FrameError::Protocol(error)) if !error.is_fatal() => {
                let _ = encode_frame(&error.to_envelope());
                continue;
            }
            Err(_) => break,
        };
        if let Ok(frame) = encode_frame(&envelope) {
            let again = decode_payload(&frame[LENGTH_PREFIX_LEN..])
                .expect("a re-encoded envelope that doesn't decode");
            assert_eq!(again, envelope, "an envelope that changes when re-encoded");
        }
        let body = envelope.body.as_ref().expect("an envelope read has a body");
        // A Local Host bridge's check of a request's environment.
        match body {
            Body::CreateSession(CreateSession { environment, .. })
            | Body::Attach(Attach { environment, .. })
            | Body::MoveSession(MoveSession { environment, .. }) => {
                let _ = check_environment(environment);
            }
            _ => {}
        }
        match body {
            Body::Attached(attached) => control.attached(attached),
            Body::ControlChanged(changed) => control.changed(changed),
            Body::Detached(_) => control.detached(),
            Body::Digest(digest) => {
                let _ = replica.agrees_with(digest);
            }
            _ => {}
        }
        if replica.apply(body).is_err() {
            replica = Replica::new();
        }
    }
    let _ = replica.digest();
    let _ = control.input(b"x".to_vec());
}

fn frames(bodies: impl IntoIterator<Item = Body>) -> Vec<u8> {
    bodies
        .into_iter()
        .enumerate()
        .flat_map(|(n, body)| encode_frame(&Envelope::request(n as u64, body)).expect("a frame"))
        .collect()
}

fn attached(sync: SyncMethod, generation: u64, sequence: u64) -> Body {
    Body::Attached(Attached {
        session_id: "0123456789abcdef0123456789abcdef".to_owned(),
        cols: 80,
        rows: 24,
        generation,
        sequence,
        sync: sync as i32,
        name: "build".to_owned(),
        control_token: 3,
        holder: String::new(),
        recipe: None,
    })
}

fn output(sequence: u64, data: &[u8]) -> Body {
    Body::Output(Output {
        data: data.to_vec(),
        generation: 1,
        sequence,
    })
}

/// What a worker sends a Client that attaches and catches up with
/// `catch_up` (a snapshot or plain output), then a few events.
fn attach(method: SyncMethod) -> Vec<u8> {
    let shell = crate::journal::SHELL_OUTPUT;
    let mut worker = Terminal::new(80, 24).expect("a terminal");
    for piece in &shell[..5] {
        worker.write(piece);
    }
    let (data, format) = match method {
        SyncMethod::Snapshot => (
            worker.snapshot().expect("a snapshot"),
            neno_vt::snapshot_format().to_owned(),
        ),
        _ => (
            worker.plain_terminal_output().expect("plain output"),
            String::new(),
        ),
    };
    let begin = SnapshotBegin {
        generation: 1,
        sequence: 5,
        method: method as i32,
        format,
        cols: 80,
        rows: 24,
        ..SnapshotBegin::default()
    };
    let mut bodies = vec![
        Body::Hello(Hello {
            release_id: "0.1.0-fuzz".to_owned(),
            protocol_revision: neno_proto::PROTOCOL_REVISION,
            capabilities: vec!["bridge".to_owned()],
            snapshot_format: neno_vt::snapshot_format().to_owned(),
            build_sha256: String::new(),
        }),
        attached(method, 1, 5),
    ];
    bodies.extend(encode_snapshot(begin, &data));
    bodies.extend([
        output(6, shell[5]),
        Body::Resized(Resized {
            cols: 100,
            rows: 30,
            generation: 1,
            sequence: 7,
        }),
        output(8, shell[6]),
    ]);
    worker.write(shell[5]);
    worker.resize(100, 30).expect("a resize");
    worker.write(shell[6]);
    bodies.extend([
        Body::Digest(Digest {
            generation: 1,
            sequence: 8,
            digest: worker
                .semantic_digest()
                .expect("a digest")
                .as_bytes()
                .to_vec(),
        }),
        Body::ControlChanged(ControlChanged {
            in_control: false,
            control_token: 4,
            holder: "laptop".to_owned(),
        }),
        Body::ClipboardWrite(ClipboardWrite {
            location: 0,
            contents: vec![ClipboardContent {
                mime: "text/plain".to_owned(),
                data: b"copied".to_vec(),
            }],
        }),
        Body::SessionChanged(SessionChanged {
            name: "renamed".to_owned(),
        }),
        Body::SessionEnded(SessionEnded {
            exit_code: Some(0),
            ..SessionEnded::default()
        }),
    ]);
    frames(bodies)
}

pub fn seeds() -> Vec<Vec<u8>> {
    let snapshot = attach(SyncMethod::Snapshot);
    let plain = attach(SyncMethod::PlainOutput);
    let mut replay = frames([attached(SyncMethod::Replay, 1, 5), output(6, b"late")]);
    replay.extend(encode_frame(&Envelope::error(9, ErrorCode::FellBehind, "fell behind")).unwrap());
    let mut odd = Vec::new();
    // A frame with nothing in it, one with a message from a newer Release
    // (field 1000), one that isn't Protobuf, and a length over the limit.
    odd.extend([0, 0, 0, 0]);
    odd.extend([0, 0, 0, 7, 8, 1, 0xc2, 0x3e, 2, 8, 1]);
    odd.extend([0, 0, 0, 3, 0xff, 0xff, 0xff]);
    odd.extend(((MAX_FRAME_LEN + 1) as u32).to_be_bytes());
    // Requests carrying a Local Host's environment (field 180).
    let environment = vec![
        EnvVar {
            name: b"DISPLAY".to_vec(),
            value: b":0".to_vec(),
        },
        EnvVar {
            name: b"WAYLAND_DISPLAY".to_vec(),
            value: vec![0xff, b'w'],
        },
    ];
    let requests = frames([
        Body::CreateSession(CreateSession {
            cols: 80,
            rows: 24,
            environment: environment.clone(),
            ..CreateSession::default()
        }),
        Body::Attach(Attach {
            session_id: "0123456789abcdef0123456789abcdef".to_owned(),
            // One a shell can't be given.
            environment: vec![EnvVar::new("A=B", "x")],
            ..Attach::default()
        }),
        Body::MoveSession(MoveSession {
            session_id: "0123456789abcdef0123456789abcdef".to_owned(),
            environment,
        }),
    ]);
    let mut seeds = Vec::new();
    for max in [0u8, 3] {
        for stream in [&snapshot, &plain, &replay, &odd, &requests] {
            seeds.push([&[max][..], stream].concat());
        }
    }
    seeds.push([&[0][..], &snapshot[..snapshot.len() / 2]].concat());
    seeds
}
