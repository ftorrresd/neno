//! Frames on the wire: a big-endian `u32` length, then that many bytes of a
//! Protobuf `Envelope`. Frames over 1 MiB, malformed envelopes, unknown
//! messages and unsupported versions are refused with structured error codes.

use std::io::Cursor;

use neno_proto::{
    Appearance, Body, ClipboardWrite, Detach, Envelope, ErrorCode, FrameError, Input,
    MAX_FRAME_LEN, PresentationFacts, decode_payload, encode_frame, frame_len, read_frame,
};

#[test]
fn a_frame_is_a_big_endian_length_then_the_protobuf_envelope() {
    let frame = encode_frame(&Envelope::request(1, Body::Detach(Detach {}))).unwrap();

    // Worked by hand: field 1 (version) = 1, field 2 (request_id) = 1,
    // field 9 (detach), an empty message.
    assert_eq!(
        frame,
        [0, 0, 0, 6, 0x08, 0x01, 0x10, 0x01, 0x4a, 0x00],
        "{frame:02x?}"
    );
}

#[test]
fn a_frame_reads_back_as_the_envelope_it_was_made_from() {
    let sent = Envelope::request(
        7,
        Body::Input(Input {
            data: b"echo hi\r".to_vec(),
            client_id: 0x1234_5678_9abc_def0,
            control_token: 99,
            generation: 1,
            input_id: 3,
        }),
    );
    let mut stream = Cursor::new(encode_frame(&sent).unwrap());

    assert_eq!(read_frame(&mut stream).unwrap(), Some(sent));
    assert_eq!(
        read_frame(&mut stream).unwrap(),
        None,
        "clean end of stream"
    );
}

#[test]
fn the_length_prefix_may_announce_at_most_one_mebibyte() {
    assert_eq!(MAX_FRAME_LEN, 1024 * 1024);
    assert_eq!(frame_len([0x00, 0x10, 0x00, 0x00]).unwrap(), 1024 * 1024);

    let error = frame_len([0x00, 0x10, 0x00, 0x01]).unwrap_err();

    assert_eq!(error.code, ErrorCode::FrameTooLarge);
    assert!(error.is_fatal(), "the stream cannot be resynchronised");
}

#[test]
fn an_oversized_frame_is_refused_before_its_payload_is_read() {
    // Announces 16 MiB but carries nothing: the reader must not wait for it.
    let mut stream = Cursor::new(vec![0x01, 0x00, 0x00, 0x00]);

    match read_frame(&mut stream) {
        Err(FrameError::Protocol(error)) => assert_eq!(error.code, ErrorCode::FrameTooLarge),
        other => panic!("expected FrameTooLarge, got {other:?}"),
    }
}

#[test]
fn an_envelope_too_big_for_one_frame_is_not_encoded() {
    let huge = Envelope::event(Body::Input(Input {
        data: vec![b'x'; MAX_FRAME_LEN],
        ..Input::default()
    }));

    let error = encode_frame(&huge).unwrap_err();

    assert_eq!(error.code, ErrorCode::FrameTooLarge);
}

#[test]
fn a_payload_that_is_not_an_envelope_is_malformed() {
    // A length-delimited field claiming more bytes than follow.
    let error = decode_payload(&[0x0a, 0x7f, 0x01]).unwrap_err();

    assert_eq!(error.code, ErrorCode::MalformedFrame);
    assert!(!error.is_fatal(), "the next frame can still be read");
}

#[test]
fn an_envelope_carrying_an_unknown_message_is_refused_with_its_request_id() {
    // version 1, request_id 42, then field 1000: a message from the future.
    let payload = [0x08, 0x01, 0x10, 0x2a, 0xc2, 0x3e, 0x00];

    let error = decode_payload(&payload).unwrap_err();

    assert_eq!(error.code, ErrorCode::UnknownMessage);
    assert_eq!(error.request_id, 42);
}

#[test]
fn an_envelope_of_another_version_is_refused() {
    // version 2, request_id 5, detach.
    let payload = [0x08, 0x02, 0x10, 0x05, 0x4a, 0x00];

    let error = decode_payload(&payload).unwrap_err();

    assert_eq!(error.code, ErrorCode::UnsupportedVersion);
    assert_eq!(error.request_id, 5);
}

#[test]
fn a_protocol_error_becomes_an_error_reply_for_the_peer() {
    let error = decode_payload(&[0x08, 0x02, 0x10, 0x05, 0x4a, 0x00]).unwrap_err();

    let reply = error.to_envelope();

    assert_eq!(reply.request_id, 5);
    match reply.body {
        Some(Body::Error(body)) => {
            assert_eq!(body.code(), ErrorCode::UnsupportedVersion);
            assert!(!body.message.is_empty());
        }
        other => panic!("expected an error body, got {other:?}"),
    }
}

#[test]
fn a_stream_that_ends_inside_a_frame_is_an_error() {
    let mut frame = encode_frame(&Envelope::request(1, Body::Detach(Detach {}))).unwrap();
    frame.truncate(frame.len() - 1);

    match read_frame(&mut Cursor::new(frame)) {
        Err(FrameError::Io(error)) => {
            assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof)
        }
        other => panic!("expected an unexpected EOF, got {other:?}"),
    }
}

#[test]
fn presentation_facts_and_clipboard_writes_have_their_own_field_numbers() {
    let facts = encode_frame(&Envelope::event(Body::PresentationFacts(
        PresentationFacts::default(),
    )))
    .unwrap();
    let clipboard = encode_frame(&Envelope::event(Body::ClipboardWrite(
        ClipboardWrite::default(),
    )))
    .unwrap();

    // Worked by hand: version = 1, then field 13 (presentation facts) or
    // field 14 (clipboard write), each an empty message; the tag of a
    // length-delimited field N is (N << 3) | 2.
    assert_eq!(facts, [0, 0, 0, 4, 0x08, 0x01, 0x6a, 0x00]);
    assert_eq!(clipboard, [0, 0, 0, 4, 0x08, 0x01, 0x72, 0x00]);
}

#[test]
fn presentation_facts_read_back_with_every_colour() {
    let sent = Envelope::event(Body::PresentationFacts(PresentationFacts {
        background: 0x1a1b26,
        foreground: 0xc0caf5,
        cursor: 0xc0caf5,
        palette: (0..256).map(|index| index * 0x010101).collect(),
        cell_width: 9,
        cell_height: 18,
        appearance: Appearance::Dark as i32,
    }));

    let received = decode_payload(&encode_frame(&sent).unwrap()[4..]).unwrap();

    assert_eq!(received, sent);
    let Some(Body::PresentationFacts(facts)) = received.body else {
        unreachable!()
    };
    assert_eq!(facts.appearance(), Appearance::Dark);
    assert_eq!(facts.palette.len(), 256);
}
