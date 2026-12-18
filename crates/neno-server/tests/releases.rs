//! Releases side by side on one Host (ADR 0009), from a bridge's point of
//! view: `RemoveUnusedReleases` deletes the older Releases that no Session
//! and no running program uses any more, and nothing else.
//!
//! The bridge runs from an installed Release: the debug `neno-server`, linked
//! into `$XDG_DATA_HOME/neno/releases/<its Release ID>/` in a sandbox. The
//! other Releases are stand-ins: a directory with an executable
//! `neno-server` in it.

mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use common::{Collected, Sandbox, server_bin};
use neno_proto::{
    Body, CreateSession, Envelope, ErrorCode, Hello, PROTOCOL_REVISION, RemoveUnusedReleases,
    SessionCreated, SessionSummary, read_frame, write_frame,
};

/// A bridge spoken to frame by frame.
struct RawBridge {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    stderr: Collected,
    next_request: u64,
}

impl RawBridge {
    fn start(program: &Path, sandbox: &Sandbox) -> RawBridge {
        let mut child = Command::new(program)
            .args(["bridge", "--stdio"])
            .env_clear()
            .envs(sandbox.env())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run neno-server bridge");
        let mut bridge = RawBridge {
            stdin: child.stdin.take().unwrap(),
            stdout: child.stdout.take().unwrap(),
            stderr: Collected::collect(child.stderr.take().unwrap()),
            child,
            next_request: 1,
        };
        match bridge.request(Body::Hello(Hello {
            release_id: "test-client".to_owned(),
            protocol_revision: PROTOCOL_REVISION,
            capabilities: Vec::new(),
            snapshot_format: neno_vt::snapshot_format().to_owned(),
            build_sha256: String::new(),
        })) {
            Body::Hello(hello) => assert!(
                hello
                    .capabilities
                    .iter()
                    .any(|c| c == neno_proto::capability::RELEASES),
                "{hello:?}"
            ),
            other => panic!("expected Hello, got {other:?}"),
        }
        bridge
    }

    fn request(&mut self, body: Body) -> Body {
        let request_id = self.next_request;
        self.next_request += 1;
        write_frame(&mut self.stdin, &Envelope::request(request_id, body)).unwrap();
        self.stdin.flush().unwrap();
        loop {
            let envelope = read_frame(&mut self.stdout)
                .unwrap()
                .unwrap_or_else(|| panic!("the bridge closed; stderr: {}", self.stderr.text()));
            if envelope.request_id == request_id {
                return envelope.body.unwrap();
            }
        }
    }

    /// Asks it to remove unused Releases; the IDs it removed.
    fn remove_unused(&mut self) -> Result<Vec<String>, neno_proto::Error> {
        match self.request(Body::RemoveUnusedReleases(RemoveUnusedReleases {})) {
            Body::ReleasesRemoved(removed) => Ok(removed.release_ids),
            Body::Error(error) => Err(error),
            other => panic!("expected ReleasesRemoved, got {other:?}"),
        }
    }

    fn create(&mut self, sandbox: &Sandbox) -> SessionSummary {
        match self.request(Body::CreateSession(CreateSession {
            cols: 80,
            rows: 24,
            name: String::new(),
            ..CreateSession::default()
        })) {
            Body::SessionCreated(SessionCreated {
                session: Some(session),
            }) => {
                sandbox.track(&session.session_id);
                *session
            }
            other => panic!("expected SessionCreated, got {other:?}"),
        }
    }
}

impl Drop for RawBridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The sandbox's install directory, `~/.local/share/neno/releases`.
fn releases_dir(sandbox: &Sandbox) -> PathBuf {
    sandbox.home.join(".local/share/neno/releases")
}

/// The debug `neno-server`'s own Release ID.
fn own_release(sandbox: &Sandbox) -> String {
    let output = sandbox.run(&["version"]);
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("release-id: ").map(str::to_owned))
        .unwrap()
}

/// Installs the debug `neno-server` as its own Release and returns the
/// installed binary.
fn install_own(sandbox: &Sandbox) -> PathBuf {
    let dir = releases_dir(sandbox).join(own_release(sandbox));
    fs::create_dir_all(&dir).unwrap();
    let installed = dir.join("neno-server");
    if fs::hard_link(server_bin(), &installed).is_err() {
        common::copy_executable(Path::new(&server_bin()), &installed);
    }
    installed
}

/// A stand-in Release: a directory with an executable `neno-server`.
fn add_release(sandbox: &Sandbox, id: &str) {
    let dir = releases_dir(sandbox).join(id);
    fs::create_dir_all(&dir).unwrap();
    let binary = dir.join("neno-server");
    common::write_executable(&binary, b"#!/bin/sh\nexit 0\n");
}

/// The installed Releases, sorted by name.
fn installed(sandbox: &Sandbox) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(releases_dir(sandbox))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    ids.sort();
    ids
}

/// Writes the record of an Interrupted Session of `release` into a
/// machine's state directory, as that Release's worker would have.
fn add_session_record(machine_dir: &Path, session: &str, release: &str) {
    let dir = machine_dir.join("sessions").join(session);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("session.json"),
        format!(
            r#"{{"format":1,"session_id":"{session}","release_id":"{release}","created_at":1,
               "socket":"/nonexistent/{session}.sock",
               "worker":{{"pid":999999,"boot_id":"gone","start_time":1}},
               "shell":{{"path":"/bin/sh","pid":999999}}}}"#
        ),
    )
    .unwrap();
}

#[test]
fn removes_older_releases_that_nothing_uses() {
    let sandbox = Sandbox::new();
    let own = own_release(&sandbox);
    let server = install_own(&sandbox);
    for id in ["0.0.0-1", "0.0.0-2", "0.0.0-3", "0.0.0-4", "99.0.0"] {
        add_release(&sandbox, id);
    }
    let mut bridge = RawBridge::start(&server, &sandbox);

    // A Session on this Release shows where this machine keeps its state.
    let session = bridge.create(&sandbox);
    let machines = sandbox.state_home.join("neno/machines");
    let this_machine = fs::read_dir(&machines)
        .unwrap()
        .next()
        .expect("this machine's state")
        .unwrap()
        .path();
    assert!(
        this_machine
            .join("sessions")
            .join(&session.session_id)
            .exists()
    );
    // 0.0.0-2 has an Interrupted Session here; 0.0.0-3 has a Session on another
    // machine that shares this home directory.
    add_session_record(&this_machine, "0000000000000002", "0.0.0-2");
    add_session_record(
        &machines.join("other-machine"),
        "0000000000000003",
        "0.0.0-3",
    );
    // A program runs from 0.0.0-4's binary (a bridge of it, say).
    let busy = releases_dir(&sandbox).join("0.0.0-4/neno-server");
    common::copy_executable(Path::new("/bin/sleep"), &busy);
    let mut program = Command::new(&busy).arg("60").spawn().unwrap();

    let removed = bridge.remove_unused();
    let _ = program.kill();
    let _ = program.wait();
    assert_eq!(removed.unwrap(), ["0.0.0-1"]);
    let mut expected = vec!["0.0.0-2", "0.0.0-3", "0.0.0-4", "99.0.0", own.as_str()];
    expected.sort();
    assert_eq!(installed(&sandbox), expected);

    // Once its program is gone and its Session has Ended, a Release goes
    // too. Newer Releases stay, used or not: they are some newer neno's.
    fs::remove_dir_all(this_machine.join("sessions/0000000000000002")).unwrap();
    assert_eq!(bridge.remove_unused().unwrap(), ["0.0.0-2", "0.0.0-4"]);
    let mut expected = vec!["0.0.0-3", "99.0.0", own.as_str()];
    expected.sort();
    assert_eq!(installed(&sandbox), expected);
    assert_eq!(bridge.remove_unused().unwrap(), Vec::<String>::new());
    // Nothing is left behind while removing.
    let staging = sandbox.home.join(".local/share/neno/staging");
    let leftovers: Vec<_> = fs::read_dir(&staging)
        .map(|entries| entries.map(|e| e.unwrap().path()).collect())
        .unwrap_or_default();
    assert_eq!(leftovers, Vec::<PathBuf>::new());
}

#[test]
fn an_ending_worker_does_not_keep_its_release() {
    let sandbox = Sandbox::new();
    let server = install_own(&sandbox);
    let mut bridge = RawBridge::start(&server, &sandbox);
    let session = bridge.create(&sandbox);
    let this_machine = sandbox.state_home.join("neno/machines");
    let this_machine = fs::read_dir(&this_machine)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    // Stand-ins for workers: a copy of `sh` as the Release's binary, run as
    // `neno-server worker --session ID`, where `worker` is a script that
    // waits.
    fs::write(sandbox.root.join("worker"), "while :; do sleep 1; done\n").unwrap();
    let worker = |release: &str, session: &str| {
        add_release(&sandbox, release);
        let binary = releases_dir(&sandbox).join(release).join("neno-server");
        common::copy_executable(Path::new("/bin/sh"), &binary);
        Command::new(&binary)
            .args(["worker", "--session", session])
            .current_dir(&sandbox.root)
            .spawn()
            .unwrap()
    };
    // A worker of 0.0.0-1 whose Session has just Ended: its directory is
    // gone, and it is on its way out.
    let mut ending = worker("0.0.0-1", "00000000000000e1");
    // One of 0.0.0-2 whose Session is still starting: its directory is there.
    fs::create_dir_all(this_machine.join("sessions/00000000000000e2")).unwrap();
    let mut starting = worker("0.0.0-2", "00000000000000e2");
    std::thread::sleep(std::time::Duration::from_millis(100));

    let removed = bridge.remove_unused();
    for program in [&mut ending, &mut starting] {
        let _ = program.kill();
        let _ = program.wait();
    }
    assert_eq!(removed.unwrap(), ["0.0.0-1"]);
    assert!(!session.session_id.is_empty());
}

#[test]
fn a_bridge_that_is_not_an_installed_release_removes_nothing() {
    let sandbox = Sandbox::new();
    add_release(&sandbox, "0.0.1");
    let mut bridge = RawBridge::start(Path::new(server_bin()), &sandbox);
    let error = bridge.remove_unused().unwrap_err();
    assert_eq!(error.code(), ErrorCode::Internal);
    assert!(
        error.message.contains("not an installed Release"),
        "{}",
        error.message
    );
    assert_eq!(installed(&sandbox), ["0.0.1"]);
}
