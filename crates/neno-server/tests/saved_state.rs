//! A Session's screen and scrollback are saved in its state directory as a
//! snapshot and a journal, and `neno-server session export` prints them as
//! plain terminal output, also once the worker is gone.

mod common;

use std::fs;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Output;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

use common::{Sandbox, TIMEOUT, kill, wait_for};
use neno_proto::control::Control;
use neno_proto::{
    Attach, Body, Digest, Envelope, GetDigest, Hello, PROTOCOL_REVISION, read_frame, write_frame,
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
    // The main screen and its scrollback, as an 80×24 terminal keeps them.
    let mut terminal = neno_vt::Terminal::new(80, 24).unwrap();
    terminal.write(&output.stdout);
    terminal.text_with_scrollback().unwrap()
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
    control: Control,
}

/// A client ID no other Client in this test process uses.
fn new_client_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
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
            control: Control::new(new_client_id()),
        };
        client.request(Body::Hello(Hello {
            release_id: "test".to_owned(),
            protocol_revision: PROTOCOL_REVISION,
            capabilities: Vec::new(),
            snapshot_format: String::new(),
            build_sha256: String::new(),
        }));
        match client.request(Body::Attach(Attach {
            session_id: session.to_owned(),
            cols,
            rows,
            plain_output: true,
            ..Attach::default()
        })) {
            Body::Attached(attached) => client.control.attached(&attached),
            other => panic!("expected Attached, got {other:?}"),
        }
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
        let input = self.control.input(bytes.to_vec());
        self.send(Body::Input(input));
    }

    fn resize(&mut self, cols: u32, rows: u32) {
        let resize = self.control.resize(cols, rows);
        self.send(Body::Resize(resize));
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
        copy.text_with_scrollback().unwrap()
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
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("session.json")).unwrap()).unwrap();
    assert_eq!(record["generation"], 1, "{record}");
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
                .map(|entry| match entry.metadata() {
                    Ok(meta) if meta.is_dir() => dir_bytes(&entry.path()),
                    Ok(meta) => meta.len(),
                    Err(_) => 0,
                })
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

/// A killed Session whose journal holds `first-1` and then `marker-2`, and
/// the journal's path.
fn killed_session_with_two_outputs(sandbox: &Sandbox) -> (String, PathBuf) {
    // No snapshot (by default 30 s after the first output, which a loaded
    // machine can reach) moves the outputs out of the first journal.
    let session = sandbox.create_session_with(|command| {
        command.args(["--snapshot-interval-ms", "3600000"]);
    });
    let mut attacher = sandbox.attach(&session);
    attacher.type_bytes(b"echo first-$((0+1))\n");
    attacher.wait_for_line("the first output", |line| line == "first-1");
    attacher.type_bytes(b"echo marker-$((1+1))\n");
    attacher.wait_for_line("the second output", |line| line == "marker-2");
    attacher.detach();
    let journal = session_dir(sandbox, &session).join("journal.1.0");
    // Not `marker-2\r\n`: the terminal hands the line's end over on its own,
    // and the worker may read it, and journal it, as a record of its own.
    wait_for("the journal to hold the second output", || {
        let bytes = fs::read(&journal).ok()?;
        bytes
            .windows(b"marker-2".len())
            .any(|window| window == b"marker-2")
            .then_some(())
    });
    kill_worker(sandbox, &session);
    (session, journal)
}

/// Where `needle` starts in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
        .expect("the journal holds the output")
}

#[test]
fn a_journal_cut_short_is_read_up_to_its_last_whole_record() {
    let sandbox = Sandbox::new();
    let (session, journal) = killed_session_with_two_outputs(&sandbox);
    let bytes = fs::read(&journal).unwrap();
    // Cut inside the record that holds the second command's output.
    let cut = find(&bytes, b"marker-2") + 3;
    fs::write(&journal, &bytes[..cut]).unwrap();

    let (info, output) = export_to_file(&sandbox, &session);

    assert_eq!(info["journal"], "incomplete", "{info}");
    let text = common::screen_of(&output);
    assert!(text.contains("\nfirst-1\n"), "{text}");
    assert!(!text.contains("marker-2"), "{text}");
}

#[test]
fn a_partly_written_record_at_the_end_of_a_journal_is_ignored() {
    let sandbox = Sandbox::new();
    let (session, journal) = killed_session_with_two_outputs(&sandbox);
    let whole = exported_text(&sandbox, &session);
    // The start of a record that was never finished: a length and part of
    // what it promised.
    let mut bytes = fs::read(&journal).unwrap();
    bytes.extend_from_slice(&[0, 0, 0, 40, 1, 2, 3, 4, 1, 0, 0]);
    fs::write(&journal, &bytes).unwrap();

    let (info, output) = export_to_file(&sandbox, &session);

    assert_eq!(info["journal"], "incomplete", "{info}");
    assert_eq!(common::screen_of(&output), whole);
}

#[test]
fn a_damaged_record_ends_the_journal_and_the_export_says_so() {
    let sandbox = Sandbox::new();
    let (session, journal) = killed_session_with_two_outputs(&sandbox);
    let mut bytes = fs::read(&journal).unwrap();
    let at = find(&bytes, b"marker-2");
    bytes[at] = b'X';
    fs::write(&journal, &bytes).unwrap();

    let output = export(&sandbox, &session);

    assert!(output.status.success(), "{output:?}");
    let text = common::screen_of(&output.stdout);
    assert!(text.contains("\nfirst-1\n"), "{text}");
    assert!(!text.contains("arker-2"), "{text}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("damaged"), "{stderr}");
}

/// Checks that `text` shows a run of consecutive numbers up to at most
/// `end`, the last one possibly cut short: what `seq 1 END` printed up to
/// some point, and nothing out of order or missing. What follows `end`
/// itself is the shell's, once `seq` finished. Returns the last whole
/// number.
fn assert_consecutive_numbers(text: &str, end: u64) -> u64 {
    let mut lines: Vec<&str> = text
        .lines()
        .skip_while(|line| line.parse::<u64>().is_err())
        .collect();
    if let Some(at) = lines.iter().position(|line| *line == end.to_string()) {
        // seq finished: its last line, then the next prompt.
        lines.truncate(at + 1);
        lines.push("");
    }
    let (last, whole) = lines
        .split_last()
        .unwrap_or_else(|| panic!("no numbers in:\n{text}"));
    let numbers: Vec<u64> = whole
        .iter()
        .map(|line| {
            line.parse()
                .unwrap_or_else(|_| panic!("{line:?} in:\n{text}"))
        })
        .collect();
    for pair in numbers.windows(2) {
        assert_eq!(pair[1], pair[0] + 1, "a gap or repeat in:\n{text}");
    }
    let next = numbers.last().map_or(1, |n| n + 1);
    assert!(
        next.to_string().starts_with(last) || last.parse::<u64>() == Ok(next),
        "the last line {last:?} doesn't follow {next}"
    );
    numbers.last().copied().unwrap_or(0)
}

#[test]
fn consecutive_numbers_may_end_cut_short_or_with_the_shells_prompt() {
    // The last line may be one cut short, so it is not counted.
    assert_eq!(assert_consecutive_numbers("$ seq 1 5\n1\n2\n3\n", 5), 2);
    assert_eq!(assert_consecutive_numbers("$ seq 1 50\n1\n2\n3\n4", 50), 3);
    // On a fast machine seq finished before the kill (the CI runner did).
    assert_eq!(
        assert_consecutive_numbers("$ seq 1 5\n1\n2\n3\n4\n5\n$", 5),
        5
    );
}

#[test]
#[should_panic(expected = "a gap or repeat")]
fn consecutive_numbers_with_a_gap_are_refused() {
    assert_consecutive_numbers("1\n2\n4\n5\n", 9);
}

/// How far the killed worker's `seq` counts.
const SEQ_END: u64 = 50_000_000;

#[test]
fn a_worker_killed_at_any_moment_leaves_a_consistent_saved_screen() {
    let sandbox = Sandbox::new();
    for (n, delay) in [150u64, 400, 700, 1000, 1300].into_iter().enumerate() {
        let session = sandbox.create_session_with(|command| {
            command.args(["--snapshot-interval-ms", "20"]);
        });
        let mut attacher = sandbox.attach(&session);
        // Long enough that it is still printing when the worker is killed,
        // on a fast machine too (one printed 5 million lines in 1.3 s).
        attacher.type_bytes(format!("seq 1 {SEQ_END}\n").as_bytes());
        // The delay counts from seq's first lines, not from typing: a
        // loaded machine can take longer than the delay to start the shell.
        attacher.wait_for_line("seq's first lines", |line| line.parse::<u64>().is_ok());
        thread::sleep(Duration::from_millis(delay));

        kill_worker(&sandbox, &session);
        drop(attacher);

        let text = exported_text(&sandbox, &session);
        let last = assert_consecutive_numbers(&text, SEQ_END);
        eprintln!("run {n}: killed after {delay} ms at {last}");
    }
}

/// A saved file larger than any neno-server writes (here a sparse 2 GiB
/// journal) is refused, not read into memory, and so is a huge
/// `session.json`.
#[test]
fn saved_files_larger_than_neno_server_writes_are_refused_unread() {
    let sandbox = Sandbox::new();
    let (session, journal) = killed_session_with_two_outputs(&sandbox);
    fs::OpenOptions::new()
        .write(true)
        .open(&journal)
        .unwrap()
        .set_len(2 << 30)
        .unwrap();
    let started = std::time::Instant::now();
    let output = export(&sandbox, &session);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{output:?}");
    assert!(stderr.contains("more than neno-server writes"), "{stderr}");
    assert!(started.elapsed() < Duration::from_secs(10));

    let record = session_dir(&sandbox, &session).join("session.json");
    fs::OpenOptions::new()
        .write(true)
        .open(&record)
        .unwrap()
        .set_len(64 << 20)
        .unwrap();
    let output = export(&sandbox, &session);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{output:?}");
    assert!(stderr.contains("more than neno-server writes"), "{stderr}");
}
