//! `neno --version` and `neno --doctor` work without a display server, so
//! users can find out what's wrong over SSH (spec, story 123). Display
//! libraries are loaded at run time, not when neno starts (ADR 0010).
//! `doctor_hosts.rs` runs neno on a container Host that has none of them.

use std::path::Path;
use std::process::{Command, Output};

/// The display libraries neno loads at run time: what winit's Wayland and
/// X11 backends and softbuffer open (winit-wayland, winit-x11 0.31,
/// x11rb's `dl-libxcb`, xkbcommon-dl).
const DISPLAY_LIBRARIES: [&str; 8] = [
    "libwayland-client.so.0",
    "libxkbcommon.so.0",
    "libX11.so.6",
    "libX11-xcb.so.1",
    "libXi.so.6",
    "libXfixes.so.3",
    "libxcb.so.1",
    "libxkbcommon-x11.so.0",
];

/// `neno` with nothing but a private home: no display, no ssh-agent.
fn neno(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_neno"));
    command
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin");
    command
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn version_works_without_a_display() {
    let home = tempfile::tempdir().unwrap();

    let output = neno(home.path()).arg("--version").output().unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stdout(&output),
        format!("neno {}\n", neno_client_core::RELEASE_ID)
    );
}

#[test]
fn neno_needs_no_display_library_to_start() {
    let home = tempfile::tempdir().unwrap();

    // glibc's loader says why it loads each library: "needed by" the
    // executable (DT_NEEDED), or "dynamically loaded" (dlopen).
    let output = neno(home.path())
        .arg("--version")
        .env("LD_DEBUG", "files")
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    let trace = String::from_utf8_lossy(&output.stderr);
    let needed: Vec<&str> = trace
        .lines()
        .filter_map(|line| line.split("file=").nth(1))
        .filter_map(|rest| rest.split_once(" [0];  needed by "))
        .filter(|(_, by)| by.starts_with(env!("CARGO_BIN_EXE_neno")))
        .map(|(library, _)| library)
        .collect();
    assert!(needed.contains(&"libc.so.6"), "no loader trace: {trace}");
    for library in DISPLAY_LIBRARIES {
        assert!(
            !needed.contains(&library),
            "neno can't start without {library}: {needed:?}"
        );
    }
}

#[test]
fn doctor_works_without_a_display_and_lists_the_display_libraries() {
    let home = tempfile::tempdir().unwrap();

    let output = neno(home.path()).arg("--doctor").output().unwrap();

    let report = stdout(&output);
    let lines: Vec<&str> = report.lines().collect();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("warning: no display server")),
        "{report}"
    );
    for library in DISPLAY_LIBRARIES {
        let line = lines
            .iter()
            .find(|line| line.contains(library))
            .unwrap_or_else(|| panic!("{library} isn't listed:\n{report}"));
        assert!(
            line.ends_with(" found") || line.ends_with(" missing"),
            "{line}"
        );
    }
    let errors = lines
        .iter()
        .filter(|line| line.starts_with("error: "))
        .count();
    assert_eq!(output.status.success(), errors == 0, "{report}");
}

#[test]
fn doctor_reports_the_release_and_the_config_file() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/neno/config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "[hosts.web]\nport = 0\n").unwrap();

    let output = neno(home.path()).arg("--doctor").output().unwrap();

    let report = stdout(&output);
    assert!(
        report.contains(&format!("neno {}", neno_client_core::RELEASE_ID)),
        "{report}"
    );
    let config_line = report
        .lines()
        .find(|line| line.contains(&config.display().to_string()))
        .unwrap_or_else(|| panic!("the config file isn't mentioned:\n{report}"));
    assert!(config_line.starts_with("error: "), "{config_line}");
    assert!(!output.status.success());
}
