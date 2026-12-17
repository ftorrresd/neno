//! `neno-server doctor`: what it finds about this machine, run in a sandbox.
//! The container tests in `doctor_hosts.rs` cover what needs a Host of its
//! own (a noexec or full home, logind and PAM policies).

mod common;

use common::Sandbox;
use serde_json::Value;

/// `neno-server doctor --json` in the sandbox, after `adjust` changes the
/// command.
fn doctor_json(sandbox: &Sandbox, adjust: impl FnOnce(&mut std::process::Command)) -> Value {
    let mut command = sandbox.server();
    command.args(["doctor", "--json"]);
    adjust(&mut command);
    let output = command.output().expect("run neno-server doctor");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "doctor --json printed no JSON ({error}): {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// The findings of one check.
fn findings<'a>(report: &'a Value, check: &str) -> Vec<&'a Value> {
    report["findings"]
        .as_array()
        .expect("a findings array")
        .iter()
        .filter(|finding| finding["check"] == check)
        .collect()
}

/// The one finding of `check`.
fn finding<'a>(report: &'a Value, check: &str) -> &'a Value {
    match findings(report, check)[..] {
        [finding] => finding,
        ref other => panic!("expected one {check} finding, got {other:?} in {report:#}"),
    }
}

fn text(finding: &Value, field: &str) -> String {
    finding[field].as_str().unwrap_or_default().to_owned()
}

fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

#[test]
fn a_missing_xdg_runtime_dir_is_explained() {
    let sandbox = Sandbox::new();

    let report = doctor_json(&sandbox, |command| {
        command.env_remove("XDG_RUNTIME_DIR");
    });

    let runtime = finding(&report, "runtime-dir");
    assert_eq!(runtime["severity"], "warning", "{runtime:#}");
    assert!(
        text(runtime, "summary").contains("XDG_RUNTIME_DIR isn't set"),
        "{runtime:#}"
    );
    let explanation = text(runtime, "explanation");
    assert!(
        explanation.contains(&format!("/tmp/neno-{}", uid())),
        "says where the sockets go instead: {explanation}"
    );
    assert!(explanation.contains("logind"), "says why: {explanation}");
}

#[test]
fn a_usable_xdg_runtime_dir_is_where_sockets_go() {
    let sandbox = Sandbox::new();

    let report = doctor_json(&sandbox, |_| {});

    let runtime = finding(&report, "runtime-dir");
    assert_eq!(runtime["severity"], "ok", "{runtime:#}");
    assert!(
        text(runtime, "summary").contains(&sandbox.runtime_dir.join("neno").display().to_string()),
        "{runtime:#}"
    );
}

#[test]
fn an_xdg_runtime_dir_that_is_gone_is_explained() {
    let sandbox = Sandbox::new();
    let gone = sandbox.root.join("no-such-run");

    let report = doctor_json(&sandbox, |command| {
        command.env("XDG_RUNTIME_DIR", &gone);
    });

    let runtime = finding(&report, "runtime-dir");
    assert_eq!(runtime["severity"], "warning", "{runtime:#}");
    assert!(
        text(runtime, "summary").contains(&gone.display().to_string()),
        "{runtime:#}"
    );
    assert!(
        text(runtime, "explanation").contains(&format!("/tmp/neno-{}", uid())),
        "{runtime:#}"
    );
}

#[test]
fn the_report_is_printed_with_explanations_under_each_problem() {
    let sandbox = Sandbox::new();

    let output = sandbox
        .server()
        .env_remove("XDG_RUNTIME_DIR")
        .arg("doctor")
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    lines
        .find(|line| line.starts_with("warning: XDG_RUNTIME_DIR isn't set"))
        .unwrap_or_else(|| panic!("no runtime-dir warning in:\n{stdout}"));
    let explanation = lines.next().unwrap_or_default();
    assert!(
        explanation.starts_with("    ") && explanation.trim().len() > 10,
        "an indented explanation follows the warning:\n{stdout}"
    );
    assert!(
        stdout.lines().all(|line| line.chars().count() <= 100),
        "lines are wrapped:\n{stdout}"
    );
    let errors = stdout
        .lines()
        .filter(|line| line.starts_with("error: "))
        .count();
    assert_eq!(
        output.status.success(),
        errors == 0,
        "exits 1 exactly when there are errors:\n{stdout}"
    );
}

#[test]
fn the_install_folder_and_free_space_are_reported() {
    let sandbox = Sandbox::new();

    let report = doctor_json(&sandbox, |_| {});

    let install = finding(&report, "install");
    assert_eq!(install["severity"], "ok", "{install:#}");
    let releases = sandbox.home.join(".local/share/neno");
    assert!(
        text(install, "summary").contains(&releases.display().to_string()),
        "{install:#}"
    );
    // The sandbox's home, state and cache are all under /tmp: one
    // filesystem.
    let storage = finding(&report, "storage");
    assert_eq!(storage["severity"], "ok", "{storage:#}");
    let summary = text(storage, "summary");
    assert!(summary.contains("free"), "{summary}");
    assert!(summary.contains("your home"), "{summary}");
    assert!(summary.contains("Sessions' saved screens"), "{summary}");
}

#[test]
fn neno_folders_on_another_filesystem_are_checked_too() {
    let sandbox = Sandbox::new();

    // /proc is on a filesystem of its own, mounted noexec, that nobody
    // can make folders in.
    let report = doctor_json(&sandbox, |command| {
        command.env("XDG_DATA_HOME", "/proc/self/neno-test");
    });

    let install = finding(&report, "install");
    assert_eq!(install["severity"], "error", "{install:#}");
    assert!(
        text(install, "summary").contains("/proc/self/neno-test/neno"),
        "{install:#}"
    );
    assert!(
        text(install, "explanation").contains("noexec"),
        "{install:#}"
    );
    let storage = findings(&report, "storage");
    assert!(
        storage
            .iter()
            .any(|finding| finding["severity"] == "error"
                && text(finding, "summary").contains("/proc")),
        "the Releases' folder can't be made: {storage:#?}"
    );
}

#[test]
fn a_missing_home_is_an_error() {
    let sandbox = Sandbox::new();

    let report = doctor_json(&sandbox, |command| {
        command.env_remove("HOME");
    });

    let home = finding(&report, "home");
    assert_eq!(home["severity"], "error", "{home:#}");
    assert!(text(home, "summary").contains("HOME"), "{home:#}");
}

#[test]
fn the_logout_policy_of_this_machine_is_reported() {
    let sandbox = Sandbox::new();

    let report = doctor_json(&sandbox, |_| {});

    // What it says depends on the machine; that it says it doesn't.
    let logout = finding(&report, "logout");
    let summary = text(logout, "summary");
    assert!(
        summary.contains("logind") || summary.contains("systemd"),
        "{logout:#}"
    );
    assert!(!findings(&report, "pam").is_empty(), "{report:#}");
}

/// Stops the Session's worker with `signal` and waits until it is gone.
fn stop_worker(sandbox: &Sandbox, session: &str, signal: &str) {
    let worker = sandbox.worker_pid(session).expect("the worker runs");
    common::kill(worker, signal);
    common::wait_for("the worker to stop", || {
        (!common::is_running(worker)).then_some(())
    });
}

#[test]
fn a_session_whose_worker_was_stopped_while_the_host_kept_running_is_reported() {
    let sandbox = Sandbox::booted();
    let session = sandbox.create_session();
    stop_worker(&sandbox, &session, "TERM");

    let report = doctor_json(&sandbox, |_| {});

    let stopped = finding(&report, "sessions");
    assert_eq!(stopped["severity"], "warning", "{stopped:#}");
    let summary = text(stopped, "summary");
    assert!(summary.contains(&session), "{summary}");
    assert!(summary.contains("stopped"), "{summary}");
    assert!(summary.contains("kept running"), "{summary}");
    let explanation = text(stopped, "explanation");
    assert!(explanation.contains("SIGTERM"), "{explanation}");
    assert!(explanation.contains("logout"), "{explanation}");
}

#[test]
fn a_session_whose_worker_was_killed_while_the_host_kept_running_is_reported() {
    let sandbox = Sandbox::booted();
    let session = sandbox.create_session();
    stop_worker(&sandbox, &session, "KILL");

    let report = doctor_json(&sandbox, |_| {});

    let killed = finding(&report, "sessions");
    assert_eq!(killed["severity"], "warning", "{killed:#}");
    let summary = text(killed, "summary");
    assert!(summary.contains(&session), "{summary}");
    assert!(summary.contains("killed"), "{summary}");
}

#[test]
fn sessions_interrupted_by_a_reboot_or_still_running_are_fine() {
    let sandbox = Sandbox::booted();
    let rebooted = sandbox.create_session();
    sandbox.reboot();
    let _running = sandbox.create_session();

    let report = doctor_json(&sandbox, |_| {});

    let sessions = finding(&report, "sessions");
    assert_eq!(sessions["severity"], "ok", "{sessions:#}");
    assert!(
        !text(sessions, "summary").contains(&rebooted),
        "{sessions:#}"
    );
}
