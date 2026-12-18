//! `neno-server session list` shows every Session on this machine with its
//! name, state, Release, last known working directory and number of
//! attachers. Names are set through the Session's worker, which stores them
//! in the Session's metadata and tells every attacher.

mod common;

use std::fs;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use common::Sandbox;
use neno_proto::{Attach, Body, Envelope, Hello, PROTOCOL_REVISION, read_frame, write_frame};

/// A raw protocol connection that attaches like a Client would.
struct Attached {
    stream: UnixStream,
}

impl Attached {
    /// Connects to the Session's socket, says hello and attaches. Returns
    /// the connection and the name the `Attached` reply carries.
    fn open(sandbox: &Sandbox, session: &str) -> (Attached, String) {
        let stream = UnixStream::connect(sandbox.socket_path(session)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut connection = Attached { stream };
        connection.send(Body::Hello(Hello {
            release_id: "test".to_owned(),
            protocol_revision: PROTOCOL_REVISION,
            ..Hello::default()
        }));
        connection.next(|body| matches!(body, Body::Hello(_)));
        connection.send(Body::Attach(Attach {
            session_id: session.to_owned(),
            cols: 0,
            rows: 0,
            ..Attach::default()
        }));
        let name = match connection.next(|body| matches!(body, Body::Attached(_))) {
            Body::Attached(attached) => attached.name,
            _ => unreachable!(),
        };
        (connection, name)
    }

    fn send(&mut self, body: Body) {
        write_frame(&mut self.stream, &Envelope::request(1, body)).unwrap();
    }

    /// The next message `wanted` accepts, skipping the screen (the catch-up
    /// after attaching and terminal output), who holds Control and where
    /// the shell is.
    fn next(&mut self, wanted: impl Fn(&Body) -> bool) -> Body {
        loop {
            let envelope = read_frame(&mut self.stream)
                .unwrap()
                .expect("the worker closed the connection");
            match envelope.body {
                Some(
                    Body::Output(_)
                    | Body::Resized(_)
                    | Body::SnapshotBegin(_)
                    | Body::SnapshotChunk(_)
                    | Body::SnapshotEnd(_)
                    | Body::ControlChanged(_)
                    | Body::WorkingDirectory(_),
                ) => {}
                Some(body) if wanted(&body) => return body,
                other => panic!("unexpected message: {other:?}"),
            }
        }
    }

    /// The name the next `SessionChanged` event carries.
    fn changed_name(&mut self) -> String {
        match self.next(|body| matches!(body, Body::SessionChanged(_))) {
            Body::SessionChanged(changed) => changed.name,
            _ => unreachable!(),
        }
    }
}

/// The Session's metadata file, read as JSON.
fn metadata(sandbox: &Sandbox, session: &str) -> serde_json::Value {
    let bytes = fs::read(session_dir(sandbox, session).join("session.json")).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn session_dir(sandbox: &Sandbox, session: &str) -> PathBuf {
    let machines = sandbox.state_home.join("neno/machines");
    let machine = fs::read_dir(&machines).unwrap().next().unwrap().unwrap();
    machine.path().join("sessions").join(session)
}

fn rename(sandbox: &Sandbox, session: &str, name: &str) -> std::process::Output {
    sandbox.run(&["session", "rename", session, name])
}

#[test]
fn a_new_session_is_listed_as_running_in_the_home_directory_with_no_attachers() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();

    let listed = sandbox.list();

    assert_eq!(listed.len(), 1, "{listed:?}");
    let entry = &listed[0];
    assert_eq!(entry["session_id"], session.as_str());
    assert_eq!(entry["state"], "running");
    assert!(
        entry["release_id"]
            .as_str()
            .unwrap()
            .starts_with(env!("CARGO_PKG_VERSION")),
        "{entry}"
    );
    assert_eq!(entry["cwd"], sandbox.home.to_str().unwrap());
    assert_eq!(entry["attachers"], 0);
    assert_eq!(entry["name"], serde_json::Value::Null);
}

#[test]
fn the_listing_counts_attachers_and_follows_the_shells_working_directory() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut first = sandbox.attach(&session);
    first.shell_pid();
    let mut second = sandbox.attach(&session);
    second.shell_pid();
    assert_eq!(sandbox.listed(&session).unwrap()["attachers"], 2);

    let elsewhere = sandbox.root.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    // The second attacher holds Control.
    second.type_bytes(format!("cd {}\n", elsewhere.display()).as_bytes());
    common::wait_for("the listing to show the new directory", || {
        let entry = sandbox.listed(&session).unwrap();
        (entry["cwd"] == elsewhere.to_str().unwrap()).then_some(())
    });

    assert!(second.detach().success());
    assert_eq!(sandbox.listed(&session).unwrap()["attachers"], 1);
}

#[test]
fn the_listing_is_a_table_by_default() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();

    let output = sandbox.run(&["session", "list"]);

    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<Vec<&str>> = text
        .lines()
        .map(|line| line.split_whitespace().collect())
        .collect();
    assert_eq!(
        lines[0],
        ["ID", "NAME", "STATE", "RELEASE", "ATTACHERS", "DIRECTORY"],
        "{text}"
    );
    assert_eq!(lines.len(), 2, "{text}");
    let row = &lines[1];
    assert_eq!(row[0], session);
    assert_eq!(row[1], "-", "no name");
    assert_eq!(row[2], "running");
    assert!(row[3].starts_with(env!("CARGO_PKG_VERSION")), "{text}");
    assert_eq!(row[4], "0");
    assert_eq!(row[5], sandbox.home.to_str().unwrap());
}

#[test]
fn a_machine_with_no_sessions_lists_none() {
    let sandbox = Sandbox::new();

    assert!(sandbox.list().is_empty());
}

#[test]
fn a_name_is_stored_in_the_sessions_metadata_and_every_attacher_sees_it() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let (mut first, name) = Attached::open(&sandbox, &session);
    assert_eq!(name, "", "no name yet");
    let (mut second, _) = Attached::open(&sandbox, &session);

    let output = rename(&sandbox, &session, "build server");

    assert!(output.status.success(), "{output:?}");
    assert_eq!(first.changed_name(), "build server");
    assert_eq!(second.changed_name(), "build server");
    assert_eq!(metadata(&sandbox, &session)["name"], "build server");
    assert_eq!(sandbox.listed(&session).unwrap()["name"], "build server");
    let (_, name) = Attached::open(&sandbox, &session);
    assert_eq!(name, "build server", "a later attacher sees it too");
    let leftovers: Vec<_> = fs::read_dir(session_dir(&sandbox, &session))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with('.'))
        .collect();
    assert!(leftovers.is_empty(), "temporary files: {leftovers:?}");
}

#[test]
fn the_debug_attach_command_shows_the_name() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    attacher.shell_pid();

    assert!(rename(&sandbox, &session, "logs").status.success());

    common::wait_for("the attacher to show the name", || {
        attacher
            .stderr
            .text()
            .contains(&format!("[Session {session} is now named \"logs\"]"))
            .then_some(())
    });
    let again = sandbox.attach(&session);
    common::wait_for("the banner to show the name", || {
        again
            .stderr
            .text()
            .contains(&format!("[attached to Session {session} (\"logs\")"))
            .then_some(())
    });
}

#[test]
fn an_empty_name_removes_it_and_surrounding_whitespace_is_dropped() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();

    assert!(rename(&sandbox, &session, "  api  ").status.success());
    assert_eq!(sandbox.listed(&session).unwrap()["name"], "api");

    assert!(rename(&sandbox, &session, "").status.success());
    assert_eq!(
        sandbox.listed(&session).unwrap()["name"],
        serde_json::Value::Null
    );
    assert_eq!(metadata(&sandbox, &session).get("name"), None);
}

#[test]
fn names_with_control_characters_or_over_256_bytes_are_refused() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    assert!(rename(&sandbox, &session, "kept").status.success());

    for name in ["evil\x1b]0;title\x07".to_owned(), "x".repeat(257)] {
        let output = rename(&sandbox, &session, &name);

        assert!(!output.status.success(), "{name:?} was accepted");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("InvalidArgument"),
            "{output:?}"
        );
    }
    assert!(
        rename(&sandbox, &session, &"x".repeat(256))
            .status
            .success()
    );
}

#[test]
fn a_session_can_be_named_when_it_is_created() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session_with(|command| {
        command.args(["--name", "notes"]);
    });

    assert_eq!(sandbox.listed(&session).unwrap()["name"], "notes");
    assert_eq!(metadata(&sandbox, &session)["name"], "notes");
}

#[test]
fn only_the_worker_renames_so_a_session_whose_worker_is_gone_keeps_its_name() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    assert!(rename(&sandbox, &session, "old").status.success());
    let worker = sandbox.worker_pid(&session).unwrap();
    common::kill(worker, "KILL");
    common::wait_for("the worker to die", || {
        (!common::is_running(worker)).then_some(())
    });

    let output = rename(&sandbox, &session, "new");

    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("not running"),
        "{output:?}"
    );
    assert_eq!(metadata(&sandbox, &session)["name"], "old");
    let entry = sandbox.listed(&session).unwrap();
    assert_eq!(entry["state"], "interrupted");
    assert_eq!(entry["name"], "old");
    assert_eq!(entry["attachers"], serde_json::Value::Null);
}
