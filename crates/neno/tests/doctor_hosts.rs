//! `neno --version` and `neno --doctor` on a machine with no display
//! stack at all: a container Host without a display server or any display
//! library, reached as over SSH. neno starts, since it loads the display
//! libraries only when it opens a window (ADR 0010), and `--doctor` lists
//! every one as missing, with the package to install.
//!
//! Ubuntu 24.04, the CI runners' own distribution, so the `neno` built
//! there runs in it. Gated: runs only with `NENO_CONTAINER_TESTS=1`
//! (`cargo xtask ci hosts` sets it). The test's name ends with its distro
//! (see AGENTS.md).

use std::path::Path;
use std::process::Output;

use neno_test_hosts::{Distro, Host, TEST_USER};

const NENO: &str = "/usr/local/bin/neno";

/// `neno args` as the test account, with an SSH login's environment.
fn neno(host: &Host, args: &[&str]) -> Output {
    let mut argv = vec![
        "env",
        "-i",
        "HOME=/home/neno-test",
        "USER=neno-test",
        "PATH=/usr/bin:/bin",
        NENO,
    ];
    argv.extend_from_slice(args);
    host.exec(TEST_USER, &argv).expect("run neno")
}

#[test]
fn neno_explains_what_is_missing_without_a_desktop_on_ubuntu_24_04() {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let host = Host::start(Distro::Ubuntu2404).expect("start the Host");
    host.copy_in(Path::new(env!("CARGO_BIN_EXE_neno")), NENO, TEST_USER)
        .expect("copy neno in");

    let version = neno(&host, &["--version"]);
    assert!(version.status.success(), "{version:?}");
    assert_eq!(
        String::from_utf8_lossy(&version.stdout),
        format!("neno {}\n", neno_client_core::RELEASE_ID)
    );

    let doctor = neno(&host, &["--doctor"]);
    let report = String::from_utf8_lossy(&doctor.stdout);
    assert!(report.contains("warning: no display server"), "{report}");
    for (library, package) in [
        ("libwayland-client.so.0", "libwayland-client0"),
        ("libxkbcommon.so.0", "libxkbcommon0"),
        ("libX11.so.6", "libx11-6"),
        ("libX11-xcb.so.1", "libx11-xcb1"),
        ("libXi.so.6", "libxi6"),
        ("libXfixes.so.3", "libxfixes3"),
        ("libxcb.so.1", "libxcb1"),
        ("libxkbcommon-x11.so.0", "libxkbcommon-x11-0"),
    ] {
        let (line, rest) = report
            .split_once(&format!("error: {library} for "))
            .map(|(_, rest)| rest.split_once('\n').unwrap())
            .unwrap_or_else(|| panic!("{library} isn't an error:\n{report}"));
        assert!(line.ends_with(": missing"), "{line}");
        let explanation: String = rest
            .lines()
            .take_while(|line| line.starts_with("    "))
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            explanation.contains(&format!("apt install {package}")),
            "{library}: {explanation}"
        );
    }
    assert!(!doctor.status.success(), "missing libraries are errors");
}
