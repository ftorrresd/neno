//! `neno-server bridge --stdio` from the outside: raw frames on its
//! standard streams, as an SSH exec channel would carry them.

mod common;

use std::io::Write;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use common::{Collected, Sandbox};
use neno_proto::{
    Attach, Body, CreateSession, Envelope, ErrorCode, GetStorage, Hello, ListSessions,
    PROTOCOL_REVISION, Ping, Pong, RenameSession, SessionCreated, SessionState, SessionSummary,
    Terminate, read_frame, write_frame,
};

/// A running bridge, spoken to frame by frame.
struct RawBridge {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    stderr: Collected,
    next_request: u64,
}

impl RawBridge {
    fn start(sandbox: &Sandbox) -> RawBridge {
        RawBridge::spawn(sandbox.server().args(["bridge", "--stdio"]))
    }

    fn spawn(command: &mut Command) -> RawBridge {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run neno-server bridge");
        RawBridge {
            stdin: child.stdin.take(),
            stdout: child.stdout.take().unwrap(),
            stderr: Collected::collect(child.stderr.take().unwrap()),
            child,
            next_request: 1,
        }
    }

    fn send(&mut self, envelope: &Envelope) {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        write_frame(stdin, envelope).unwrap();
        stdin.flush().unwrap();
    }

    /// The next frame, or `None` once stdout has ended.
    fn receive(&mut self) -> Option<Envelope> {
        read_frame(&mut self.stdout).unwrap_or_else(|error| {
            panic!(
                "the bridge wrote something that isn't a frame: {error}; stderr: {}",
                self.stderr.text()
            )
        })
    }

    /// Sends a request and returns the reply's body, skipping events.
    fn request(&mut self, body: Body) -> Body {
        let request_id = self.next_request;
        self.next_request += 1;
        self.send(&Envelope::request(request_id, body));
        loop {
            let envelope = self.receive().unwrap_or_else(|| {
                panic!(
                    "the bridge closed its stdout; stderr: {}",
                    self.stderr.text()
                )
            });
            if envelope.request_id == request_id {
                return envelope.body.unwrap();
            }
        }
    }

    fn hello(&mut self) -> Hello {
        match self.request(Body::Hello(client_hello())) {
            Body::Hello(hello) => hello,
            other => panic!("expected Hello, got {other:?}"),
        }
    }

    /// Closes stdin and reads stdout to its end, which must be whole frames.
    fn finish(mut self) -> Vec<Envelope> {
        drop(self.stdin.take());
        let mut rest = Vec::new();
        while let Some(envelope) = self.receive() {
            rest.push(envelope);
        }
        let status = self.child.wait().unwrap();
        assert!(status.success(), "the bridge failed: {status:?}");
        rest
    }
}

impl Drop for RawBridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn client_hello() -> Hello {
    Hello {
        release_id: "test-client".to_owned(),
        protocol_revision: PROTOCOL_REVISION,
        capabilities: Vec::new(),
        snapshot_format: neno_vt::snapshot_format().to_owned(),
        build_sha256: String::new(),
    }
}

/// The Release identity `neno-server version` prints, by key.
fn version_field(sandbox: &Sandbox, key: &str) -> String {
    let output = sandbox.run(&["version"]);
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{key}: ")).map(str::to_owned))
        .unwrap()
}

#[test]
fn hello_names_the_release_and_its_capabilities() {
    let sandbox = Sandbox::new();
    let mut bridge = RawBridge::start(&sandbox);
    let hello = bridge.hello();
    assert_eq!(hello.release_id, version_field(&sandbox, "release-id"));
    assert_eq!(hello.protocol_revision, PROTOCOL_REVISION);
    assert_eq!(
        hello.snapshot_format,
        version_field(&sandbox, "snapshot-format")
    );
    for capability in neno_proto::capability::BRIDGE {
        assert!(
            hello.capabilities.iter().any(|c| c == capability),
            "{capability} missing from {:?}",
            hello.capabilities
        );
    }
    // Nothing but frames on stdout, to the end.
    assert_eq!(bridge.finish(), Vec::<Envelope>::new());
}

#[test]
fn requests_before_hello_are_refused() {
    let sandbox = Sandbox::new();
    let mut bridge = RawBridge::start(&sandbox);
    match bridge.request(Body::ListSessions(ListSessions {})) {
        Body::Error(error) => {
            assert_eq!(error.code(), neno_proto::ErrorCode::UnexpectedMessage)
        }
        other => panic!("expected an error, got {other:?}"),
    }
    bridge.hello();
    match bridge.request(Body::GetStorage(GetStorage {})) {
        Body::Storage(_) => {}
        other => panic!("expected Storage, got {other:?}"),
    }
}

/// The Client's heartbeat: a bridge answers `Ping` with `Pong`, before and
/// between other requests, and a Ping doesn't keep the channel from
/// becoming a terminal channel.
#[test]
fn pings_are_answered_with_pongs() {
    let sandbox = Sandbox::new();
    let mut bridge = RawBridge::start(&sandbox);
    let hello = bridge.hello();
    assert!(
        hello
            .capabilities
            .iter()
            .any(|c| c == neno_proto::capability::PING),
        "{:?}",
        hello.capabilities
    );
    assert_eq!(bridge.request(Body::Ping(Ping {})), Body::Pong(Pong {}));
    let session = create(&mut bridge, &sandbox, "");
    assert_eq!(bridge.request(Body::Ping(Ping {})), Body::Pong(Pong {}));

    let mut terminal = RawBridge::start(&sandbox);
    terminal.hello();
    assert_eq!(terminal.request(Body::Ping(Ping {})), Body::Pong(Pong {}));
    match terminal.request(Body::Attach(Attach {
        session_id: session.session_id,
        ..Attach::default()
    })) {
        Body::Attached(_) => {}
        other => panic!("expected Attached, got {other:?}"),
    }
}

fn create(bridge: &mut RawBridge, sandbox: &Sandbox, name: &str) -> SessionSummary {
    let reply = bridge.request(Body::CreateSession(CreateSession {
        cols: 100,
        rows: 30,
        name: name.to_owned(),
        ..CreateSession::default()
    }));
    match reply {
        Body::SessionCreated(SessionCreated {
            session: Some(session),
        }) => {
            sandbox.track(&session.session_id);
            *session
        }
        other => panic!("expected SessionCreated, got {other:?}"),
    }
}

fn list(bridge: &mut RawBridge) -> Vec<SessionSummary> {
    match bridge.request(Body::ListSessions(ListSessions {})) {
        Body::SessionList(list) => list.sessions,
        other => panic!("expected SessionList, got {other:?}"),
    }
}

#[test]
fn creates_and_lists_sessions() {
    let sandbox = Sandbox::new();
    let mut bridge = RawBridge::start(&sandbox);
    bridge.hello();
    assert_eq!(list(&mut bridge), Vec::new());
    let created = create(&mut bridge, &sandbox, "build");
    assert_eq!(created.name, "build");
    assert_eq!(created.state(), SessionState::Running);
    assert_eq!(created.release_id, version_field(&sandbox, "release-id"));
    assert!(sandbox.worker_pid(&created.session_id).is_some());
    let other = create(&mut bridge, &sandbox, "");
    let listed = list(&mut bridge);
    let find = |id: &str| listed.iter().find(|s| s.session_id == id).cloned();
    assert_eq!(listed.len(), 2);
    assert_eq!(find(&created.session_id).unwrap().name, "build");
    assert_eq!(find(&other.session_id).unwrap().name, "");
    assert!(listed.iter().all(|s| s.attachers == Some(0)), "{listed:?}");
    // The `session list` command sees the same Sessions.
    assert!(sandbox.listed(&created.session_id).is_some());
    // The workers it started don't hold the channel open: stdout ends when
    // the Client closes stdin.
    assert_eq!(bridge.finish(), Vec::<Envelope>::new());
}

#[test]
fn bad_requests_are_refused_with_their_codes() {
    let sandbox = Sandbox::new();
    let mut bridge = RawBridge::start(&sandbox);
    bridge.hello();
    let code = |body: Body| match body {
        Body::Error(error) => error.code(),
        other => panic!("expected an error, got {other:?}"),
    };
    let too_wide = bridge.request(Body::CreateSession(CreateSession {
        cols: 5000,
        rows: 24,
        name: String::new(),
        ..CreateSession::default()
    }));
    assert_eq!(code(too_wide), ErrorCode::InvalidArgument);
    let missing = bridge.request(Body::Terminate(Terminate {
        session_id: "0123456789abcdef".to_owned(),
    }));
    assert_eq!(code(missing), ErrorCode::NoSuchSession);
    let bad_id = bridge.request(Body::RenameSession(RenameSession {
        name: "x".to_owned(),
        session_id: "../etc".to_owned(),
    }));
    assert_eq!(code(bad_id), ErrorCode::InvalidArgument);
    // A control channel can't become a terminal channel.
    let attach = bridge.request(Body::Attach(Attach {
        session_id: "0123456789abcdef".to_owned(),
        ..Attach::default()
    }));
    assert_eq!(code(attach), ErrorCode::UnexpectedMessage);
}

#[test]
fn renames_and_terminates_sessions_by_id() {
    let sandbox = Sandbox::new();
    let mut bridge = RawBridge::start(&sandbox);
    bridge.hello();
    let session = create(&mut bridge, &sandbox, "");
    match bridge.request(Body::RenameSession(RenameSession {
        name: "logs".to_owned(),
        session_id: session.session_id.clone(),
    })) {
        Body::SessionInfo(info) => assert_eq!(info.name, "logs"),
        other => panic!("expected SessionInfo, got {other:?}"),
    }
    assert_eq!(list(&mut bridge)[0].name, "logs");
    match bridge.request(Body::Terminate(Terminate {
        session_id: session.session_id.clone(),
    })) {
        Body::SessionEnded(ended) => assert!(ended.terminated),
        other => panic!("expected SessionEnded, got {other:?}"),
    }
    assert_eq!(list(&mut bridge), Vec::new());
}

#[test]
fn new_sessions_are_refused_over_the_storage_quota() {
    let sandbox = Sandbox::new();
    let mut roomy = RawBridge::start(&sandbox);
    roomy.hello();
    create(&mut roomy, &sandbox, "");
    let mut full =
        RawBridge::spawn(
            sandbox
                .server()
                .args(["bridge", "--stdio", "--storage-quota", "1"]),
        );
    full.hello();
    match full.request(Body::GetStorage(GetStorage {})) {
        Body::Storage(storage) => {
            assert!(storage.used > 1, "{storage:?}");
            assert_eq!(storage.quota, 1);
        }
        other => panic!("expected Storage, got {other:?}"),
    }
    match full.request(Body::CreateSession(CreateSession {
        cols: 80,
        rows: 24,
        name: String::new(),
        ..CreateSession::default()
    })) {
        Body::Error(error) => {
            assert_eq!(error.code(), ErrorCode::StorageFull);
            assert!(error.message.contains("quota"), "{}", error.message);
        }
        other => panic!("expected StorageFull, got {other:?}"),
    }
    assert_eq!(list(&mut full).len(), 1);
    // The default quota (2 GiB) has room.
    match roomy.request(Body::GetStorage(GetStorage {})) {
        Body::Storage(storage) => assert_eq!(storage.quota, 2 * 1024 * 1024 * 1024),
        other => panic!("expected Storage, got {other:?}"),
    }
}

/// A control channel serves a bounded number of requests at once: past
/// that, a request is refused as busy at once, and every request gets
/// exactly one reply.
#[test]
fn a_control_channel_refuses_requests_beyond_its_limit_as_busy() {
    let sandbox = Sandbox::new();
    let mut bridge = RawBridge::start(&sandbox);
    bridge.hello();
    let count = 200;
    for request_id in 1000..1000 + count {
        bridge.send(&Envelope::request(
            request_id,
            Body::Diagnose(neno_proto::Diagnose::default()),
        ));
    }
    let replies = bridge.finish();
    let mut ids: Vec<u64> = replies.iter().map(|reply| reply.request_id).collect();
    ids.sort_unstable();
    assert_eq!(ids, (1000..1000 + count).collect::<Vec<_>>());
    let busy = replies
        .iter()
        .filter(|reply| {
            matches!(&reply.body, Some(Body::Error(error)) if error.code() == ErrorCode::Busy)
        })
        .count();
    assert!(busy > 0, "nothing was refused as busy");
    assert!(busy < count as usize, "everything was refused");
}
