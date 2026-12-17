//! Reboot recovery: after a (simulated) reboot a Session is Interrupted, and
//! attaching it Recovers it with its old screen, scrollback, working
//! directory and history, a fresh login shell and a banner. Nothing is run
//! again and no environment variable comes back (ADR 0011).
//!
//! Reboots and shared home directories are simulated with neno-server's
//! test-only boot ID and machine ID overrides ([`Sandbox::reboot`],
//! [`Sandbox::set_machine_id`]): restarting a process doesn't change the
//! kernel's boot ID.

mod common;

use common::{Sandbox, is_running, kill};

#[test]
fn a_worker_from_an_earlier_boot_is_interrupted() {
    let sandbox = Sandbox::booted();
    let id = sandbox.create_session();
    let worker = sandbox.worker_pid(&id).unwrap();
    assert_eq!(sandbox.listed(&id).unwrap()["state"], "running");

    // The same process, seen from another boot: its PID means nothing now.
    sandbox.set_boot_id("boot-2");
    assert_eq!(sandbox.listed(&id).unwrap()["state"], "interrupted");
    assert!(is_running(worker), "listing never kills anything");
    kill(worker, "KILL");
}

#[test]
fn after_a_reboot_sessions_with_saved_state_are_interrupted() {
    let sandbox = Sandbox::booted();
    let named = sandbox.create_session_with(|command| {
        command.arg("--name=build");
    });
    let plain = sandbox.create_session();
    let shell = sandbox.shell_pid_of(&named).unwrap();

    sandbox.reboot();

    assert!(!is_running(shell));
    let listed = sandbox.list();
    assert_eq!(listed.len(), 2, "{listed:?}");
    for entry in &listed {
        assert_eq!(entry["state"], "interrupted", "{entry}");
        assert_eq!(entry["attachers"], serde_json::Value::Null);
    }
    let named = sandbox.listed(&named).unwrap();
    assert_eq!(named["name"], "build");
    assert!(sandbox.listed(&plain).is_some());
}

#[test]
fn machines_sharing_a_home_never_see_each_others_sessions() {
    let sandbox = Sandbox::booted();
    sandbox.set_machine_id("machine-a");
    let on_a = sandbox.create_session();
    sandbox.set_machine_id("machine-b");
    let on_b = sandbox.create_session();

    // Both machines reboot.
    sandbox.reboot();

    let listed = sandbox.list();
    assert_eq!(listed.len(), 1, "machine b lists only its own: {listed:?}");
    assert_eq!(listed[0]["session_id"], on_b.as_str());
    // Machine b can't attach, export or terminate machine a's Session.
    for args in [
        ["session", "attach", on_a.as_str()],
        ["session", "export", on_a.as_str()],
        ["session", "terminate", on_a.as_str()],
    ] {
        let output = sandbox.run(&args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("no Session"),
            "{args:?}: {output:?}"
        );
    }
    assert!(
        common::worker_pid(&on_a).is_none(),
        "machine b never Recovers machine a's Session"
    );

    sandbox.set_machine_id("machine-a");
    let listed = sandbox.list();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["session_id"], on_a.as_str());
    assert_eq!(listed[0]["state"], "interrupted");
}
