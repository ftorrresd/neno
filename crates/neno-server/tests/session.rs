//! A Session runs a login shell in a detached worker. The debug attach
//! command shows it live, sends keystrokes, and detaches while the Session
//! keeps running.

mod common;

use common::Sandbox;

#[test]
fn attach_shows_the_session_live_and_detach_leaves_it_running() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();

    let mut attacher = sandbox.attach(&session);
    attacher.type_bytes(b"echo hi\n");
    attacher.wait_for_line("the output of echo hi", |line| line == "hi");
    let shell = attacher.shell_pid();
    let status = attacher.detach();
    assert!(status.success(), "detach exits cleanly: {status:?}");

    // The same shell is still there for the next attach.
    let mut again = sandbox.attach(&session);
    assert_eq!(again.shell_pid(), shell);
}

#[test]
fn reattaching_shows_the_screen_as_it_is_now_then_continues_live() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    attacher.type_bytes(b"echo before-detach\n");
    attacher.wait_for_line("the output of echo", |line| line == "before-detach");
    let done = sandbox.home.join("done");
    attacher.type_bytes(
        format!("sleep 0.5; echo while-detached; touch {}\n", done.display()).as_bytes(),
    );
    attacher.detach();
    common::wait_for("the output while detached", || done.exists().then_some(()));

    // Nothing typed yet: the screen comes from the worker.
    let mut again = sandbox.attach(&session);
    again.wait_for_line("the output from before", |line| line == "before-detach");
    again.wait_for_line("the output while detached", |line| line == "while-detached");
    again.type_bytes(b"echo after-reattach\n");
    again.wait_for_line("live output", |line| line == "after-reattach");
}

#[test]
fn the_session_survives_its_attacher_being_killed() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();

    // The terminal running the attach command goes away.
    common::kill(attacher.child.id(), "KILL");
    attacher.wait();

    let mut again = sandbox.attach(&session);
    assert_eq!(again.shell_pid(), shell);
}

#[test]
fn when_the_shell_exits_the_session_ends_and_its_state_is_deleted() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    attacher.shell_pid();

    attacher.type_bytes(b"exit 3\n");

    let status = attacher.wait();
    assert!(status.success(), "{status:?}");
    assert!(
        attacher.stderr.text().contains("exited with status 3"),
        "{}",
        attacher.stderr.text()
    );
    common::wait_for("the worker to exit", || {
        sandbox.worker_pid(&session).is_none().then_some(())
    });
    assert!(!sandbox.socket_path(&session).exists());
    let output = sandbox
        .server()
        .args(["session", "attach", &session])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("no Session"),
        "{output:?}"
    );
}

/// A shell that exits with a status above 128 (`exit 130` after a
/// Ctrl+C) wasn't killed by a signal: its Session ends at once, without
/// waiting to see whether the Host is shutting down.
#[test]
fn a_shell_exiting_with_a_status_above_128_ends_its_session_at_once() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    attacher.shell_pid();

    let typed = std::time::Instant::now();
    attacher.type_bytes(b"exit 130\n");
    attacher.wait();
    let waited = typed.elapsed();
    assert!(
        attacher.stderr.text().contains("exited with status 130"),
        "{}",
        attacher.stderr.text()
    );
    assert!(
        waited < std::time::Duration::from_millis(800),
        "the Session took {waited:?} to end"
    );
}

#[test]
fn attaching_a_session_whose_worker_died_replaces_its_stale_socket() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let worker = sandbox.worker_pid(&session).unwrap();
    common::kill(worker, "KILL");
    common::wait_for("the worker to die", || {
        (!common::is_running(worker)).then_some(())
    });
    assert!(common::is_socket(&sandbox.socket_path(&session)));

    // Attaching Recovers the Session (ticket 09): a new worker listens
    // where the dead one did.
    let output = sandbox
        .server()
        .args(["session", "attach", &session])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    let recovered = sandbox.worker_pid(&session).expect("a new worker");
    assert_ne!(recovered, worker);
    assert_eq!(
        sandbox.socket_owner(&session),
        Some(recovered),
        "the stale socket is gone, the new worker's is there"
    );
}

#[test]
fn a_worker_whose_socket_was_deleted_is_still_reachable() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();
    attacher.detach();

    // As logind does to XDG_RUNTIME_DIR when the user's last login ends.
    std::fs::remove_dir_all(sandbox.runtime_dir.join("neno")).unwrap();

    let mut again = sandbox.attach(&session);
    assert_eq!(again.shell_pid(), shell);
    assert!(common::is_socket(&sandbox.socket_path(&session)));
}

#[test]
fn a_worker_that_cannot_recreate_its_socket_directory_moves_to_the_fallback() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();
    attacher.detach();

    // XDG_RUNTIME_DIR is gone for good and can't be created again.
    std::fs::remove_dir_all(&sandbox.runtime_dir).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&sandbox.root, std::fs::Permissions::from_mode(0o500)).unwrap();

    let mut again = sandbox.attach(&session);
    let reached = again.shell_pid();
    std::fs::set_permissions(&sandbox.root, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(reached, shell);
    let uid = rustix::process::getuid().as_raw();
    assert!(common::is_socket(std::path::Path::new(&format!(
        "/tmp/neno-{uid}/{session}.sock"
    ))));
}
