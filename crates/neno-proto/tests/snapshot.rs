//! Snapshots travel as a `SnapshotBegin`, compressed `SnapshotChunk`s that
//! each fit in a frame, and a `SnapshotEnd`. The receiver decompresses them
//! within strict bounds and refuses anything that doesn't add up.

use neno_proto::{
    Body, Compression, Envelope, MAX_FRAME_LEN, SnapshotBegin, SnapshotChunk, SnapshotError,
    SnapshotReceiver, SyncMethod, encode_frame, encode_snapshot,
};

/// Screen-like bytes: compressible, but not trivially.
fn screen_bytes(len: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_u32;
    (0..len)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            if i % 7 == 0 {
                (state % 251) as u8
            } else {
                b"line of text "[i % 13]
            }
        })
        .collect()
}

fn header() -> SnapshotBegin {
    SnapshotBegin {
        generation: 1,
        sequence: 42,
        method: SyncMethod::Snapshot as i32,
        format: "ghostty-vt-1.1.0/snapshot-v1".to_owned(),
        cols: 80,
        rows: 24,
        ..SnapshotBegin::default()
    }
}

/// Splits the bodies into the begin, the chunks and whether an end came last.
fn parts(bodies: Vec<Body>) -> (SnapshotBegin, Vec<SnapshotChunk>, bool) {
    let mut bodies = bodies.into_iter();
    let Some(Body::SnapshotBegin(begin)) = bodies.next() else {
        panic!("a snapshot starts with SnapshotBegin");
    };
    let mut chunks = Vec::new();
    let mut ended = false;
    for body in bodies {
        match body {
            Body::SnapshotChunk(chunk) => chunks.push(chunk),
            Body::SnapshotEnd(_) => ended = true,
            other => panic!("unexpected {other:?}"),
        }
    }
    (begin, chunks, ended)
}

fn receive(
    begin: SnapshotBegin,
    chunks: &[SnapshotChunk],
    max_len: usize,
) -> Result<Vec<u8>, SnapshotError> {
    let mut receiver = SnapshotReceiver::new(begin, max_len)?;
    for chunk in chunks {
        receiver.chunk(chunk)?;
    }
    Ok(receiver.finish()?.1)
}

#[test]
fn a_snapshot_arrives_whole_in_chunks_that_each_fit_in_a_frame() {
    let data = screen_bytes(5 * 1024 * 1024 + 17);

    let bodies = encode_snapshot(header(), &data);

    for body in &bodies {
        let frame = encode_frame(&Envelope::event(body.clone())).unwrap();
        assert!(frame.len() <= MAX_FRAME_LEN + 4);
    }
    let (begin, chunks, ended) = parts(bodies);
    assert!(ended);
    assert!(chunks.len() > 1, "{} chunks", chunks.len());
    assert_eq!(begin.compression(), Compression::Zlib);
    assert_eq!(begin.len, data.len() as u64);
    assert!(begin.compressed_len < begin.len, "{begin:?}");
    assert_eq!((begin.generation, begin.sequence), (1, 42));
    assert_eq!(receive(begin, &chunks, 64 << 20).unwrap(), data);
}

#[test]
fn an_empty_snapshot_still_has_a_beginning_and_an_end() {
    let (begin, chunks, ended) = parts(encode_snapshot(header(), b""));

    assert!(ended);
    assert_eq!(receive(begin, &chunks, 1024).unwrap(), b"");
}

#[test]
fn a_snapshot_larger_than_the_receiver_accepts_is_refused_before_any_chunk() {
    let (begin, _, _) = parts(encode_snapshot(header(), &screen_bytes(10_000)));

    let refused = SnapshotReceiver::new(begin, 9_999).err();

    assert!(
        matches!(refused, Some(SnapshotError::TooLarge { .. })),
        "{refused:?}"
    );
}

#[test]
fn a_snapshot_that_decompresses_to_more_than_it_declared_is_refused() {
    let (mut begin, chunks, _) = parts(encode_snapshot(header(), &screen_bytes(100_000)));
    // A sender that understates the size, to slip a large snapshot past the
    // receiver's limit.
    begin.len = 1_000;

    let refused = receive(begin, &chunks, 1 << 20).err();

    assert!(
        matches!(refused, Some(SnapshotError::Corrupt)),
        "{refused:?}"
    );
}

#[test]
fn more_chunk_data_than_declared_is_refused() {
    let (begin, mut chunks, _) = parts(encode_snapshot(header(), &screen_bytes(10_000)));
    chunks.push(SnapshotChunk { data: vec![0; 16] });

    let refused = receive(begin, &chunks, 1 << 20).err();

    assert!(
        matches!(refused, Some(SnapshotError::TooMuchData)),
        "{refused:?}"
    );
}

#[test]
fn a_missing_chunk_or_a_damaged_one_is_refused() {
    let data = screen_bytes(3 * 1024 * 1024);
    let (begin, chunks, _) = parts(encode_snapshot(header(), &data));

    let truncated = receive(begin.clone(), &chunks[..chunks.len() - 1], 64 << 20).err();
    assert!(
        matches!(truncated, Some(SnapshotError::Truncated)),
        "{truncated:?}"
    );

    let mut damaged = chunks.clone();
    let middle = damaged[0].data.len() / 2;
    damaged[0].data[middle] ^= 0x40;
    let refused = receive(begin, &damaged, 64 << 20).err();
    assert!(
        matches!(refused, Some(SnapshotError::Corrupt)),
        "{refused:?}"
    );
}

#[test]
fn an_unknown_compression_is_refused() {
    let (mut begin, _, _) = parts(encode_snapshot(header(), b"abc"));
    begin.compression = 99;

    let refused = SnapshotReceiver::new(begin, 1024).err();

    assert!(
        matches!(refused, Some(SnapshotError::UnknownCompression(99))),
        "{refused:?}"
    );
}
