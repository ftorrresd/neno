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

#[test]
fn attaching_a_session_whose_worker_died_removes_its_stale_socket() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let worker = sandbox.worker_pid(&session).unwrap();
    common::kill(worker, "KILL");
    common::wait_for("the worker to die", || {
        (!common::is_running(worker)).then_some(())
    });
    assert!(common::is_socket(&sandbox.socket_path(&session)));

    let output = sandbox
        .server()
        .args(["session", "attach", &session])
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("not running"),
        "{output:?}"
    );
    assert!(
        !sandbox.socket_path(&session).exists(),
        "stale socket removed"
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
