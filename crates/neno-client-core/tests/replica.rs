//! A replica catches up from a snapshot, then takes events strictly in
//! sequence; anything else means it must attach again.

use neno_client_core::replica::{Replica, ReplicaError};
use neno_proto::{Attached, Body, Output, SnapshotBegin, SyncMethod, encode_snapshot};
use neno_vt::Terminal;

/// What a worker sends for a fresh attach to a Session whose terminal has
/// seen `bytes`, at generation 1, sequence 10.
fn fresh_attach(bytes: &[u8], method: SyncMethod) -> Vec<Body> {
    let mut terminal = Terminal::new(20, 4).unwrap();
    terminal.write(bytes);
    let data = match method {
        SyncMethod::Snapshot => terminal.snapshot().unwrap(),
        _ => terminal.plain_terminal_output().unwrap(),
    };
    let begin = SnapshotBegin {
        generation: 1,
        sequence: 10,
        method: method as i32,
        format: neno_vt::snapshot_format().to_owned(),
        cols: 20,
        rows: 4,
        ..SnapshotBegin::default()
    };
    let mut bodies = vec![Body::Attached(Attached {
        session_id: "s".to_owned(),
        cols: 20,
        rows: 4,
        generation: 1,
        sequence: 10,
        sync: method as i32,
        ..Attached::default()
    })];
    bodies.extend(encode_snapshot(begin, &data));
    bodies
}

fn output(sequence: u64, data: &[u8]) -> Body {
    Body::Output(Output {
        data: data.to_vec(),
        generation: 1,
        sequence,
    })
}

#[test]
fn a_replica_follows_a_snapshot_with_the_events_after_it() {
    for method in [SyncMethod::Snapshot, SyncMethod::PlainOutput] {
        let mut replica = Replica::new();
        assert_eq!(
            replica.attach("s", 0, 0).generation,
            0,
            "nothing to present"
        );

        for body in fresh_attach(b"$ ls\r\nfile\r\n$ ", method) {
            replica.apply(&body).unwrap();
        }
        replica.apply(&output(11, b"echo")).unwrap();

        let screen = replica.terminal().unwrap().text_with_scrollback().unwrap();
        assert_eq!(screen, "$ ls\nfile\n$ echo", "{method:?}");
        assert_eq!(replica.position(), Some((1, 11)));
        let attach = replica.attach("s", 0, 0);
        assert_eq!((attach.generation, attach.sequence), (1, 11));
    }
}

#[test]
fn an_event_out_of_sequence_is_refused() {
    let mut replica = Replica::new();
    for body in fresh_attach(b"$ ", SyncMethod::Snapshot) {
        replica.apply(&body).unwrap();
    }

    let skipped = replica.apply(&output(12, b"x"));

    assert!(
        matches!(
            skipped,
            Err(ReplicaError::OutOfOrder {
                expected: (1, 11),
                got: (1, 12)
            })
        ),
        "{skipped:?}"
    );
}

#[test]
fn an_event_before_the_catch_up_is_refused() {
    let mut replica = Replica::new();

    let early = replica.apply(&output(1, b"x"));

    assert!(matches!(early, Err(ReplicaError::NotCaughtUp)), "{early:?}");
}

#[test]
fn a_snapshot_over_the_replicas_limit_is_refused() {
    let mut replica = Replica::with_max_snapshot_len(16);
    let bodies = fresh_attach(
        b"more than sixteen bytes of screen",
        SyncMethod::PlainOutput,
    );

    replica.apply(&bodies[0]).unwrap();
    let refused = replica.apply(&bodies[1]);

    assert!(
        matches!(refused, Err(ReplicaError::Snapshot(_))),
        "{refused:?}"
    );
    assert!(!replica.is_caught_up());
}
