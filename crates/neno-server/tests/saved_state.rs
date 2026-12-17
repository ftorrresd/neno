//! A Session's screen and scrollback are saved in its state directory as a
//! snapshot and a journal, and `neno-server session export` prints them as
//! plain terminal output, also once the worker is gone.

mod common;

use std::fs;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Output;
use std::thread;
use std::time::{Duration, SystemTime};

use common::{Sandbox, TIMEOUT, kill, wait_for};
use neno_proto::{
    Attach, Body, Digest, Envelope, GetDigest, Hello, Input, PROTOCOL_REVISION, Resize, read_frame,
    write_frame,
};

/// The Session's state directory.
fn session_dir(sandbox: &Sandbox, session: &str) -> PathBuf {
    let machines = sandbox.state_home.join("neno/machines");
    let machine = fs::read_dir(&machines).unwrap().next().unwrap().unwrap();
    machine.path().join("sessions").join(session)
}

/// The names of the saved files (snapshots, journals and anything
/// temporary) in a Session directory, sorted.
fn saved_files(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| {
            name.starts_with("snapshot.") || name.starts_with("journal.") || name.contains("tmp")
        })
        .collect();
    names.sort();
    names
}

/// Each file in a Session directory with its size and modification time.
fn file_states(dir: &std::path::Path) -> Vec<(String, u64, SystemTime)> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            (
                entry.file_name().into_string().unwrap(),
                meta.len(),
                meta.modified().unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

/// Whether a journal holds no records: its header is all there is. A
/// header is the magic, a 4-byte big-endian length, that much JSON and a
/// 4-byte checksum.
fn journal_is_empty(path: &std::path::Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    bytes.len() >= 12
        && bytes.len() == 16 + u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize
}

/// Waits until the Session's screen is saved in one snapshot and an empty
/// journal after it (no event since), and returns the snapshot's name.
fn wait_for_settled_snapshot(dir: &std::path::Path, not: Option<&str>) -> String {
    wait_for("a snapshot of the current screen", || {
        let files = saved_files(dir);
        let [journal, snapshot] = &files[..] else {
            return None;
        };
        let position = snapshot.strip_prefix("snapshot.")?;
        (journal.strip_prefix("journal.") == Some(position)
            && Some(snapshot.as_str()) != not
            && journal_is_empty(&dir.join(journal)))
        .then(|| snapshot.clone())
    })
}

/// Runs `neno-server session export`.
fn export(sandbox: &Sandbox, session: &str) -> Output {
    sandbox.run(&["session", "export", session])
}

/// The screen and scrollback an 80×24 terminal shows after the export's
/// output, which must have succeeded.
fn exported_text(sandbox: &Sandbox, session: &str) -> String {
    let output = export(sandbox, session);
    assert!(output.status.success(), "export failed: {output:?}");
    common::screen_of(&output.stdout)
}

/// Runs `neno-server session export --output FILE` and returns the JSON it
/// prints and the bytes in FILE.
fn export_to_file(sandbox: &Sandbox, session: &str) -> (serde_json::Value, Vec<u8>) {
    let file = sandbox.root.join("export.out");
    let output = sandbox
        .server()
        .args(["session", "export", session, "--output"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(output.status.success(), "export failed: {output:?}");
    let info = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("export printed no JSON ({error}): {output:?}"));
    (info, fs::read(&file).unwrap())
}

/// A connection to a Session's worker, speaking the protocol directly.
struct Client {
    stream: UnixStream,
    next_request: u64,
    /// Everything the shell printed since attaching.
    output: Vec<u8>,
}

impl Client {
    /// Connects, says hello and attaches with this size.
    fn attach(sandbox: &Sandbox, session: &str, cols: u32, rows: u32) -> Client {
        let stream = UnixStream::connect(sandbox.socket_path(session)).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut client = Client {
            stream,
            next_request: 1,
            output: Vec::new(),
        };
        client.request(Body::Hello(Hello {
            release_id: "test".to_owned(),
            protocol_revision: PROTOCOL_REVISION,
            capabilities: Vec::new(),
            snapshot_format: String::new(),
        }));
        client.request(Body::Attach(Attach {
            session_id: session.to_owned(),
            cols,
            rows,
            plain_output: true,
            ..Attach::default()
        }));
        client
    }

    fn send(&mut self, body: Body) -> u64 {
        let request = self.next_request;
        self.next_request += 1;
        write_frame(&mut self.stream, &Envelope::request(request, body)).unwrap();
        request
    }

    /// Sends a request and reads until its reply.
    fn request(&mut self, body: Body) -> Body {
        let request = self.send(body);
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

    fn receive(&mut self) -> Envelope {
        let envelope = read_frame(&mut self.stream)
            .unwrap()
            .expect("the worker closed the connection");
        if let Some(Body::Output(output)) = &envelope.body {
            self.output.extend_from_slice(&output.data);
        }
        envelope
    }

    fn type_bytes(&mut self, bytes: &[u8]) {
        self.send(Body::Input(Input {
            data: bytes.to_vec(),
        }));
    }

    fn resize(&mut self, cols: u32, rows: u32) {
        self.send(Body::Resize(Resize { cols, rows }));
    }

    /// Reads output until the shell printed a line `marker` followed by a
    /// prompt.
    fn wait_for_marker(&mut self, marker: &str) {
        let line = format!("{marker}\r\n");
        loop {
            let output = String::from_utf8_lossy(&self.output);
            if let Some(at) = output.find(&line)
                && output[at..].contains("$ ")
            {
                return;
            }
            self.receive();
        }
    }

    /// The worker's digest of its terminal, and the event it is at.
    fn digest(&mut self) -> Digest {
        match self.request(Body::GetDigest(GetDigest {})) {
            Body::Digest(digest) => digest,
            other => panic!("expected a digest, got {other:?}"),
        }
    }
}

/// Kills the Session's worker with SIGKILL, as if it crashed, and waits
/// until it is gone.
fn kill_worker(sandbox: &Sandbox, session: &str) {
    let worker = sandbox.worker_pid(session).expect("the worker runs");
    kill(worker, "KILL");
    wait_for("the worker to die", || {
        (!common::is_running(worker)).then_some(())
    });
}

#[test]
fn the_export_shows_the_screen_after_the_worker_was_killed() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    attacher.type_bytes(b"echo saved-$((6*7))\n");
    attacher.wait_for_line("the output", |line| line == "saved-42");
    attacher.detach();

    kill_worker(&sandbox, &session);

    let text = exported_text(&sandbox, &session);
    let lines: Vec<&str> = text.lines().collect();
    let echo = lines
        .iter()
        .position(|line| *line == "$ echo saved-$((6*7))")
        .unwrap_or_else(|| panic!("no command line in the export:\n{text}"));
    assert_eq!(lines.get(echo + 1), Some(&"saved-42"), "{text}");
    assert_eq!(lines.last(), Some(&"$"), "{text}");
}

#[test]
fn the_export_recreates_the_saved_terminal_with_its_resizes() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut client = Client::attach(&sandbox, &session, 100, 30);
    client.type_bytes(b"printf '\\033[1;31mred\\033[0m %s\\n' $(seq 1 40); echo first-$((1+1))\n");
    client.wait_for_marker("first-2");
    client.resize(57, 13);
    client.type_bytes(b"printf '%s' $(seq 100 160); echo; echo second-$((2+1))\n");
    client.wait_for_marker("second-3");
    let digest = client.digest();

    kill_worker(&sandbox, &session);

    let (info, output) = export_to_file(&sandbox, &session);
    assert_eq!(info["cols"], 57, "{info}");
    assert_eq!(info["rows"], 13, "{info}");
    assert_eq!(info["generation"], digest.generation, "{info}");
    assert_eq!(info["sequence"], digest.sequence, "{info}");
    let mut copy = neno_vt::Terminal::new(57, 13).unwrap();
    copy.write(&output);
    assert_eq!(
        copy.semantic_digest().unwrap().as_bytes()[..],
        digest.digest[..],
        "the export differs from the worker's terminal; it shows:\n{}",
        copy.screen_text().unwrap()
    );
}

#[test]
fn a_snapshot_replaces_the_journal_while_the_screen_changes_and_idle_sessions_write_nothing() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session_with(|command| {
        command.args(["--snapshot-interval-ms", "300"]);
    });
    let dir = session_dir(&sandbox, &session);
    assert_eq!(saved_files(&dir), ["journal.1.0"]);
    let mut attacher = sandbox.attach(&session);
    attacher.type_bytes(b"echo one-$((0+1))\n");
    attacher.wait_for_line("the first output", |line| line == "one-1");

    let first = wait_for_settled_snapshot(&dir, None);

    let idle = file_states(&dir);
    thread::sleep(Duration::from_secs(2));
    assert_eq!(file_states(&dir), idle, "an idle Session wrote to disk");

    attacher.type_bytes(b"echo two-$((1+1))\n");
    attacher.wait_for_line("the second output", |line| line == "two-2");
    let second = wait_for_settled_snapshot(&dir, Some(&first));
    attacher.detach();
    kill_worker(&sandbox, &session);
    assert_eq!(
        saved_files(&dir),
        [second.replace("snapshot", "journal"), second]
    );
    let text = exported_text(&sandbox, &session);
    assert!(text.contains("\none-1\n"), "{text}");
    assert!(text.contains("\ntwo-2\n"), "{text}");
}

/// Bytes of a Session's saved state: every file in its directory but the
/// worker's log.
fn dir_bytes(dir: &std::path::Path) -> u64 {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name() != "worker.log")
                .filter_map(|entry| entry.metadata().ok())
                .map(|meta| meta.len())
                .sum()
        })
        .unwrap_or(0)
}

/// Measures a directory every few milliseconds until stopped, and returns
/// the most bytes it ever held.
struct Watcher {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: thread::JoinHandle<u64>,
}

impl Watcher {
    fn start(dir: PathBuf) -> Watcher {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::spawn(move || {
            let mut most = 0;
            while !stopped.load(std::sync::atomic::Ordering::SeqCst) {
                most = most.max(dir_bytes(&dir));
                thread::sleep(Duration::from_millis(2));
            }
            most
        });
        Watcher { stop, thread }
    }

    fn most(self) -> u64 {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        self.thread.join().unwrap()
    }
}

#[test]
fn the_saved_state_stays_within_the_storage_quota() {
    const QUOTA: u64 = 1024 * 1024;
    let sandbox = Sandbox::new();
    let session = sandbox.create_session_with(|command| {
        command.args(["--storage-quota", &QUOTA.to_string()]);
        command.args(["--snapshot-interval-ms", "600000"]);
    });
    let dir = session_dir(&sandbox, &session);
    let watcher = Watcher::start(dir.clone());
    let mut attacher = sandbox.attach(&session);

    // About 4 MiB of output: the journal alone would need four quotas.
    // Clearing the scrollback now and then keeps snapshots small.
    attacher.type_bytes(
        b"awk 'BEGIN { for (i = 1; i <= 150000; i++) { print \"line \" i \" of the flood\"; \
          if (i % 1000 == 0) printf \"\\033[3J\" } }'; echo flood-$((2*3))\n",
    );
    attacher.wait_for_line("the end of the output", |line| line == "flood-6");
    thread::sleep(Duration::from_millis(500));

    let most = watcher.most();
    assert!(most <= QUOTA, "the Session's saved state took {most} bytes");
    attacher.detach();
    kill_worker(&sandbox, &session);
    let text = exported_text(&sandbox, &session);
    assert!(
        text.contains("\nline 150000 of the flood\nflood-6\n"),
        "the export ends:\n{}\nthe worker's log:\n{}",
        &text[text.len().saturating_sub(300)..],
        fs::read_to_string(dir.join("worker.log")).unwrap()
    );
}

#[test]
fn a_quota_too_small_for_a_snapshot_stops_saving_but_not_the_session() {
    // Room for a snapshot of a nearly empty screen, not of a full
    // scrollback.
    const QUOTA: u64 = 256 * 1024;
    let sandbox = Sandbox::new();
    let session = sandbox.create_session_with(|command| {
        command.args(["--storage-quota", &QUOTA.to_string()]);
        command.args(["--snapshot-interval-ms", "100"]);
    });
    let dir = session_dir(&sandbox, &session);
    let watcher = Watcher::start(dir.clone());
    let mut attacher = sandbox.attach(&session);

    attacher.type_bytes(b"seq -f 'line %.0f of the flood' 1 20000; echo flood-$((2*3))\n");
    attacher.wait_for_line("the end of the output", |line| line == "flood-6");
    attacher.type_bytes(b"echo still-$((2*4))\n");
    attacher.wait_for_line("more output", |line| line == "still-8");
    thread::sleep(Duration::from_millis(500));

    let most = watcher.most();
    assert!(most <= QUOTA, "the Session's saved state took {most} bytes");
    let log = fs::read_to_string(dir.join("worker.log")).unwrap();
    assert!(
        log.contains("quota"),
        "the log doesn't say why saving stopped:\n{log}"
    );
    attacher.detach();
    kill_worker(&sandbox, &session);
    // What was saved before the quota ran out is still there.
    let text = exported_text(&sandbox, &session);
    assert!(text.contains("\nline 1 of the flood\n"), "{text}");
    assert!(!text.contains("still-8"), "{text}");
}
