//! `neno --connect <host>` before any window opens: what it checks and
//! says without a display. The display test opens the window.

mod common;

use common::local::server_bin;
use common::{Sandbox, run, stderr};

#[test]
fn connect_without_a_display_says_so() {
    let sandbox = Sandbox::new();
    let output = run(sandbox
        .neno(&["--connect", "lab"])
        .env("NENO_SERVER_BIN", server_bin()));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        stderr(&output).contains("no display (is WAYLAND_DISPLAY or DISPLAY set?)"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn connect_refuses_a_config_file_with_errors() {
    let sandbox = Sandbox::new();
    let path = sandbox.write_config("[hosts.lab]\nport = 99999\n");
    let output = run(sandbox
        .neno(&["--connect", "lab"])
        .env("NENO_SERVER_BIN", server_bin()));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = stderr(&output);
    assert!(
        stderr.contains(&format!("{}:2:", path.display())) && stderr.contains("hosts.lab.port"),
        "{stderr}"
    );
    assert!(!stderr.contains("display"), "no window was tried: {stderr}");
}

#[test]
fn neno_alone_and_new_window_need_a_display_for_the_host_picker() {
    let sandbox = Sandbox::new();
    for args in [&[][..], &["--new-window"][..]] {
        let output = run(sandbox.neno(args).env("NENO_SERVER_BIN", server_bin()));

        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert!(
            stderr(&output).contains("no display (is WAYLAND_DISPLAY or DISPLAY set?)"),
            "{args:?}: {}",
            stderr(&output)
        );
    }
}
