//! The worker process: detached from whoever created it, starting the login
//! shell from a scrubbed environment, and keeping its files private.

mod common;

use std::fs;
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::{Collected, Sandbox, stat_field};

#[test]
fn creating_a_session_returns_without_the_worker_holding_the_creators_streams() {
    let sandbox = Sandbox::new();
    // Like an SSH exec channel: stdout and stderr are pipes, and the shell
    // leaks two more descriptors (3 and 4) onto the same pipes.
    let mut creator = sandbox
        .shell("exec \"$NENO_SERVER\" session create 3>&1 4>&2")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = Collected::collect(creator.stdout.take().unwrap());
    let stderr = Collected::collect(creator.stderr.take().unwrap());

    let status = creator.wait().unwrap();
    assert!(status.success(), "{}", stderr.text());
    let session = stdout.text().trim().to_owned();
    sandbox.track(&session);

    // Both pipes end once the creator has exited: the worker kept neither
    // its standard streams nor the leaked descriptors.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(stdout.has_ended() && stderr.has_ended()) {
        assert!(
            Instant::now() < deadline,
            "the worker still holds the creator's pipes"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(sandbox.worker_pid(&session).is_some(), "the worker runs");
}

#[test]
fn the_worker_leads_its_own_session_with_no_terminal_and_quiet_streams() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let worker = sandbox.worker_pid(&session).expect("the worker runs");

    assert_eq!(
        stat_field(worker, 6),
        worker.to_string(),
        "session ID is its own PID"
    );
    assert_eq!(stat_field(worker, 7), "0", "no controlling terminal");
    for fd in [0, 1] {
        let target = fs::read_link(format!("/proc/{worker}/fd/{fd}")).unwrap();
        assert_eq!(target.to_str(), Some("/dev/null"), "fd {fd}");
    }
    let stderr = fs::metadata(format!("/proc/{worker}/fd/2")).unwrap();
    assert!(stderr.is_file(), "stderr goes to a log file");
}
