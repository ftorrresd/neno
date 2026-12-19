//! What the Client reads first from a user's `ssh` (ADR 0018): whatever
//! the Host's login scripts print, then `neno-mux\n` at the start of a
//! line and the mux's hello frame (`neno_client_core::mux::greet`).
//!
//! It never waits on a stream that has ended, and takes a hello only after
//! a preamble at the start of a line within the first `MAX_NOISE` bytes.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use neno_client_core::mux::greet;
use neno_proto::mux::{MAX_NOISE, PREAMBLE};
use neno_proto::{Body, Envelope, MuxHello, encode_frame};

pub fn run(data: &[u8]) {
    let mut stream = data;
    let mut greeting = pin!(greet(&mut stream));
    let Poll::Ready(greeted) = greeting
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("waits on a stream that has ended");
    };
    if greeted.is_ok() {
        let window = &data[..data.len().min(MAX_NOISE + PREAMBLE.len())];
        let at_a_line_start = window
            .windows(PREAMBLE.len())
            .enumerate()
            .any(|(at, bytes)| bytes == PREAMBLE && (at == 0 || window[at - 1] == b'\n'));
        assert!(at_a_line_start, "a hello without a preamble");
    }
}

pub fn seeds() -> Vec<Vec<u8>> {
    let hello = encode_frame(&Envelope::event(Body::MuxHello(MuxHello {
        release_id: "0.0.1".to_owned(),
        mux_revision: 1,
        capabilities: Vec::new(),
        install_root: "/home/me/.local/share/neno".to_owned(),
        installed: vec!["0.0.1".to_owned()],
    })))
    .expect("a frame");
    let after = |noise: &[u8]| [noise, PREAMBLE, &hello].concat();
    vec![
        after(b""),
        after(b"Welcome to lab!\nLast login: Mon Dec 14\n"),
        after(b"\x1b]0;title\x07motd neno-mux\nneno-mux \n"),
        after(&[b'x'; 1024]),
        [b"Welcome\n".as_slice(), PREAMBLE].concat(),
        [PREAMBLE, b"\0\0\0\x02\x08\x01".as_slice()].concat(),
    ]
}
