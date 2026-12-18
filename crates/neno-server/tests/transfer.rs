//! `neno-server transfer --stdio` from the outside: raw frames on its
//! standard streams, as an SSH exec channel would carry them, and the files
//! that end up on the Host.

mod common;

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use common::{Collected, Sandbox};
use neno_proto::{
    Body, CancelTransfer, Envelope, ErrorCode, FileAck, FileData, GetEnd, GetFile, Hello, IfExists,
    MAX_FILE_DATA, PROTOCOL_REVISION, PutDone, PutEnd, PutFile, PutReady, read_frame, write_frame,
};
use sha2::{Digest, Sha256};

/// A running `neno-server transfer --stdio`, spoken to frame by frame.
struct RawTransfer {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    stderr: Collected,
    next_request: u64,
}

impl RawTransfer {
    fn start(sandbox: &Sandbox) -> RawTransfer {
        RawTransfer::start_with(sandbox, &[])
    }

    fn start_with(sandbox: &Sandbox, args: &[&str]) -> RawTransfer {
        let mut child = sandbox
            .server()
            .args(["transfer", "--stdio"])
            .args(args)
            .current_dir(&sandbox.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run neno-server transfer");
        let mut transfer = RawTransfer {
            stdin: child.stdin.take(),
            stdout: child.stdout.take().unwrap(),
            stderr: Collected::collect(child.stderr.take().unwrap()),
            child,
            next_request: 1,
        };
        let hello = match transfer.request(Body::Hello(client_hello())) {
            Body::Hello(hello) => hello,
            other => panic!("expected Hello, got {other:?}"),
        };
        assert!(
            hello
                .capabilities
                .iter()
                .any(|c| c == neno_proto::capability::TRANSFER),
            "{hello:?}"
        );
        transfer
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
                "neno-server wrote something that isn't a frame: {error}; stderr: {}",
                self.stderr.text()
            )
        })
    }

    fn next(&mut self) -> Envelope {
        self.receive().unwrap_or_else(|| {
            panic!(
                "neno-server closed its stdout; stderr: {}",
                self.stderr.text()
            )
        })
    }

    /// Starts a request and returns its ID.
    fn start_request(&mut self, body: Body) -> u64 {
        let request_id = self.next_request;
        self.next_request += 1;
        self.send(&Envelope::request(request_id, body));
        request_id
    }

    /// Sends a request and returns the first reply to it.
    fn request(&mut self, body: Body) -> Body {
        let request_id = self.start_request(body);
        self.reply_to(request_id)
    }

    /// The next message for `request_id`, skipping acknowledgements.
    fn reply_to(&mut self, request_id: u64) -> Body {
        loop {
            let envelope = self.next();
            match envelope.body {
                Some(Body::FileAck(_)) => continue,
                Some(body) if envelope.request_id == request_id => return body,
                _ => continue,
            }
        }
    }

    /// Starts an upload; returns its request ID and the reply.
    fn put(&mut self, put: PutFile) -> (u64, Body) {
        let request_id = self.start_request(Body::PutFile(put));
        (request_id, self.reply_to(request_id))
    }

    /// Sends `data` as the upload's bytes from `offset`.
    fn send_data(&mut self, request_id: u64, offset: u64, data: &[u8]) {
        for (i, chunk) in data.chunks(MAX_FILE_DATA).enumerate() {
            self.send(&Envelope::request(
                request_id,
                Body::FileData(FileData {
                    offset: offset + (i * MAX_FILE_DATA) as u64,
                    data: chunk.to_vec(),
                }),
            ));
        }
    }

    fn end(&mut self, request_id: u64, sha256: Vec<u8>) -> Body {
        self.send(&Envelope::request(
            request_id,
            Body::PutEnd(PutEnd { sha256 }),
        ));
        self.reply_to(request_id)
    }

    /// Uploads `data` whole; returns the final reply.
    fn upload(&mut self, put: PutFile, data: &[u8]) -> Body {
        let (request_id, reply) = self.put(put);
        let offset = match reply {
            Body::PutReady(PutReady { offset, .. }) => offset,
            other => return other,
        };
        self.send_data(request_id, offset, &data[offset as usize..]);
        self.end(request_id, sha256(data))
    }
}

impl Drop for RawTransfer {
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

fn sha256(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}

/// Bytes that aren't all alike, so a misplaced chunk changes the digest.
fn content(len: usize) -> Vec<u8> {
    let mut state: u32 = 0x1234_5678;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

fn put(transfer_id: &str, path: &Path, name: &str, size: usize) -> PutFile {
    PutFile {
        transfer_id: transfer_id.to_owned(),
        path: path.as_os_str().as_encoded_bytes().to_vec(),
        name: name.to_owned(),
        size: size as u64,
        ..PutFile::default()
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// The names in `dir`, sorted.
fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn error_code(body: &Body) -> ErrorCode {
    match body {
        Body::Error(error) => error.code(),
        other => panic!("expected an error, got {other:?}"),
    }
}

#[test]
fn an_upload_arrives_verified_and_private() {
    let sandbox = Sandbox::new();
    let dir = sandbox.home.join("work");
    fs::create_dir(&dir).unwrap();
    let data = content(3 * MAX_FILE_DATA + 1000);
    let mut transfer = RawTransfer::start(&sandbox);

    let reply = transfer.upload(put("t0000001", &dir, "report.bin", data.len()), &data);

    let target = dir.join("report.bin");
    assert_eq!(
        reply,
        Body::PutDone(PutDone {
            path: target.as_os_str().as_encoded_bytes().to_vec(),
            size: data.len() as u64,
        })
    );
    assert_eq!(fs::read(&target).unwrap(), data);
    assert_eq!(mode(&target), 0o600);
    assert_eq!(listing(&dir), ["report.bin"], "no partial file is left");
}

#[test]
fn an_upload_can_name_its_file() {
    let sandbox = Sandbox::new();
    let data = content(1000);
    let mut transfer = RawTransfer::start(&sandbox);
    fs::create_dir(sandbox.home.join("in")).unwrap();

    // `~/…` and relative paths are in the home directory; a path that isn't
    // a directory is the file's own path.
    let reply = transfer.upload(
        put(
            "t0000001",
            Path::new("~/in/renamed.bin"),
            "ignored",
            data.len(),
        ),
        &data,
    );
    assert!(matches!(reply, Body::PutDone(_)), "{reply:?}");
    assert_eq!(fs::read(sandbox.home.join("in/renamed.bin")).unwrap(), data);

    let reply = transfer.upload(put("t0000002", Path::new("in"), "x.bin", 10), &data[..10]);
    assert!(matches!(reply, Body::PutDone(_)), "{reply:?}");
    assert_eq!(
        fs::read(sandbox.home.join("in/x.bin")).unwrap(),
        &data[..10]
    );

    // A missing directory is not created.
    let (_, reply) = transfer.put(put("t0000003", Path::new("nowhere/f.bin"), "f", 10));
    assert_eq!(error_code(&reply), ErrorCode::NoSuchFile);
    assert!(!sandbox.home.join("nowhere").exists());
}

#[test]
fn a_damaged_upload_is_thrown_away() {
    let sandbox = Sandbox::new();
    let data = content(MAX_FILE_DATA + 10);
    let mut transfer = RawTransfer::start(&sandbox);

    let (request_id, reply) = transfer.put(put("t0000001", &sandbox.home, "f.bin", data.len()));
    assert!(matches!(reply, Body::PutReady(PutReady { offset: 0, .. })));
    transfer.send_data(request_id, 0, &data);
    let reply = transfer.end(request_id, sha256(b"something else"));

    assert_eq!(error_code(&reply), ErrorCode::DigestMismatch);
    assert!(!sandbox.home.join("f.bin").exists());
    assert!(
        !listing(&sandbox.home).iter().any(|n| n.contains("neno")),
        "{:?}",
        listing(&sandbox.home)
    );
}

#[test]
fn an_existing_file_is_never_overwritten_without_a_decision() {
    let sandbox = Sandbox::new();
    let target = sandbox.home.join("notes.txt");
    fs::write(&target, "keep me").unwrap();
    let data = content(5000);
    let mut transfer = RawTransfer::start(&sandbox);

    // Refused before any data moves.
    let (_, reply) = transfer.put(put("t0000001", &sandbox.home, "notes.txt", data.len()));
    assert_eq!(error_code(&reply), ErrorCode::FileExists);
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep me");

    // Keep both: the new file gets a free name.
    let mut keep_both = put("t0000002", &sandbox.home, "notes.txt", data.len());
    keep_both.if_exists = IfExists::KeepBoth as i32;
    let reply = transfer.upload(keep_both, &data);
    let kept = sandbox.home.join("notes-1.txt");
    assert_eq!(
        reply,
        Body::PutDone(PutDone {
            path: kept.as_os_str().as_encoded_bytes().to_vec(),
            size: data.len() as u64
        })
    );
    assert_eq!(fs::read(&kept).unwrap(), data);
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep me");

    // A file that appears while the data is on its way isn't overwritten
    // either; what arrived stays for a retry once the user decides.
    let late = sandbox.home.join("late.bin");
    let (request_id, _) = transfer.put(put("t0000003", &sandbox.home, "late.bin", data.len()));
    transfer.send_data(request_id, 0, &data);
    fs::write(&late, "came first").unwrap();
    let reply = transfer.end(request_id, sha256(&data));
    assert_eq!(error_code(&reply), ErrorCode::FileExists);
    assert_eq!(fs::read_to_string(&late).unwrap(), "came first");

    // The user decides to overwrite: the retry resumes at the end.
    let mut replace = put("t0000003", &sandbox.home, "late.bin", data.len());
    replace.if_exists = IfExists::Replace as i32;
    let (request_id, reply) = transfer.put(replace);
    assert!(
        matches!(reply, Body::PutReady(PutReady { offset, .. }) if offset == data.len() as u64),
        "{reply:?}"
    );
    let reply = transfer.end(request_id, sha256(&data));
    assert!(matches!(reply, Body::PutDone(_)), "{reply:?}");
    assert_eq!(fs::read(&late).unwrap(), data);
    assert_eq!(mode(&late), 0o600);
    assert_eq!(
        listing(&sandbox.home)
            .into_iter()
            .filter(|n| !n.starts_with(".bash"))
            .collect::<Vec<_>>(),
        ["late.bin", "notes-1.txt", "notes.txt"]
    );
}

#[test]
fn an_interrupted_upload_resumes_where_it_stopped() {
    let sandbox = Sandbox::new();
    let dir = sandbox.home.join("big");
    fs::create_dir(&dir).unwrap();
    let data = content(4 * MAX_FILE_DATA);
    let half = 2 * MAX_FILE_DATA;

    let mut first = RawTransfer::start(&sandbox);
    let (request_id, _) = first.put(put("resume-01", &dir, "big.bin", data.len()));
    first.send_data(request_id, 0, &data[..half]);
    // Both pieces were written before the link drops.
    let mut acked = 0;
    while acked < half as u64 {
        if let Some(Body::FileAck(FileAck { offset })) = first.next().body {
            acked = offset;
        }
    }
    drop(first);
    assert!(!dir.join("big.bin").exists());

    let mut second = RawTransfer::start(&sandbox);
    let reply = second.upload(put("resume-01", &dir, "big.bin", data.len()), &data);
    assert!(matches!(reply, Body::PutDone(_)), "{reply:?}");
    assert_eq!(fs::read(dir.join("big.bin")).unwrap(), data);
    assert_eq!(listing(&dir), ["big.bin"]);

    // Another Transfer ID starts from the beginning.
    let (_, reply) = second.put(put("resume-02", &dir, "other.bin", data.len()));
    assert!(matches!(reply, Body::PutReady(PutReady { offset: 0, .. })));
}

#[test]
fn a_resume_whose_source_changed_starts_again() {
    let sandbox = Sandbox::new();
    let old = content(2 * MAX_FILE_DATA);
    let mut new = old.clone();
    new[10] ^= 0xff;

    let mut first = RawTransfer::start(&sandbox);
    let (request_id, _) = first.put(put("resume-01", &sandbox.home, "f.bin", old.len()));
    first.send_data(request_id, 0, &old[..MAX_FILE_DATA]);
    while !matches!(first.next().body, Some(Body::FileAck(_))) {}
    drop(first);

    // Resuming with the changed file's digest: the Host notices.
    let mut second = RawTransfer::start(&sandbox);
    let reply = second.upload(put("resume-01", &sandbox.home, "f.bin", new.len()), &new);
    assert_eq!(error_code(&reply), ErrorCode::DigestMismatch);
    // `restart` throws the partial file away up front.
    let mut restart = put("resume-01", &sandbox.home, "f.bin", new.len());
    restart.restart = true;
    let reply = second.upload(restart, &new);
    assert!(matches!(reply, Body::PutDone(_)), "{reply:?}");
    assert_eq!(fs::read(sandbox.home.join("f.bin")).unwrap(), new);
}

#[test]
fn a_cancelled_upload_leaves_nothing_behind() {
    let sandbox = Sandbox::new();
    let data = content(3 * MAX_FILE_DATA);
    let mut transfer = RawTransfer::start(&sandbox);

    let (request_id, _) = transfer.put(put("cancel-01", &sandbox.home, "f.bin", data.len()));
    transfer.send_data(request_id, 0, &data[..MAX_FILE_DATA]);
    transfer.send(&Envelope::request(
        request_id,
        Body::CancelTransfer(CancelTransfer {}),
    ));
    assert_eq!(
        transfer.reply_to(request_id),
        Body::TransferCancelled(neno_proto::TransferCancelled {})
    );
    assert!(
        !listing(&sandbox.home)
            .iter()
            .any(|n| n.contains("f.bin") || n.contains("neno")),
        "{:?}",
        listing(&sandbox.home)
    );
    // The channel goes on.
    let reply = transfer.upload(put("cancel-02", &sandbox.home, "g.bin", 3), b"abc");
    assert!(matches!(reply, Body::PutDone(_)), "{reply:?}");
}

#[test]
fn drops_go_to_their_session_s_private_folder_within_the_quota() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let data = content(100_000);
    let mut transfer = RawTransfer::start(&sandbox);

    let mut drop_put = put("drop-0001", Path::new("/ignored"), "shot.png", data.len());
    drop_put.drop_session_id = session.clone();
    drop_put.if_exists = IfExists::KeepBoth as i32;
    let Body::PutDone(done) = transfer.upload(drop_put.clone(), &data) else {
        panic!("the Drop failed");
    };
    let path = std::path::PathBuf::from(String::from_utf8(done.path).unwrap());
    assert!(
        path.starts_with(sandbox.cache_home.join("neno/machines")),
        "{path:?}"
    );
    assert!(
        path.ends_with(format!("drops/{session}/shot.png")),
        "{path:?}"
    );
    assert_eq!(fs::read(&path).unwrap(), data);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);

    // A second Drop with the same name is kept beside it.
    drop_put.transfer_id = "drop-0002".to_owned();
    let Body::PutDone(done) = transfer.upload(drop_put.clone(), &data) else {
        panic!("the second Drop failed");
    };
    assert!(
        String::from_utf8(done.path)
            .unwrap()
            .ends_with("shot-1.png")
    );

    // Unknown Sessions get no Drops folder.
    let mut stray = drop_put.clone();
    stray.drop_session_id = "0123456789abcdef0123456789abcdef".to_owned();
    stray.transfer_id = "drop-0003".to_owned();
    let (_, reply) = transfer.put(stray);
    let code = error_code(&reply);
    assert!(
        code == ErrorCode::NoSuchSession || code == ErrorCode::InvalidArgument,
        "{reply:?}"
    );

    // Drops count against the total storage quota.
    let used: u64 = 2 * data.len() as u64;
    let mut small = RawTransfer::start_with(
        &sandbox,
        &[
            "--storage-quota",
            &(used + 2 * data.len() as u64 + 64 * 1024).to_string(),
        ],
    );
    drop_put.transfer_id = "drop-0004".to_owned();
    drop_put.size = 4 * data.len() as u64;
    let (_, reply) = small.put(drop_put);
    assert_eq!(error_code(&reply), ErrorCode::StorageFull, "{reply:?}");
    assert_eq!(
        listing(path.parent().unwrap()),
        ["shot-1.png", "shot.png"],
        "a refused Drop leaves no partial file"
    );
}

/// Drops `data` as `name` (in `folder` inside the Drops folder) for
/// `session`; returns where it landed.
fn drop_file(
    transfer: &mut RawTransfer,
    id: &str,
    session: &str,
    folder: &str,
    name: &str,
    data: &[u8],
) -> std::path::PathBuf {
    let mut drop_put = put(id, Path::new(""), name, data.len());
    drop_put.drop_session_id = session.to_owned();
    drop_put.drop_folder = folder.as_bytes().to_vec();
    match transfer.upload(drop_put, data) {
        Body::PutDone(done) => std::path::PathBuf::from(String::from_utf8(done.path).unwrap()),
        other => panic!("the Drop failed: {other:?}"),
    }
}

#[test]
fn a_folder_dropped_whole_keeps_its_layout() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut transfer = RawTransfer::start(&sandbox);
    let top = drop_file(
        &mut transfer,
        "drop-0001",
        &session,
        "",
        "notes.txt",
        b"top",
    );
    let drops = top.parent().unwrap().to_owned();
    let deep = drop_file(
        &mut transfer,
        "drop-0002",
        &session,
        "project/src",
        "main.rs",
        b"fn",
    );
    assert_eq!(deep, drops.join("project/src/main.rs"));
    assert_eq!(fs::read(&deep).unwrap(), b"fn");
    assert_eq!(mode(&drops.join("project")), 0o700);
    assert_eq!(mode(&drops.join("project/src")), 0o700);

    // Nothing escapes the Drops folder.
    for (id, folder) in [
        ("drop-0003", "../escape"),
        ("drop-0004", "a/../../b"),
        ("drop-0005", "./."),
    ] {
        let mut drop_put = put(id, Path::new(""), "x", 1);
        drop_put.drop_session_id = session.clone();
        drop_put.drop_folder = folder.as_bytes().to_vec();
        let (_, reply) = transfer.put(drop_put);
        assert_eq!(
            error_code(&reply),
            ErrorCode::InvalidArgument,
            "{folder}: {reply:?}"
        );
    }
    assert_eq!(listing(&drops), ["notes.txt", "project"]);
}

#[test]
fn a_new_drop_folder_never_shares_a_name() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut transfer = RawTransfer::start(&sandbox);
    let mut new_folder = |id: &str, data: &[u8]| {
        let mut drop_put = put(id, Path::new(""), "a.txt", data.len());
        drop_put.drop_session_id = session.clone();
        drop_put.drop_folder = b"shots/2024".to_vec();
        drop_put.drop_folder_new = true;
        match transfer.upload(drop_put, data) {
            Body::PutDone(done) => std::path::PathBuf::from(String::from_utf8(done.path).unwrap()),
            other => panic!("the Drop failed: {other:?}"),
        }
    };
    let first = new_folder("drop-0001", b"one");
    let second = new_folder("drop-0002", b"two");
    assert!(first.ends_with("shots/2024/a.txt"), "{first:?}");
    assert!(second.ends_with("shots-1/2024/a.txt"), "{second:?}");
    assert_eq!(fs::read(&first).unwrap(), b"one");
    assert_eq!(fs::read(&second).unwrap(), b"two");
}

#[test]
fn a_session_s_drops_go_when_it_ends() {
    let sandbox = Sandbox::new();
    let mut transfer = RawTransfer::start(&sandbox);

    // Terminated while running.
    let running = sandbox.create_session();
    let dropped = drop_file(&mut transfer, "drop-0001", &running, "", "a.txt", b"a");
    let output = sandbox.run(&["session", "terminate", &running]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        !dropped.parent().unwrap().exists(),
        "the Drops folder is gone"
    );

    // Its shell exited.
    let exited = sandbox.create_session();
    let dropped = drop_file(&mut transfer, "drop-0002", &exited, "", "b.txt", b"b");
    let mut attacher = sandbox.attach(&exited);
    attacher.type_bytes(b"exit\r");
    attacher.wait();
    common::wait_for("the Drops folder to go", || {
        (!dropped.parent().unwrap().exists()).then_some(())
    });

    // Interrupted (its worker was killed), then terminated.
    let interrupted = sandbox.create_session();
    let dropped = drop_file(&mut transfer, "drop-0003", &interrupted, "", "c.txt", b"c");
    let worker = sandbox.worker_pid(&interrupted).unwrap();
    common::kill(worker, "KILL");
    common::wait_for("the worker to die", || {
        (!common::is_running(worker)).then_some(())
    });
    let output = sandbox.run(&["session", "terminate", &interrupted]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        !dropped.parent().unwrap().exists(),
        "the Drops folder is gone"
    );
}

/// Sets when `path` last changed to `age` ago.
fn age(path: &Path, age: std::time::Duration) {
    let file = fs::File::open(path).unwrap();
    file.set_modified(std::time::SystemTime::now() - age)
        .unwrap();
}

#[test]
fn old_drops_go_when_a_client_connects() {
    const DAY: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut transfer = RawTransfer::start(&sandbox);
    let old = drop_file(&mut transfer, "drop-0001", &session, "", "old.txt", b"old");
    let fresh = drop_file(
        &mut transfer,
        "drop-0002",
        &session,
        "",
        "fresh.txt",
        b"new",
    );
    let old_folder = drop_file(&mut transfer, "drop-0003", &session, "old-dir", "x", b"x");
    let mixed_folder = drop_file(&mut transfer, "drop-0004", &session, "mixed", "x", b"x");
    let mixed_fresh = drop_file(&mut transfer, "drop-0005", &session, "mixed", "y", b"y");
    let drops = old.parent().unwrap().to_owned();
    age(&old, 8 * DAY);
    age(&old_folder, 8 * DAY);
    age(old_folder.parent().unwrap(), 8 * DAY);
    age(&mixed_folder, 8 * DAY);
    age(&fresh, 6 * DAY);
    // A Session that is gone left its Drops behind.
    let ended = drops
        .parent()
        .unwrap()
        .join("0123456789abcdef0123456789abcdef");
    fs::create_dir_all(&ended).unwrap();
    fs::write(ended.join("left.txt"), b"left").unwrap();

    let mut bridge = sandbox
        .server()
        .args(["bridge", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = bridge.stdin.take().unwrap();
    write_frame(
        &mut stdin,
        &Envelope::request(1, Body::Hello(client_hello())),
    )
    .unwrap();
    stdin.flush().unwrap();
    let reply = read_frame(bridge.stdout.as_mut().unwrap())
        .unwrap()
        .unwrap();
    assert!(matches!(reply.body, Some(Body::Hello(_))), "{reply:?}");

    common::wait_for("old Drops to go", || {
        (!old.exists() && !ended.exists()).then_some(())
    });
    assert!(!old_folder.parent().unwrap().exists());
    assert!(fresh.exists(), "Drops younger than seven days stay");
    assert!(
        mixed_folder.exists() && mixed_fresh.exists(),
        "a folder goes whole or not at all"
    );
    drop(stdin);
    let _ = bridge.wait();
}

/// Reads a download to its end, acknowledging every piece; returns the
/// bytes, the digest, and the most bytes ever unacknowledged.
fn receive_download(
    transfer: &mut RawTransfer,
    request_id: u64,
    mut offset: u64,
) -> (Vec<u8>, Vec<u8>, u64) {
    let mut data = Vec::new();
    let mut in_flight_max = 0;
    loop {
        let envelope = transfer.next();
        assert_eq!(envelope.request_id, request_id, "{envelope:?}");
        match envelope.body.unwrap() {
            Body::FileData(piece) => {
                assert_eq!(piece.offset, offset);
                offset += piece.data.len() as u64;
                in_flight_max = in_flight_max.max(piece.data.len() as u64);
                data.extend_from_slice(&piece.data);
                transfer.send(&Envelope::request(
                    request_id,
                    Body::FileAck(FileAck { offset }),
                ));
            }
            Body::GetEnd(GetEnd { sha256 }) => return (data, sha256, in_flight_max),
            other => panic!("unexpected {other:?}"),
        }
    }
}

#[test]
fn a_download_sends_the_file_and_its_digest() {
    let sandbox = Sandbox::new();
    let data = content(5 * MAX_FILE_DATA + 7);
    fs::write(sandbox.home.join("result.bin"), &data).unwrap();
    let mut transfer = RawTransfer::start(&sandbox);

    let request_id = transfer.start_request(Body::GetFile(GetFile {
        path: b"result.bin".to_vec(),
        ..GetFile::default()
    }));
    let Body::GetReady(ready) = transfer.reply_to(request_id) else {
        panic!("no GetReady");
    };
    assert_eq!(ready.size, data.len() as u64);
    assert_eq!(
        ready.path,
        sandbox
            .home
            .join("result.bin")
            .as_os_str()
            .as_encoded_bytes()
    );
    let (received, digest, _) = receive_download(&mut transfer, request_id, 0);
    assert_eq!(received, data);
    assert_eq!(digest, sha256(&data));

    // Resuming from an offset sends the rest, and the whole file's digest.
    let offset = 2 * MAX_FILE_DATA as u64 + 3;
    let request_id = transfer.start_request(Body::GetFile(GetFile {
        path: b"~/result.bin".to_vec(),
        offset,
        expect_size: ready.size,
        expect_modified_ns: ready.modified_ns,
        ..GetFile::default()
    }));
    assert!(matches!(transfer.reply_to(request_id), Body::GetReady(_)));
    let (received, digest, _) = receive_download(&mut transfer, request_id, offset);
    assert_eq!(received, &data[offset as usize..]);
    assert_eq!(digest, sha256(&data));
}

#[test]
fn a_download_never_runs_ahead_of_the_window() {
    let sandbox = Sandbox::new();
    let data = content(20 * MAX_FILE_DATA);
    fs::write(sandbox.home.join("big.bin"), &data).unwrap();
    let mut transfer = RawTransfer::start(&sandbox);
    let window = 2 * MAX_FILE_DATA as u64;

    let request_id = transfer.start_request(Body::GetFile(GetFile {
        path: b"big.bin".to_vec(),
        window,
        ..GetFile::default()
    }));
    assert!(matches!(transfer.reply_to(request_id), Body::GetReady(_)));
    // Without acknowledgements, exactly one window arrives and then nothing.
    let mut received = 0u64;
    while received < window {
        match transfer.next().body.unwrap() {
            Body::FileData(piece) => received += piece.data.len() as u64,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(received, window);
    // A cancel stops it.
    transfer.send(&Envelope::request(
        request_id,
        Body::CancelTransfer(CancelTransfer {}),
    ));
    assert_eq!(
        transfer.next().body.unwrap(),
        Body::TransferCancelled(neno_proto::TransferCancelled {}),
        "nothing more was sent past the window"
    );
}

#[test]
fn downloads_refuse_what_they_cannot_send_whole() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.home.join("f.bin"), content(1000)).unwrap();
    let mut transfer = RawTransfer::start(&sandbox);
    let get = |path: &str| {
        Body::GetFile(GetFile {
            path: path.as_bytes().to_vec(),
            ..GetFile::default()
        })
    };

    assert_eq!(
        error_code(&transfer.request(get("missing"))),
        ErrorCode::NoSuchFile
    );
    assert_eq!(error_code(&transfer.request(get("~"))), ErrorCode::NotAFile);
    // A resume of a file that changed since.
    let changed = transfer.request(Body::GetFile(GetFile {
        path: b"f.bin".to_vec(),
        offset: 10,
        expect_size: 999,
        ..GetFile::default()
    }));
    assert_eq!(error_code(&changed), ErrorCode::FileChanged);
}

#[test]
fn hello_comes_first() {
    let sandbox = Sandbox::new();
    let mut child = sandbox
        .server()
        .args(["transfer", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    write_frame(
        &mut stdin,
        &Envelope::request(1, Body::GetFile(GetFile::default())),
    )
    .unwrap();
    let reply = read_frame(&mut stdout).unwrap().unwrap();
    assert_eq!(reply.request_id, 1);
    assert_eq!(
        error_code(&reply.body.unwrap()),
        ErrorCode::UnexpectedMessage
    );
    drop(stdin);
    assert!(child.wait().unwrap().success());
}
