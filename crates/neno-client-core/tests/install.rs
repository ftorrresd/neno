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

impl Fixture {
    /// Waits until `script` prints `expected` on the Host (as the test
    /// user), for at most 10 s.
    fn eventually(&self, script: &str, expected: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let output = self.host.exec(TEST_USER, &["sh", "-c", script]).unwrap();
            let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if text == expected {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{script}: {text:?}, expected {expected:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}

const NENO: &str = "/home/neno-test/.local/share/neno";

/// Starts an install and drops the connection once `fraction` of the
/// binary has been sent.
async fn interrupt_upload(fixture: &Fixture, fraction: f64) {
    let connection = fixture.connect().await;
    let reached = Arc::new(tokio::sync::Notify::new());
    let notify = reached.clone();
    let options = InstallOptions {
        on_event: Some(Arc::new(move |event: &InstallEvent| {
            if let InstallEvent::Uploading { sent, total } = event
                && *sent as f64 >= *total as f64 * fraction
            {
                notify.notify_one();
            }
        })),
        ..InstallOptions::default()
    };
    tokio::select! {
        biased;
        () = reached.notified() => {}
        result = ensure_installed(&connection, &fixture.release, &options) => {
            panic!("the install finished: {result:?}")
        }
    }
    // The Client goes away.
    drop(connection);
}

#[test]
fn an_interrupted_upload_is_never_activated_on_debian_11() {
    let Some(fixture) = Fixture::start(Distro::Debian11, HostOptions::default()) else {
        return;
    };
    let nothing_installed = (
        format!("ls -A {NENO}/releases {NENO}/staging; ls -A {NENO}"),
        format!("{NENO}/releases:\n\n{NENO}/staging:\nreleases\nstaging"),
    );
    runtime().block_on(async {
        // Halfway through, and after the last byte but before the Client
        // has checked the upload.
        for fraction in [0.5, 1.0] {
            interrupt_upload(&fixture, fraction).await;
            fixture.eventually(&nothing_installed.0, &nothing_installed.1);
        }

        let again = fixture.connect().await;
        let installed = ensure_installed(&again, &fixture.release, &InstallOptions::default())
            .await
            .expect("install after the interruptions");
        assert_eq!(installed.outcome, InstallOutcome::Installed);
        assert_installed(&fixture, &installed);
    });
}

#[test]
fn a_corrupt_upload_is_never_activated_on_almalinux_8() {
    let Some(fixture) = Fixture::start(Distro::AlmaLinux8, HostOptions::default()) else {
        return;
    };
    // The manifest promises other bytes than the ones sent.
    let promised = "0123456789abcdef".repeat(4);
    let corrupt = ServerRelease::new(
        fixture.release.release_id(),
        fixture.release.binary().to_vec(),
        &promised,
    )
    .unwrap();
    runtime().block_on(async {
        let connection = fixture.connect().await;
        let error = ensure_installed(&connection, &corrupt, &InstallOptions::default())
            .await
            .expect_err("a corrupt upload");
        match &error {
            InstallError::DigestMismatch { expected, reported } => {
                assert_eq!(expected, &promised);
                assert_eq!(reported, &local_sha256(&neno_test_hosts::server_bin()));
            }
            other => panic!("expected DigestMismatch, got {other:?}"),
        }
        assert!(error.to_string().contains("corrupt"), "{error}");
        assert_eq!(
            fixture.sh(
                TEST_USER,
                &format!("ls -A {NENO}/releases {NENO}/staging; ls -A {NENO}")
            ),
            format!("{NENO}/releases:\n\n{NENO}/staging:\nreleases\nstaging"),
            "nothing was activated or left behind"
        );
    });
}

#[test]
fn a_damaged_release_is_replaced_on_ubuntu_20_04() {
    let Some(fixture) = Fixture::start(Distro::Ubuntu2004, HostOptions::default()) else {
        return;
    };
    runtime().block_on(async {
        let connection = fixture.connect().await;
        ensure_installed(&connection, &fixture.release, &InstallOptions::default())
            .await
            .expect("install");
        // A disk error, or a careless edit.
        fixture.sh(
            TEST_USER,
            &format!("printf x >> {}/neno-server", fixture.release_dir()),
        );

        let repaired = ensure_installed(&connection, &fixture.release, &InstallOptions::default())
            .await
            .expect("repair");
        assert_eq!(repaired.outcome, InstallOutcome::Replaced);
        assert_installed(&fixture, &repaired);
    });
}

/// Login scripts that print on stdout are explained; text on stderr is
/// harmless.
fn noisy_login_scripts(distro: Distro) {
    let Some(fixture) = Fixture::start(distro, HostOptions::default()) else {
        return;
    };
    // Above the early `return` that some distributions' ~/.bashrc has for
    // non-interactive shells.
    fixture.sh(
        TEST_USER,
        "sed -i '1i echo \"Welcome to the cluster\"' ~/.bashrc",
    );
    runtime().block_on(async {
        let connection = fixture.connect().await;
        let error = ensure_installed(&connection, &fixture.release, &InstallOptions::default())
            .await
            .expect_err("noisy login scripts");
        match &error {
            InstallError::NoisyLoginScripts { output } => {
                assert_eq!(output, "Welcome to the cluster\n")
            }
            other => panic!("expected NoisyLoginScripts, got {other:?}"),
        }
        let message = error.to_string();
        assert!(
            message.contains("login scripts") && message.contains("Welcome to the cluster"),
            "{message}"
        );

        fixture.sh(
            TEST_USER,
            "sed -i '1s/.*/echo \"Welcome to the cluster\" >\\&2/' ~/.bashrc",
        );
        let installed = ensure_installed(&connection, &fixture.release, &InstallOptions::default())
            .await
            .expect("install with text on stderr only");
        assert_installed(&fixture, &installed);
    });
}

#[test]
fn noisy_login_scripts_are_explained_on_debian_11() {
    noisy_login_scripts(Distro::Debian11);
}

#[test]
fn noisy_login_scripts_are_explained_on_almalinux_9() {
    noisy_login_scripts(Distro::AlmaLinux9);
}

#[test]
fn an_unsupported_platform_is_explained_on_ubuntu_24_04() {
    let Some(fixture) = Fixture::start(Distro::Ubuntu2404, HostOptions::default()) else {
        return;
    };
    // This Host claims to be an ARM machine.
    fixture.sh(
        TEST_USER,
        r#"real=$(command -v uname) && mkdir -p ~/fake &&
printf '#!/bin/sh\ncase $1 in -m) echo aarch64 ;; *) exec %s "$@" ;; esac\n' "$real" > ~/fake/uname &&
chmod +x ~/fake/uname && sed -i '1i PATH=$HOME/fake:$PATH' ~/.bashrc"#,
    );
    runtime().block_on(async {
        let connection = fixture.connect().await;
        let error = ensure_installed(&connection, &fixture.release, &InstallOptions::default())
            .await
            .expect_err("an ARM Host");
        match &error {
            InstallError::UnsupportedPlatform { os, arch } => {
                assert_eq!((os.as_str(), arch.as_str()), ("Linux", "aarch64"))
            }
            other => panic!("expected UnsupportedPlatform, got {other:?}"),
        }
        assert_eq!(
            error.to_string(),
            "this Host runs Linux on aarch64, but neno-server is only available for Linux on x86_64"
        );
    });
}

/// `podman run` arguments that mount a fresh tmpfs over the test account's
/// home, with these mount options.
fn tmpfs_home(mount_options: &str) -> HostOptions {
    HostOptions {
        podman_args: vec!["--tmpfs".to_owned(), format!("{HOME}:{mount_options}")],
        ..HostOptions::default()
    }
}

impl Fixture {
    /// Starts a Host whose test account's home is a tmpfs with
    /// `mount_options`, owned by the account, with the key authorized.
    fn with_tmpfs_home(distro: Distro, mount_options: &str) -> Option<Fixture> {
        let fixture = Fixture::start_without_key(distro, tmpfs_home(mount_options))?;
        fixture.sh("root", &format!("chown {TEST_USER}: {HOME}"));
        let public = std::fs::read_to_string(fixture.key.with_extension("pub")).unwrap();
        fixture
            .host
            .authorize_key(TEST_USER, public.trim())
            .expect("authorize the key");
        Some(fixture)
    }

    async fn install_error(&self) -> InstallError {
        let connection = self.connect().await;
        ensure_installed(&connection, &self.release, &InstallOptions::default())
            .await
            .expect_err("the install should fail")
    }
}

#[test]
fn a_noexec_home_is_explained_on_almalinux_9() {
    let Some(fixture) =
        Fixture::with_tmpfs_home(Distro::AlmaLinux9, "rw,noexec,size=64m,mode=0700")
    else {
        return;
    };
    let error = runtime().block_on(fixture.install_error());
    match &error {
        InstallError::NoExec { root, mount_point } => {
            assert_eq!(root, NENO);
            assert_eq!(mount_point, HOME);
        }
        other => panic!("expected NoExec, got {other:?}"),
    }
    assert!(
        error
            .to_string()
            .contains("/home/neno-test is mounted noexec"),
        "{error}"
    );
}

#[test]
fn a_read_only_home_is_explained_on_debian_11() {
    // The key can't live in a read-only home.
    let mut options = tmpfs_home("ro,mode=0755");
    options.sshd_args = vec![
        "-o".to_owned(),
        "AuthorizedKeysFile /etc/ssh/neno-keys/%u".to_owned(),
    ];
    let Some(fixture) = Fixture::start_without_key(Distro::Debian11, options) else {
        return;
    };
    let public = std::fs::read_to_string(fixture.key.with_extension("pub")).unwrap();
    fixture.sh(
        "root",
        &format!(
            "mkdir -p /etc/ssh/neno-keys && echo '{}' > /etc/ssh/neno-keys/{TEST_USER}",
            public.trim()
        ),
    );
    let error = runtime().block_on(fixture.install_error());
    match &error {
        InstallError::ReadOnly { root, at } => {
            assert_eq!(root, NENO);
            assert_eq!(at, HOME);
        }
        other => panic!("expected ReadOnly, got {other:?}"),
    }
    assert!(
        error.to_string().contains("read-only file system"),
        "{error}"
    );
}

#[test]
fn a_full_disk_is_explained_on_centos_7() {
    let Some(fixture) = Fixture::with_tmpfs_home(Distro::CentOS7, "rw,exec,size=2m,mode=0700")
    else {
        return;
    };
    let error = runtime().block_on(fixture.install_error());
    match &error {
        InstallError::DiskFull {
            root,
            available_kib,
            needed,
        } => {
            assert_eq!(root, NENO);
            assert!(
                available_kib.is_some_and(|kib| kib <= 2048),
                "{available_kib:?}"
            );
            assert_eq!(*needed, fixture.release.size());
        }
        other => panic!("expected DiskFull, got {other:?}"),
    }
    assert!(error.to_string().contains("not enough space"), "{error}");
}

#[test]
fn a_disk_that_fills_up_during_the_upload_is_explained_on_ubuntu_20_04() {
    let Some(fixture) = Fixture::with_tmpfs_home(Distro::Ubuntu2004, "rw,exec,size=48m,mode=0700")
    else {
        return;
    };
    let (fill, filling) = std::sync::mpsc::channel::<std::sync::mpsc::Sender<()>>();
    let error = std::thread::scope(|scope| {
        // Fills the disk when the upload has begun, as some other program might.
        scope.spawn(|| {
            for done in filling {
                fixture.sh(
                    "root",
                    &format!("dd if=/dev/zero of={HOME}/filler bs=1M 2>/dev/null; true"),
                );
                let _ = done.send(());
            }
        });
        let fill = Mutex::new(Some(fill));
        let options = InstallOptions {
            on_event: Some(Arc::new(move |event: &InstallEvent| {
                if let InstallEvent::Uploading { .. } = event
                    && let Some(fill) = fill.lock().unwrap().take()
                {
                    let (done, filled) = std::sync::mpsc::channel();
                    fill.send(done).unwrap();
                    filled.recv().unwrap();
                }
            })),
            ..InstallOptions::default()
        };
        runtime().block_on(async {
            let connection = fixture.connect().await;
            ensure_installed(&connection, &fixture.release, &options)
                .await
                .expect_err("the disk fills up")
        })
    });
    match &error {
        InstallError::DiskFull { root, needed, .. } => {
            assert_eq!(root, NENO);
            assert_eq!(*needed, fixture.release.size());
        }
        other => panic!("expected DiskFull, got {other:?}"),
    }
    fixture.eventually(
        &format!("ls -A {NENO}/releases {NENO}/staging; ls -A {NENO}"),
        &format!("{NENO}/releases:\n\n{NENO}/staging:\nreleases\nstaging"),
    );
}

#[test]
fn a_directory_owned_by_someone_else_is_explained_on_almalinux_8() {
    let Some(fixture) = Fixture::start(Distro::AlmaLinux8, HostOptions::default()) else {
        return;
    };
    fixture.sh(
        "root",
        &format!("mkdir -p {HOME}/.local && chown root: {HOME}/.local && chmod 755 {HOME}/.local"),
    );
    let error = runtime().block_on(fixture.install_error());
    match &error {
        InstallError::PermissionDenied { path, at, owner } => {
            assert_eq!(path, &format!("{NENO}/releases"));
            assert_eq!(at, &format!("{HOME}/.local"));
            assert_eq!(owner, "drwxr-xr-x root root");
        }
        other => panic!("expected PermissionDenied, got {other:?}"),
    }
    assert!(
        error.to_string().contains("is not writable by you"),
        "{error}"
    );
}

/// The install lock, as `install.sh` writes it (see notes/install.md).
const LOCK: &str = "/home/neno-test/.local/share/neno/install.lock";

impl Fixture {
    /// This machine's key and boot ID, as the installer computes them.
    fn machine_and_boot(&self) -> (String, String) {
        let text = self.sh(
            TEST_USER,
            "m=$(cat /etc/machine-id 2>/dev/null); [ -n \"$m\" ] || m=host-$(uname -n); \
             echo \"$m\"; cat /proc/sys/kernel/random/boot_id",
        );
        let mut lines = text.lines().map(str::to_owned);
        (lines.next().unwrap(), lines.next().unwrap())
    }

    /// Leaves an install lock with these fields behind.
    fn leave_lock(&self, fields: &str) {
        self.sh(
            TEST_USER,
            &format!("mkdir -p {NENO}/staging && ln -s 'neno-install-lock {fields}' {LOCK}"),
        );
    }

    /// Starts a long-lived process as the test user: its PID and start time.
    fn live_process(&self) -> (u32, String) {
        let pid: u32 = self
            .sh(TEST_USER, "nohup sleep 600 >/dev/null 2>&1 & echo $!")
            .parse()
            .unwrap();
        let start = self.sh(
            TEST_USER,
            &format!("sed 's/.*) //' /proc/{pid}/stat | cut -d ' ' -f 20"),
        );
        (pid, start)
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn locks_left_by_dead_installs_are_removed_on_almalinux_9() {
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9, HostOptions::default()) else {
        return;
    };
    let (machine, boot) = fixture.machine_and_boot();
    let host = machine.trim_start_matches("host-").to_owned();
    let dead: u32 = fixture.sh(TEST_USER, "sh -c 'echo $$'").parse().unwrap();
    let (live, live_start) = fixture.live_process();
    let id = fixture.release.release_id().to_owned();
    // A process that has exited, and a live process but a lock from before
    // the last reboot.
    let locks = [
        (
            dead,
            format!(
                "machine={machine} host={host} boot={boot} pid={dead} start=1 time={}",
                now()
            ),
        ),
        (
            live,
            format!(
                "machine={machine} host={host} boot=0-old-boot pid={live} start={live_start} time={}",
                now() - 600
            ),
        ),
    ];
    runtime().block_on(async {
        for (pid, fields) in locks {
            fixture.sh(TEST_USER, &format!("rm -rf {NENO}/releases/{id}"));
            fixture.leave_lock(&fields);
            // And the upload that died with it.
            fixture.sh(
                TEST_USER,
                &format!("mkdir -p {NENO}/staging/{id}.dead && echo partial > {NENO}/staging/{id}.dead/neno-server"),
            );

            let connection = fixture.connect().await;
            let installed =
                ensure_installed(&connection, &fixture.release, &InstallOptions::default())
                    .await
                    .expect("install despite the stale lock");
            assert_eq!(installed.outcome, InstallOutcome::Installed);
            assert_eq!(installed.stale_locks_removed.len(), 1);
            assert_eq!(installed.stale_locks_removed[0].pid, Some(pid));
            assert_installed(&fixture, &installed);
        }
    });
}

#[test]
fn a_lock_held_by_a_live_install_is_waited_for_on_centos_7() {
    let Some(fixture) = Fixture::start(Distro::CentOS7, HostOptions::default()) else {
        return;
    };
    let (machine, boot) = fixture.machine_and_boot();
    let (pid, start) = fixture.live_process();
    fixture.leave_lock(&format!(
        "machine={machine} host=somewhere boot={boot} pid={pid} start={start} time={}",
        now()
    ));
    let runtime = runtime();
    let connection = runtime.block_on(fixture.connect());

    let waits = Arc::new(Mutex::new(Vec::new()));
    let seen = waits.clone();
    let options = InstallOptions {
        lock_wait: std::time::Duration::from_secs(2),
        on_event: Some(Arc::new(move |event: &InstallEvent| {
            if let InstallEvent::WaitingForLock(owner) = event {
                seen.lock().unwrap().push(owner.clone());
            }
        })),
        ..InstallOptions::default()
    };
    let error = runtime
        .block_on(ensure_installed(&connection, &fixture.release, &options))
        .expect_err("the lock is held");
    match &error {
        InstallError::InstallBusy {
            lock,
            owner,
            waited,
        } => {
            assert_eq!(lock, LOCK);
            assert_eq!(owner.pid, Some(pid));
            assert_eq!(waited.as_secs(), 2);
        }
        other => panic!("expected InstallBusy, got {other:?}"),
    }
    assert!(
        error.to_string().contains(&format!("kill {pid}")),
        "{error}"
    );
    assert_eq!(waits.lock().unwrap().len(), 1);

    // The holder ends while a Client waits: the Client goes ahead.
    let installed = std::thread::scope(|scope| {
        scope.spawn(|| fixture.sh(TEST_USER, &format!("sleep 2; kill {pid}")));
        runtime
            .block_on(ensure_installed(
                &connection,
                &fixture.release,
                &InstallOptions::default(),
            ))
            .expect("install once the holder is gone")
    });
    assert_eq!(installed.outcome, InstallOutcome::Installed);
    assert_eq!(installed.stale_locks_removed.len(), 1);
    assert_installed(&fixture, &installed);
}

#[test]
fn a_lock_from_another_machine_is_explained_on_ubuntu_24_04() {
    let Some(fixture) = Fixture::start(Distro::Ubuntu2404, HostOptions::default()) else {
        return;
    };
    fixture.leave_lock(&format!(
        "machine=4a6f1c0e8b2d host=login2 boot=b0b0 pid=4242 start=99 time={}",
        now() - 3600
    ));
    runtime().block_on(async {
        let connection = fixture.connect().await;
        let options = InstallOptions {
            lock_wait: std::time::Duration::from_secs(1),
            ..InstallOptions::default()
        };
        let error = ensure_installed(&connection, &fixture.release, &options)
            .await
            .expect_err("a lock from login2");
        match &error {
            InstallError::StaleLock { lock, owner } => {
                assert_eq!(lock, LOCK);
                assert_eq!(owner.host, "login2");
                assert_eq!(owner.pid, Some(4242));
                assert!(owner.age.as_secs() >= 3600, "{owner:?}");
            }
            other => panic!("expected StaleLock, got {other:?}"),
        }
        assert!(
            error.to_string().contains(&format!("delete {LOCK}")),
            "{error}"
        );

        // Once the user deletes it, installing works.
        fixture.sh(TEST_USER, &format!("rm {LOCK}"));
        let installed = ensure_installed(&connection, &fixture.release, &options)
            .await
            .expect("install");
        assert_installed(&fixture, &installed);
    });
}

/// Needs no container: with `NENO_EMBED_SERVER` set at build time, the
/// Client carries that binary, the digest `sha256sum` gives it, and the
/// Client's own Release ID. Without it, there is no embedded Release.
#[test]
fn the_embedded_release_is_the_server_named_at_build_time() {
    let embedded = ServerRelease::embedded();
    let Some(path) = option_env!("NENO_EMBED_SERVER").filter(|path| !path.is_empty()) else {
        assert!(embedded.is_none());
        return;
    };
    let embedded = embedded.expect("an embedded Release");
    assert_eq!(embedded.binary(), std::fs::read(path).unwrap());
    assert_eq!(embedded.sha256(), local_sha256(Path::new(path)));
    assert_eq!(
        embedded.release_id(),
        option_env!("NENO_RELEASE_ID")
            .filter(|id| !id.is_empty())
            .unwrap_or(concat!(env!("CARGO_PKG_VERSION"), "-dev"))
    );
}

#[test]
fn installs_next_to_other_releases_on_almalinux_9() {
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9, HostOptions::default()) else {
        return;
    };
    // An older Release, installed earlier.
    let older = format!("{NENO}/releases/0.0.0-older");
    fixture
        .host
        .copy_in(&neno_test_hosts::server_bin(), "/tmp/older", TEST_USER)
        .unwrap();
    fixture.sh(
        TEST_USER,
        &format!("mkdir -p {older} && mv /tmp/older {older}/neno-server"),
    );
    let before = fixture.sh(TEST_USER, &format!("stat -c '%i %Y' {older}/neno-server"));
    runtime().block_on(async {
        let connection = fixture.connect().await;
        let installed = ensure_installed(&connection, &fixture.release, &InstallOptions::default())
            .await
            .expect("install");
        assert_eq!(installed.outcome, InstallOutcome::Installed);
        assert_eq!(
            installed.releases,
            ["0.0.0-older", fixture.release.release_id()]
        );
    });
    assert_eq!(
        fixture.sh(TEST_USER, &format!("ls -A {NENO}/releases")),
        format!("0.0.0-older\n{}", fixture.release.release_id())
    );
    assert_eq!(
        fixture.sh(TEST_USER, &format!("stat -c '%i %Y' {older}/neno-server")),
        before,
        "the older Release was left alone"
    );
}
