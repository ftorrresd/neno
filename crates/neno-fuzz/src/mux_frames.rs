//! A byte stream of mux frames from a Client, read the way `neno-server
//! mux --stdio` reads its stdin: each frame decoded and checked
//! (`neno_proto::mux::ToMux`), a refused one answered with an error and
//! skipped, until the stream ends or a length can't be trusted.
//!
//! Every message taken must name a nonzero channel, and an open a known
//! program and either no Release or one that can only be a directory name
//! (no `/`, no leading `.`).

use neno_proto::mux::{ToMux, is_release_id};
use neno_proto::{
    Body, Envelope, FrameError, MuxClose, MuxData, MuxEof, MuxOpen, MuxProgram, encode_frame,
    read_frame,
};

pub fn run(data: &[u8]) {
    let mut stream = data;
    loop {
        let envelope = match read_frame(&mut stream) {
            Ok(Some(envelope)) => envelope,
            Ok(None) => break,
            Err(FrameError::Protocol(error)) if !error.is_fatal() => {
                encode_frame(&error.to_envelope()).expect("an error reply");
                continue;
            }
            Err(_) => break,
        };
        match ToMux::from_envelope(envelope) {
            Ok(ToMux::Open {
                channel,
                release_id,
                program,
                ..
            }) => {
                assert_ne!(channel, 0);
                assert!(program.subcommand().is_some(), "{program:?}");
                if let Some(id) = release_id {
                    assert!(is_release_id(&id) && !id.contains('/'), "{id:?}");
                }
            }
            Ok(ToMux::Data { channel, .. } | ToMux::Eof(channel) | ToMux::Close(channel)) => {
                assert_ne!(channel, 0)
            }
            Err(error) => {
                encode_frame(&error.to_envelope()).expect("an error reply");
            }
        }
    }
}

pub fn seeds() -> Vec<Vec<u8>> {
    let frames = |bodies: Vec<Body>| -> Vec<u8> {
        bodies
            .into_iter()
            .flat_map(|body| encode_frame(&Envelope::event(body)).expect("a frame"))
            .collect()
    };
    let open = |channel, release_id: &str, program: MuxProgram| {
        Body::MuxOpen(MuxOpen {
            channel,
            release_id: release_id.to_owned(),
            program: program as i32,
            storage_quota: 1 << 30,
        })
    };
    let data = |channel, data: &[u8]| {
        Body::MuxData(MuxData {
            channel,
            data: data.to_vec(),
            stderr: false,
        })
    };
    vec![
        frames(vec![
            open(1, "", MuxProgram::Bridge),
            data(1, b"\0\0\0\x02\x08\x01"),
            Body::MuxEof(MuxEof { channel: 1 }),
        ]),
        frames(vec![
            open(1, "0.0.1-0.older", MuxProgram::Transfer),
            open(2, "", MuxProgram::Bridge),
            data(2, b"keys"),
            data(1, &[7; 300]),
            Body::MuxClose(MuxClose { channel: 1 }),
        ]),
        frames(vec![open(0, "../x", MuxProgram::Unspecified)]),
    ]
}
