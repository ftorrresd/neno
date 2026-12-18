//! Every container Host image runs sshd for an unprivileged test account,
//! has no outbound internet, and runs the static `neno-server`.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1`, and needs `NENO_SERVER_BIN`
//! pointing at a static `neno-server`. `cargo xtask ci hosts` sets both.

use std::path::Path;
use std::process::{Command, Output};

use neno_test_hosts::{Distro, Host, TEST_USER};

fn check_host(distro: Distro) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let server = neno_test_hosts::server_bin();
    let host = Host::start(distro).expect("start the Host");

    let banner = host.ssh_banner().expect("read the SSH banner");
    assert!(banner.starts_with("SSH-2.0-OpenSSH"), "{banner:?}");

    let login = ssh_login_runs_id(&host, distro);
    assert!(login.status.success(), "ssh login failed: {login:?}");
    assert_eq!(String::from_utf8_lossy(&login.stdout).trim(), TEST_USER);

    let uid = host.exec(TEST_USER, &["id", "-u"]).expect("run id");
    assert!(uid.status.success());
    let uid = String::from_utf8_lossy(&uid.stdout);
    assert_ne!(uid.trim(), "0", "the test account is unprivileged");

    let outbound = host
        .exec(
            TEST_USER,
            &[
                "timeout",
                "10",
                "bash",
                "-c",
                "exec 3<>/dev/tcp/1.1.1.1/443",
            ],
        )
        .expect("try an outbound connection");
    assert!(!outbound.status.success(), "the Host reached the internet");
    let error = String::from_utf8_lossy(&outbound.stderr);
    assert!(error.contains("Network is unreachable"), "{outbound:?}");

    let version = run_server_version(&host, &server);
    assert!(
        version.status.success(),
        "neno-server version failed on {distro:?}: {version:?}"
    );
    let stdout = String::from_utf8_lossy(&version.stdout);
    assert!(
        stdout.contains("\ntarget: x86_64-unknown-linux-musl\n"),
        "{stdout}"
    );
}

/// Logs in as the test account with a fresh key and runs `id -un`.
fn ssh_login_runs_id(host: &Host, distro: Distro) -> Output {
    let dir = std::env::temp_dir().join(format!(
        "neno-hosts-{}-{}",
        std::process::id(),
        distro.name()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("key directory");
    let key = dir.join("id_ed25519");
    let keygen = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .status()
        .expect("run ssh-keygen");
    assert!(keygen.success());
    let public_key = std::fs::read_to_string(key.with_extension("pub")).expect("public key");
    host.authorize_key(TEST_USER, public_key.trim())
        .expect("authorize the key");

    let output = Command::new("ssh")
        .args([
            "-F",
            "/dev/null",
            "-o",
            "BatchMode=yes",
            "-o",
            "IdentitiesOnly=yes",
            "-o",
            "ConnectTimeout=10",
            // Shown only when the login fails: how far it got.
            "-v",
        ])
        .args([
            "-o",
            "StrictHostKeyChecking=no",
            "-o",
            "UserKnownHostsFile=/dev/null",
        ])
        .arg("-i")
        .arg(&key)
        .args(["-p", &host.ssh_addr().port().to_string()])
        .arg(format!("{TEST_USER}@127.0.0.1"))
        .args(["id", "-un"])
        .output()
        .expect("run ssh");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

/// Installs `server` in the test account's home and runs `neno-server version`.
fn run_server_version(host: &Host, server: &Path) -> Output {
    let installed = format!("/home/{TEST_USER}/neno-server");
    host.copy_in(server, &installed, TEST_USER)
        .expect("copy neno-server in");
    host.exec(TEST_USER, &[&installed, "version"])
        .expect("run neno-server version")
}

#[test]
fn almalinux_8() {
    check_host(Distro::AlmaLinux8);
}

#[test]
fn almalinux_9() {
    check_host(Distro::AlmaLinux9);
}

#[test]
fn ubuntu_20_04() {
    check_host(Distro::Ubuntu2004);
}

#[test]
fn ubuntu_24_04() {
    check_host(Distro::Ubuntu2404);
}

#[test]
fn debian_11() {
    check_host(Distro::Debian11);
}

#[test]
fn centos_7() {
    check_host(Distro::CentOS7);
}
