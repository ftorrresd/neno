//! `neno-server doctor` on container Hosts set up the way that keeps neno
//! from working: a noexec, full home; systemd-logind configured to end
//! users' processes at logout; a PAM session module run when SSH logins
//! end. Each problem is reported with an explanation; a default Host has
//! none (containers don't run systemd, so logind ends nothing there).
//!
//! The containers run no systemd: `/run/systemd/system` (how programs tell
//! systemd is running) is made by hand, and the doctor reads logind's
//! configuration files when `loginctl` can't ask logind.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1`, and needs `NENO_SERVER_BIN`
//! pointing at a static `neno-server`. `cargo xtask ci hosts` sets both.
//! Each test's name ends with the distro it runs on (see AGENTS.md).

use std::process::Output;

use neno_test_hosts::{Distro, Host, HostOptions, TEST_USER};
use serde_json::Value;

const HOME: &str = "/home/neno-test";

/// Outside the home, so a noexec home doesn't stop it running.
const SERVER: &str = "/usr/local/bin/neno-server";

/// Starts a Host of `distro` with `options` and the static neno-server, or
/// `None` when container tests are off.
fn start(distro: Distro, options: HostOptions) -> Option<Host> {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return None;
    }
    let host = Host::start_with(distro, &options).expect("start the Host");
    host.copy_in(&neno_test_hosts::server_bin(), SERVER, TEST_USER)
        .expect("copy neno-server in");
    Some(host)
}

/// `neno-server doctor` run as the test account with a login's
/// environment (no XDG_RUNTIME_DIR: no logind in the container).
fn doctor(host: &Host, args: &[&str]) -> Output {
    let mut argv = vec![
        "env",
        "-i",
        "HOME=/home/neno-test",
        "USER=neno-test",
        "LOGNAME=neno-test",
        "PATH=/usr/bin:/bin",
        SERVER,
        "doctor",
    ];
    argv.extend_from_slice(args);
    host.exec(TEST_USER, &argv).expect("run neno-server doctor")
}

/// The findings of `neno-server doctor --json`, and whether it exited 0.
fn findings(host: &Host) -> (Vec<Value>, bool) {
    let output = doctor(host, &["--json"]);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{error}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    let findings = report["findings"].as_array().unwrap().clone();
    (findings, output.status.success())
}

/// The findings of one check.
fn of<'a>(findings: &'a [Value], check: &str) -> Vec<&'a Value> {
    findings
        .iter()
        .filter(|finding| finding["check"] == check)
        .collect()
}

/// The one finding of `check`.
fn one<'a>(findings: &'a [Value], check: &str) -> &'a Value {
    match of(findings, check).as_slice() {
        [finding] => finding,
        other => panic!("expected one {check} finding, got {other:#?}"),
    }
}

fn text(finding: &Value, field: &str) -> String {
    finding[field].as_str().unwrap_or_default().to_owned()
}

fn root(host: &Host, script: &str) {
    let output = host.exec("root", &["sh", "-c", script]).unwrap();
    assert!(output.status.success(), "{script}: {output:?}");
}

/// systemd "running" and logind configured with `settings`, before sshd
/// starts.
fn logind(settings: &str) -> HostOptions {
    HostOptions {
        root_setup: Some(format!(
            "mkdir -p /run/systemd/system /etc/systemd/logind.conf.d && \
             printf '[Login]\\n{settings}\\n' > /etc/systemd/logind.conf.d/90-test.conf"
        )),
        ..HostOptions::default()
    }
}

#[test]
fn a_noexec_full_home_is_explained_on_almalinux_9() {
    let options = HostOptions {
        podman_args: vec![
            "--tmpfs".to_owned(),
            format!("{HOME}:rw,noexec,size=1m,mode=0700"),
        ],
        ..HostOptions::default()
    };
    let Some(host) = start(Distro::AlmaLinux9, options) else {
        return;
    };
    root(&host, &format!("chown {TEST_USER}: {HOME}"));
    // Fill it up, as a home over quota is.
    let _ = host.exec(
        TEST_USER,
        &["sh", "-c", "dd if=/dev/zero of=fill bs=64k 2>/dev/null"],
    );

    let (findings, success) = findings(&host);

    let install = one(&findings, "install");
    assert_eq!(install["severity"], "error", "{install:#}");
    assert!(
        text(install, "summary").contains(&format!("{HOME}/.local/share/neno")),
        "{install:#}"
    );
    assert!(
        text(install, "explanation").contains("noexec"),
        "{install:#}"
    );
    let full: Vec<_> = of(&findings, "storage")
        .into_iter()
        .filter(|finding| text(finding, "summary").contains("is full"))
        .collect();
    assert_eq!(full.len(), 1, "{findings:#?}");
    assert_eq!(full[0]["severity"], "error");
    assert!(
        text(full[0], "summary").contains(&format!("tmpfs filesystem at {HOME}")),
        "{:#}",
        full[0]
    );
    assert!(!text(full[0], "explanation").is_empty());
    let runtime = one(&findings, "runtime-dir");
    assert_eq!(runtime["severity"], "warning", "{runtime:#}");
    assert!(text(runtime, "summary").contains("XDG_RUNTIME_DIR"));
    assert!(!success, "errors make it exit 1");

    // The text report explains each problem under it.
    let output = doctor(&host, &[]);
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        report.contains("error: programs can't run from"),
        "{report}"
    );
    assert!(report.contains("noexec"), "{report}");
    assert!(
        report.contains("warning: XDG_RUNTIME_DIR isn't set"),
        "{report}"
    );
}

#[test]
fn logind_ending_processes_at_logout_is_explained_on_almalinux_9() {
    let Some(host) = start(Distro::AlmaLinux9, logind("KillUserProcesses=yes")) else {
        return;
    };

    let (findings, success) = findings(&host);

    let logout = one(&findings, "logout");
    assert_eq!(logout["severity"], "error", "{logout:#}");
    assert!(
        text(logout, "summary").contains("ends your processes when you log out"),
        "{logout:#}"
    );
    assert!(
        text(logout, "summary").contains("/etc/systemd/logind.conf.d/90-test.conf"),
        "the setting is traced to its file: {logout:#}"
    );
    let explanation = text(logout, "explanation");
    assert!(explanation.contains("KillUserProcesses"), "{explanation}");
    assert!(explanation.contains("KillExcludeUsers"), "{explanation}");
    assert!(!success);
}

#[test]
fn an_account_logind_leaves_alone_is_fine_on_almalinux_9() {
    let settings = format!("KillUserProcesses=yes\\nKillExcludeUsers=root {TEST_USER}");
    let Some(host) = start(Distro::AlmaLinux9, logind(&settings)) else {
        return;
    };

    let (findings, _) = findings(&host);

    let logout = one(&findings, "logout");
    assert_eq!(logout["severity"], "ok", "{logout:#}");
    assert!(
        text(logout, "summary").contains("KillExcludeUsers"),
        "{logout:#}"
    );
}

#[test]
fn a_pam_module_run_at_logout_is_reported_on_debian_11() {
    let options = HostOptions {
        root_setup: Some(
            "printf 'session optional pam_exec.so quiet /usr/local/sbin/end-user-jobs\\n' \
             >> /etc/pam.d/common-session"
                .to_owned(),
        ),
        ..HostOptions::default()
    };
    let Some(host) = start(Distro::Debian11, options) else {
        return;
    };
    let lines = host
        .exec("root", &["grep", "-c", "", "/etc/pam.d/common-session"])
        .unwrap();
    let last = String::from_utf8_lossy(&lines.stdout).trim().to_owned();

    let (findings, _) = findings(&host);

    let pam = one(&findings, "pam");
    assert_eq!(pam["severity"], "warning", "{pam:#}");
    assert!(
        text(pam, "summary").contains("/usr/local/sbin/end-user-jobs"),
        "{pam:#}"
    );
    assert!(
        text(pam, "summary").contains(&format!("/etc/pam.d/common-session:{last}")),
        "the line is named: {pam:#}"
    );
    assert!(!text(pam, "explanation").is_empty());
}

/// A Host set up as the images are: nothing but the missing
/// XDG_RUNTIME_DIR (no logind, no login session) to report.
fn a_default_host_has_no_errors(distro: Distro) {
    let Some(host) = start(distro, HostOptions::default()) else {
        return;
    };

    let (findings, success) = findings(&host);

    let problems: Vec<_> = findings
        .iter()
        .filter(|finding| finding["severity"] != "ok")
        .map(|finding| (text(finding, "check"), text(finding, "summary")))
        .collect();
    assert_eq!(
        problems,
        [(
            "runtime-dir".to_owned(),
            "XDG_RUNTIME_DIR isn't set".to_owned()
        )],
        "{findings:#?}"
    );
    assert!(success);
    for check in ["install", "storage", "logout", "pam", "sessions"] {
        assert!(
            !of(&findings, check).is_empty(),
            "no {check}: {findings:#?}"
        );
    }
}

#[test]
fn a_default_host_has_no_errors_on_almalinux_8() {
    a_default_host_has_no_errors(Distro::AlmaLinux8);
}

#[test]
fn a_default_host_has_no_errors_on_almalinux_9() {
    a_default_host_has_no_errors(Distro::AlmaLinux9);
}

#[test]
fn a_default_host_has_no_errors_on_ubuntu_20_04() {
    a_default_host_has_no_errors(Distro::Ubuntu2004);
}

#[test]
fn a_default_host_has_no_errors_on_ubuntu_24_04() {
    a_default_host_has_no_errors(Distro::Ubuntu2404);
}

#[test]
fn a_default_host_has_no_errors_on_debian_11() {
    a_default_host_has_no_errors(Distro::Debian11);
}

#[test]
fn a_default_host_has_no_errors_on_centos_7() {
    a_default_host_has_no_errors(Distro::CentOS7);
}
