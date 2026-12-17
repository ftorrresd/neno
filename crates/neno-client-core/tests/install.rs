//! Installing neno-server on the container Hosts (Seam 1): first installs,
//! idempotent and concurrent installs, interrupted and corrupt uploads, and
//! the Hosts where installing can't work, each with its own explanation.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` and needs
//! `NENO_SERVER_BIN` (`cargo xtask ci hosts` sets both). Each test's name
//! ends with the distro it runs on (see AGENTS.md). Needs `ssh-keygen` and
//! `sha256sum`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use neno_client_core::install::{
    InstallError, InstallEvent, InstallOptions, InstallOutcome, InstalledRelease, ServerRelease,
    ensure_installed,
};
use neno_client_core::ssh::{
    AuthMethod, BoxFuture, HostKeyDecision, KnownHostsFiles, NewHostKey, Prompter, SshConnection,
    SshTarget, connect,
};
use neno_test_hosts::{Distro, Host, HostOptions, TEST_USER};

const HOME: &str = "/home/neno-test";

/// Trusts every host key; asks nothing else.
struct Trusting;

impl Prompter for Trusting {
    fn confirm_new_host_key<'a>(&'a self, _key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        Box::pin(async { HostKeyDecision::Trust })
    }
}

/// A started Host, a key that logs in to it, and the Release to install.
struct Fixture {
    host: Host,
    scratch: tempfile::TempDir,
    key: PathBuf,
    release: ServerRelease,
}

impl Fixture {
    /// Starts a Host with `options` and authorizes a fresh key in the test
    /// account's `~/.ssh/authorized_keys`. `None` when container tests are off.
    fn start(distro: Distro, options: HostOptions) -> Option<Fixture> {
        let fixture = Fixture::start_without_key(distro, options)?;
        let public = std::fs::read_to_string(fixture.key.with_extension("pub")).unwrap();
        fixture
            .host
            .authorize_key(TEST_USER, public.trim())
            .expect("authorize the key");
        Some(fixture)
    }

    fn start_without_key(distro: Distro, options: HostOptions) -> Option<Fixture> {
        if !neno_test_hosts::enabled() {
            eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
            return None;
        }
        let host = Host::start_with(distro, &options).expect("start the Host");
        let scratch = tempfile::tempdir().unwrap();
        let key = scratch.path().join("id_ed25519");
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .expect("run ssh-keygen");
        assert!(status.success());
        Some(Fixture {
            host,
            scratch,
            key,
            release: release_under_test(),
        })
    }

    async fn connect(&self) -> SshConnection {
        let files = KnownHostsFiles {
            openssh: vec![],
            neno: self.scratch.path().join("known_hosts"),
        };
        let mut target = SshTarget::new("127.0.0.1", self.host.ssh_addr().port(), TEST_USER, files);
        target.auth = vec![AuthMethod::KeyFile(self.key.clone())];
        connect(&target, Arc::new(Trusting)).await.expect("connect")
    }

    /// Runs a shell script on the Host as `user` and returns its stdout.
    fn sh(&self, user: &str, script: &str) -> String {
        let output = self.host.exec(user, &["sh", "-c", script]).expect("exec");
        assert!(output.status.success(), "{script}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn release_dir(&self) -> String {
        format!(
            "{HOME}/.local/share/neno/releases/{}",
            self.release.release_id()
        )
    }
}

/// The static neno-server from `NENO_SERVER_BIN`, with the Release ID it
/// reports itself.
fn release_under_test() -> ServerRelease {
    let path = neno_test_hosts::server_bin();
    let output = Command::new(&path).arg("version").output().expect("run it");
    let identity = String::from_utf8(output.stdout).unwrap();
    let release_id = identity
        .lines()
        .find_map(|line| line.strip_prefix("release-id: "))
        .expect("a release-id line")
        .to_owned();
    ServerRelease::from_binary(release_id, std::fs::read(&path).unwrap()).expect("a Release")
}

/// What `sha256sum` says about a local file.
fn local_sha256(path: &Path) -> String {
    let output = Command::new("sha256sum").arg(path).output().unwrap();
    String::from_utf8(output.stdout).unwrap()[..64].to_owned()
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// The Host holds exactly the Release under test, intact, private, with
/// nothing left over from installing it.
fn assert_installed(fixture: &Fixture, installed: &InstalledRelease) {
    let dir = fixture.release_dir();
    assert_eq!(installed.server_path, format!("{dir}/neno-server"));
    assert_eq!(installed.release_id, fixture.release.release_id());
    let digest = fixture.sh(TEST_USER, &format!("sha256sum {dir}/neno-server"));
    assert_eq!(
        &digest[..64],
        local_sha256(&neno_test_hosts::server_bin()),
        "the installed binary differs from the one uploaded"
    );
    let version = fixture.sh(TEST_USER, &format!("{dir}/neno-server version"));
    assert!(
        version.contains(&format!("release-id: {}", fixture.release.release_id())),
        "{version}"
    );
    let modes = fixture.sh(
        TEST_USER,
        &format!(
            "stat -c '%a %U' {HOME}/.local/share/neno {HOME}/.local/share/neno/releases {dir} {dir}/neno-server"
        ),
    );
    assert_eq!(
        modes.lines().collect::<Vec<_>>(),
        ["700 neno-test"; 4],
        "directories and the binary are private"
    );
    assert_eq!(
        fixture.sh(
            TEST_USER,
            &format!("ls -A {HOME}/.local/share/neno/releases")
        ),
        fixture.release.release_id(),
        "one Release"
    );
    assert_eq!(
        fixture.sh(
            TEST_USER,
            &format!("ls -A {HOME}/.local/share/neno/staging; ls -A {HOME}/.local/share/neno")
        ),
        "releases\nstaging",
        "no staged uploads and no lock left behind"
    );
}

/// sshd with no `Subsystem` line: no SFTP.
fn without_sftp() -> HostOptions {
    HostOptions {
        root_setup: Some(
            "grep -rl '^Subsystem' /etc/ssh | xargs -r sed -i '/^Subsystem/d'".to_owned(),
        ),
        ..HostOptions::default()
    }
}

/// Whether the Host accepts an SFTP subsystem request.
async fn sftp_available(connection: &SshConnection) -> bool {
    let mut channel = connection.open_session_channel().await.unwrap();
    channel.request_subsystem(true, "sftp").await.unwrap();
    loop {
        match channel.wait().await {
            Some(russh::ChannelMsg::Success) => return true,
            Some(russh::ChannelMsg::Failure) | None => return false,
            Some(_) => {}
        }
    }
}

/// On every distribution, with SFTP disabled: the first connect installs
/// the Release, and the next one finds it and changes nothing.
fn installs_once_without_sftp(distro: Distro) {
    let Some(fixture) = Fixture::start(distro, without_sftp()) else {
        return;
    };
    runtime().block_on(async {
        let connection = fixture.connect().await;
        assert!(!sftp_available(&connection).await, "SFTP is disabled");

        let installed = ensure_installed(&connection, &fixture.release, &InstallOptions::default())
            .await
            .expect("install");
        assert_eq!(installed.outcome, InstallOutcome::Installed);
        assert_eq!(installed.releases, [fixture.release.release_id()]);
        assert_installed(&fixture, &installed);
        let binary = format!("{}/neno-server", fixture.release_dir());
        let before = fixture.sh(TEST_USER, &format!("stat -c '%i %Y' {binary}"));

        let again = fixture.connect().await;
        let second = ensure_installed(&again, &fixture.release, &InstallOptions::default())
            .await
            .expect("install again");
        assert_eq!(second.outcome, InstallOutcome::AlreadyInstalled);
        assert_eq!(second.server_path, installed.server_path);
        assert_installed(&fixture, &second);
        assert_eq!(
            fixture.sh(TEST_USER, &format!("stat -c '%i %Y' {binary}")),
            before,
            "the installed binary was left alone"
        );
    });
}

#[test]
fn installs_once_on_almalinux_8() {
    installs_once_without_sftp(Distro::AlmaLinux8);
}

#[test]
fn installs_once_on_almalinux_9() {
    installs_once_without_sftp(Distro::AlmaLinux9);
}

#[test]
fn installs_once_on_ubuntu_20_04() {
    installs_once_without_sftp(Distro::Ubuntu2004);
}

#[test]
fn installs_once_on_ubuntu_24_04() {
    installs_once_without_sftp(Distro::Ubuntu2404);
}

#[test]
fn installs_once_on_debian_11() {
    installs_once_without_sftp(Distro::Debian11);
}

#[test]
fn installs_once_on_centos_7() {
    installs_once_without_sftp(Distro::CentOS7);
}

#[test]
fn concurrent_installs_converge_on_one_on_ubuntu_24_04() {
    let Some(fixture) = Fixture::start(Distro::Ubuntu2404, HostOptions::default()) else {
        return;
    };
    runtime().block_on(async {
        let (first, second, third) =
            tokio::join!(fixture.connect(), fixture.connect(), fixture.connect());
        let options = InstallOptions::default();
        let (a, b, c) = tokio::join!(
            ensure_installed(&first, &fixture.release, &options),
            ensure_installed(&second, &fixture.release, &options),
            ensure_installed(&third, &fixture.release, &options),
        );
        let all = [
            a.expect("install"),
            b.expect("install"),
            c.expect("install"),
        ];
        let uploads = all
            .iter()
            .filter(|installed| installed.outcome == InstallOutcome::Installed)
            .count();
        assert_eq!(uploads, 1, "exactly one Client uploaded: {all:?}");
        for installed in &all {
            assert_installed(&fixture, installed);
        }
    });
}
