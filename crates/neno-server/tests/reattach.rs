//! Re-attaching to a Session that kept running shows its screen and
//! scrollback as they are now, then continues live. A Client's replica
//! (neno-client-core) is checked against the worker's own terminal by
//! semantic digest.

mod common;

use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use common::{Sandbox, TIMEOUT, wait_for};
use neno_client_core::replica::Replica;
use neno_proto::control::Control;
use neno_proto::{
    Attach, Attached, Body, Detach, Envelope, ErrorCode, GetDigest, Hello, PROTOCOL_REVISION,
    SyncMethod, read_frame, write_frame,
};

/// A connection to a Session's worker that keeps a replica of its screen.
struct Client {
    stream: UnixStream,
    replica: Replica,
    next_request: u64,
    /// Catch-ups seen since connecting: how the replica was synced.
    syncs: Vec<SyncMethod>,
    control: Control,
}

/// A client ID no other Client in this test process uses.
fn new_client_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Client {
    /// Connects and says hello, naming `snapshot_format`.
    fn connect(
        sandbox: &Sandbox,
        session: &str,
        replica: Replica,
        snapshot_format: &str,
    ) -> Client {
        let stream = UnixStream::connect(sandbox.socket_path(session)).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut client = Client {
            stream,
            replica,
            next_request: 1,
            syncs: Vec::new(),
            control: Control::new(new_client_id()),
        };
        let request = client.send(Body::Hello(Hello {
            release_id: "test".to_owned(),
            protocol_revision: PROTOCOL_REVISION,
            capabilities: Vec::new(),
            snapshot_format: snapshot_format.to_owned(),
            build_sha256: String::new(),
        }));
        client.receive_reply(request);
        client
    }

    /// Connects as a Client of this build: same snapshot format.
    fn same_build(sandbox: &Sandbox, session: &str, replica: Replica) -> Client {
        Client::connect(sandbox, session, replica, neno_vt::snapshot_format())
    }

    fn send(&mut self, body: Body) -> u64 {
        let request = self.next_request;
        self.next_request += 1;
        write_frame(&mut self.stream, &Envelope::request(request, body)).unwrap();
        request
    }

    /// Reads one message and applies it to the replica.
    fn receive(&mut self) -> Envelope {
        let envelope = read_frame(&mut self.stream)
            .unwrap()
            .expect("the worker closed the connection");
        if let Some(Body::SnapshotBegin(begin)) = &envelope.body {
            self.syncs.push(begin.method());
        }
        if let Some(body) = &envelope.body {
            self.replica
                .apply(body)
                .unwrap_or_else(|error| panic!("the replica refused {body:?}: {error}"));
        }
        envelope
    }

    /// Reads (and applies) messages until the reply to `request`.
    fn receive_reply(&mut self, request: u64) -> Body {
        loop {
            let envelope = self.receive();
            if envelope.request_id == request {
                match envelope.body {
                    Some(Body::Error(error)) => panic!("refused: {error:?}"),
                    Some(body) => return body,
                    None => panic!("an empty reply"),
                }
            }
        }
    }

    /// Attaches with `attach` (from the replica) and returns the reply.
    fn attach(&mut self, attach: Attach) -> Attached {
        let request = self.send(Body::Attach(attach));
        match self.receive_reply(request) {
            Body::Attached(attached) => {
                self.control.attached(&attached);
                if attached.sync() == SyncMethod::Replay {
                    self.syncs.push(SyncMethod::Replay);
                }
                attached
            }
            other => panic!("expected Attached, got {other:?}"),
        }
    }

    fn type_bytes(&mut self, bytes: &[u8]) {
        write_frame(
            &mut self.stream,
            &Envelope::event(Body::Input(self.control.input(bytes.to_vec()))),
        )
        .unwrap();
    }

    fn screen(&self) -> String {
        match self.replica.terminal() {
            Some(terminal) => terminal.text_with_scrollback().unwrap(),
            None => String::new(),
        }
    }

    /// Applies events until the replica's screen has a line equal to `line`.
    ///
    /// Reading the screen formats the whole scrollback, too slow to do after
    /// every event while a flood of output comes in, so the screen is only
    /// read when the raw output mentions `line` or a snapshot was loaded.
    fn wait_for_line(&mut self, line: &str) {
        let deadline = Instant::now() + TIMEOUT;
        // The screen is read when the output mentions the line's last word,
        // which no escape sequence splits.
        let word = line.split_whitespace().last().unwrap_or(line).as_bytes();
        let mut tail: Vec<u8> = Vec::new();
        let mut check = true;
        loop {
            if check {
                if self.screen().lines().any(|l| l == line) {
                    return;
                }
                tail.drain(..tail.len().saturating_sub(word.len()));
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {line:?}; the screen:\n{}",
                self.screen()
            );
            check = match self.receive().body {
                Some(Body::Output(output)) => {
                    tail.extend_from_slice(&output.data);
                    tail.drain(..tail.len().saturating_sub(word.len() + 64));
                    tail.windows(word.len()).any(|w| w == word)
                }
                Some(Body::SnapshotEnd(_)) => true,
                _ => false,
            };
        }
    }

    /// Asks the worker for its digest and checks the replica agrees with it,
    /// at the same point in the Session.
    fn assert_matches_worker(&mut self) {
        let request = self.send(Body::GetDigest(GetDigest {}));
        let Body::Digest(digest) = self.receive_reply(request) else {
            panic!("expected a digest");
        };
        assert_eq!(
            self.replica.position(),
            Some((digest.generation, digest.sequence)),
            "the replica and the worker are at different points"
        );
        assert_eq!(
            self.replica.agrees_with(&digest),
            Some(true),
            "the replica's screen differs from the worker's; the replica shows:\n{}",
            self.screen()
        );
    }

    /// Detaches and gives the replica back.
    fn detach(mut self) -> Replica {
        let request = self.send(Body::Detach(Detach {}));
        self.receive_reply(request);
        self.replica
    }
}

/// Starts a Session and attaches a fresh replica that has seen a prompt and
/// some styled output.
fn session_with_history(sandbox: &Sandbox, session: &str) -> Client {
    let mut client = Client::same_build(sandbox, session, Replica::new());
    client.attach(client.replica.attach(session, 0, 0));
    client.type_bytes(b"printf '\\033[1;31mred\\033[0m %s\\n' before-detach\n");
    client.wait_for_line("red before-detach");
    client
}

/// Runs `command` in the Session in a moment, then detaches before it runs,
/// and waits until its output is all in.
fn detach_and_run(sandbox: &Sandbox, mut client: Client, command: &str) -> Replica {
    let done = sandbox.home.join("detached-output-done");
    client.type_bytes(format!("sleep 0.5; {command}; touch {}\n", done.display()).as_bytes());
    let replica = client.detach();
    wait_for("the detached output", || done.exists().then_some(()));
    // The prompt after it.
    std::thread::sleep(Duration::from_millis(200));
    replica
}

#[test]
fn a_fresh_attach_catches_up_with_a_snapshot_and_matches_the_worker() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();

    let mut client = session_with_history(&sandbox, &session);

    assert_eq!(client.syncs, [SyncMethod::Snapshot]);
    client.assert_matches_worker();
}

#[test]
fn reattaching_soon_replays_only_what_was_missed() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let client = session_with_history(&sandbox, &session);
    let replica = detach_and_run(&sandbox, client, "seq -f 'missed %g' 1 20");

    let mut client = Client::same_build(&sandbox, &session, replica);
    // A different size: the resize is an event the replay carries too.
    let attached = client.attach(client.replica.attach(&session, 100, 30));

    assert_eq!(attached.sync(), SyncMethod::Replay);
    assert_eq!((attached.cols, attached.rows), (100, 30));
    client.assert_matches_worker();
    let screen = client.screen();
    assert!(screen.contains("red before-detach"), "{screen}");
    assert!(screen.contains("missed 20"), "{screen}");
    // And it continues live.
    client.type_bytes(b"echo after-reattach\n");
    client.wait_for_line("after-reattach");
    client.assert_matches_worker();
}

#[test]
fn reattaching_after_more_than_the_replay_buffer_catches_up_with_a_snapshot() {
    let sandbox = Sandbox::new();
    let session =
        sandbox.create_session_with(|command| _ = command.args(["--replay-buffer", "4096"]));
    let client = session_with_history(&sandbox, &session);
    // Far more than 4 KiB, and enough to scroll.
    let replica = detach_and_run(&sandbox, client, "seq -f 'missed line %g' 1 2000");

    let mut client = Client::same_build(&sandbox, &session, replica);
    let attached = client.attach(client.replica.attach(&session, 0, 0));

    assert_eq!(attached.sync(), SyncMethod::Snapshot);
    client.assert_matches_worker();
    assert_eq!(client.syncs, [SyncMethod::Snapshot]);
    let terminal = client.replica.terminal().unwrap();
    assert!(
        terminal.scrollback_rows() > 1900,
        "{}",
        terminal.scrollback_rows()
    );
    assert!(client.screen().contains("missed line 2000"));
    client.type_bytes(b"echo after-reattach\n");
    client.wait_for_line("after-reattach");
    client.assert_matches_worker();
}

#[test]
fn an_attacher_can_ask_for_plain_terminal_output() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let client = session_with_history(&sandbox, &session);
    let replica = detach_and_run(&sandbox, client, "seq -f 'missed line %g' 1 200");

    let mut client = Client::same_build(&sandbox, &session, replica);
    let mut attach = client.replica.attach(&session, 0, 0);
    attach.plain_output = true;
    let attached = client.attach(attach);

    assert_eq!(attached.sync(), SyncMethod::PlainOutput);
    client.assert_matches_worker();
    assert!(client.screen().contains("missed line 200"));
    client.type_bytes(b"echo after-reattach\n");
    client.wait_for_line("after-reattach");
    client.assert_matches_worker();
}

#[test]
fn an_attacher_with_another_snapshot_format_gets_plain_terminal_output() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let client = session_with_history(&sandbox, &session);
    let replica = detach_and_run(&sandbox, client, "seq -f 'missed line %g' 1 200");

    // A Client of a Release whose libghostty-vt writes another snapshot
    // format, with no position (as after a restart).
    let mut client = Client::connect(
        &sandbox,
        &session,
        Replica::new(),
        "ghostty-vt-0.9.0/snapshot-v1",
    );
    let attached = client.attach(client.replica.attach(&session, 0, 0));
    drop(replica);

    assert_eq!(attached.sync(), SyncMethod::PlainOutput);
    client.assert_matches_worker();
    assert!(client.screen().contains("missed line 200"));
}

#[test]
fn a_position_from_another_generation_gets_a_snapshot() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let client = session_with_history(&sandbox, &session);
    let replica = client.detach();
    let (_, sequence) = replica.position().unwrap();

    let mut client = Client::same_build(&sandbox, &session, Replica::new());
    let mut attach = client.replica.attach(&session, 0, 0);
    (attach.generation, attach.sequence) = (7, sequence);
    let attached = client.attach(attach);

    assert_eq!(attached.sync(), SyncMethod::Snapshot);
    client.assert_matches_worker();
}

/// Attaches a connection that then never reads.
fn stalled_attacher(sandbox: &Sandbox, session: &str) -> UnixStream {
    let mut client = Client::same_build(sandbox, session, Replica::new());
    client.attach(client.replica.attach(session, 0, 0));
    client.stream
}

/// Reads frames from a stream until it ends, returning them.
fn drain(stream: &mut UnixStream) -> Vec<Envelope> {
    let mut envelopes = Vec::new();
    while let Ok(Some(envelope)) = read_frame(stream) {
        envelopes.push(envelope);
    }
    envelopes
}

#[test]
fn an_attacher_that_stops_reading_never_holds_up_the_session_and_is_dropped_with_an_error() {
    let sandbox = Sandbox::new();
    let session =
        sandbox.create_session_with(|command| _ = command.args(["--replay-buffer", "1048576"]));
    let mut stalled = stalled_attacher(&sandbox, &session);
    let mut live = Client::same_build(&sandbox, &session, Replica::new());
    live.attach(live.replica.attach(&session, 0, 0));

    // Up to about 6.4 MB of output: far more than the stalled connection's
    // socket buffer and two 1 MiB catch-up queues. It comes in 400 kB parts,
    // each typed once `live` has read the one before, so `live` is never
    // 1 MiB behind however slowly it applies output (a single burst outruns
    // a debug build's replica on a fast machine, and `live` is then rightly
    // dropped too). The flood stops once the worker has dropped the stalled
    // attacher, which is then read within the worker's grace for closing
    // connections (10 s).
    let log = sandbox.session_dir(&session).unwrap().join("worker.log");
    let dropped = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("dropped a connection that fell too far behind")
    };
    for part in 0..16 {
        let first = part * 25_000 + 1;
        live.type_bytes(
            format!(
                "seq -f 'flood %08g' {first} {}; echo flood-done-{part}\n",
                first + 24_999
            )
            .as_bytes(),
        );
        live.wait_for_line(&format!("flood-done-{part}"));
        if dropped() {
            break;
        }
    }
    assert!(dropped(), "the stalled attacher was never dropped");
    live.assert_matches_worker();
    // It kept up: it never needed a catch-up after attaching.
    assert_eq!(live.syncs, [SyncMethod::Snapshot]);

    // The stalled attacher was re-synced once, fell behind again, and was
    // dropped with an explicit error.
    stalled.set_read_timeout(Some(TIMEOUT)).unwrap();
    let envelopes = drain(&mut stalled);
    let last = envelopes.last().expect("some messages");
    match &last.body {
        Some(Body::Error(error)) => assert_eq!(error.code(), ErrorCode::FellBehind),
        other => panic!("expected FellBehind last, got {other:?}"),
    }
    // The Session is fine and still takes new attachers.
    let mut again = Client::same_build(&sandbox, &session, Replica::new());
    again.attach(again.replica.attach(&session, 0, 0));
    again.assert_matches_worker();
}

#[test]
fn an_attacher_that_falls_behind_once_is_re_synced_and_catches_up() {
    let sandbox = Sandbox::new();
    let session =
        sandbox.create_session_with(|command| _ = command.args(["--replay-buffer", "1048576"]));
    let mut stalled = Client::same_build(&sandbox, &session, Replica::new());
    stalled.attach(stalled.replica.attach(&session, 0, 0));
    let mut live = Client::same_build(&sandbox, &session, Replica::new());
    live.attach(live.replica.attach(&session, 0, 0));

    // About 1.7 MB while `stalled` isn't reading: more than its socket
    // buffer plus one 1 MiB catch-up queue, less than two.
    live.type_bytes(b"seq -f 'flood %08g' 1 100000; echo flood-done\n");
    live.wait_for_line("flood-done");

    // Reading again, it gets what was queued, then a fresh snapshot, and
    // then follows the Session live.
    stalled.wait_for_line("flood-done");
    assert_eq!(stalled.syncs, [SyncMethod::Snapshot, SyncMethod::Snapshot]);
    stalled.assert_matches_worker();
    live.type_bytes(b"echo still-live\n");
    stalled.wait_for_line("still-live");
    stalled.assert_matches_worker();
}

#[test]
fn the_worker_refuses_snapshot_messages_from_an_attacher() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut client = Client::same_build(&sandbox, &session, Replica::new());

    let request = client.send(Body::SnapshotEnd(neno_proto::SnapshotEnd {}));

    let reply = read_frame(&mut client.stream).unwrap().unwrap();
    assert_eq!(reply.request_id, request);
    match reply.body {
        Some(Body::Error(error)) => assert_eq!(error.code(), ErrorCode::UnexpectedMessage),
        other => panic!("expected an error, got {other:?}"),
    }
}
