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
