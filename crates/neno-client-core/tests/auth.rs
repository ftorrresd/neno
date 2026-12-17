//! Password, keyboard-interactive and certificate logins against the
//! container Hosts (Seam 1), and the methods neno refuses to pretend it
//! supports.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` (`cargo xtask ci hosts`
//! sets it). Each test's name ends with the distro it runs on, so that
//! `cargo xtask ci hosts --distro NAME` picks it. Needs `ssh-keygen`,
//! `ssh-agent` and `ssh-add`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use neno_client_core::Secret;
use neno_client_core::ssh::{
    AuthMethod, BoxFuture, HostKeyDecision, KnownHostsFiles, NewHostKey, PasswordRequest, Prompter,
    SshConnection, SshTarget, connect,
};
use neno_test_hosts::{Distro, Host, TEST_USER};

/// Starts a Host whose sshd runs with `sshd_options` (`-o Key=Value`
/// pairs), or returns `None` when container tests are off.
fn start(distro: Distro, sshd_options: &[&str]) -> Option<Host> {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return None;
    }
    Some(Host::start_with_sshd_options(distro, sshd_options).expect("start the Host"))
}

/// A password nothing else contains, so that a search for it finds only
/// leaks.
fn unique_password() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("Pw-{nanos:x}-{}", std::process::id())
}

/// Sets the test account's password on `host`.
fn set_password(host: &Host, password: &str) {
    let output = host
        .exec(
            "root",
            &[
                "sh",
                "-c",
                "printf '%s:%s\\n' \"$1\" \"$2\" | chpasswd",
                "sh",
                TEST_USER,
                password,
            ],
        )
        .expect("run chpasswd");
    assert!(output.status.success(), "{output:?}");
}

/// Answers the SSH layer's questions from a script and records them.
#[derive(Default)]
struct Answers {
    passwords: Mutex<Vec<Option<String>>>,
    passwords_asked: Mutex<Vec<PasswordRequest>>,
}

impl Answers {
    /// Answers password requests with `passwords`, in order, then declines.
    fn with_passwords(passwords: &[&str]) -> Arc<Answers> {
        Arc::new(Answers {
            passwords: Mutex::new(passwords.iter().map(|p| Some(p.to_string())).collect()),
            ..Answers::default()
        })
    }

    fn passwords_asked(&self) -> Vec<PasswordRequest> {
        self.passwords_asked.lock().unwrap().clone()
    }
}

/// Takes the next scripted answer, or `None` once they have run out.
fn next<T>(answers: &Mutex<Vec<Option<T>>>) -> Option<T> {
    let mut answers = answers.lock().unwrap();
    if answers.is_empty() {
        None
    } else {
        answers.remove(0)
    }
}

impl Prompter for Answers {
    fn confirm_new_host_key<'a>(&'a self, _key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        Box::pin(async { HostKeyDecision::Trust })
    }

    fn password<'a>(&'a self, request: &'a PasswordRequest) -> BoxFuture<'a, Option<Secret>> {
        self.passwords_asked.lock().unwrap().push(request.clone());
        let answer = next(&self.passwords).map(Secret::from);
        Box::pin(async move { answer })
    }
}

/// A scratch directory for neno's files: its own known_hosts file, keys.
struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    fn new() -> Scratch {
        let dir = tempfile::tempdir().expect("temporary directory");
        std::fs::write(dir.path().join("openssh_known_hosts"), "").unwrap();
        Scratch { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn target(&self, host: &Host, auth: Vec<AuthMethod>) -> SshTarget {
        let files = KnownHostsFiles {
            openssh: vec![self.path("openssh_known_hosts")],
            neno: self.path("neno/known_hosts"),
        };
        let mut target = SshTarget::new("127.0.0.1", host.ssh_addr().port(), TEST_USER, files);
        target.auth = auth;
        target
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

async fn run(connection: &SshConnection, command: &str) -> String {
    let output = connection.exec(command).await.expect("exec");
    assert_eq!(output.exit_status, Some(0), "{command}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn assert_logged_in(result: Result<SshConnection, impl std::fmt::Debug>) -> SshConnection {
    match result {
        Ok(connection) => connection,
        Err(error) => panic!("login failed: {error:?}"),
    }
}

/// A password from the Prompter logs in, and the Client remembers it: the
/// next connect with the same store asks nothing.
fn password_logs_in_and_is_remembered(distro: Distro) {
    let Some(host) = start(distro, &["-o", "PasswordAuthentication=yes"]) else {
        return;
    };
    let password = unique_password();
    set_password(&host, &password);
    let scratch = Scratch::new();
    let target = scratch.target(&host, vec![AuthMethod::Password]);

    runtime().block_on(async {
        let answers = Answers::with_passwords(&[&password]);
        let connection = assert_logged_in(connect(&target, answers.clone()).await);
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        let asked = answers.passwords_asked();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].user, TEST_USER);
        assert_eq!(asked[0].port, host.ssh_addr().port());
        assert_eq!(asked[0].attempt, 1);
        connection.disconnect().await.expect("disconnect");

        let again = Answers::with_passwords(&[]);
        let connection = assert_logged_in(connect(&target, again.clone()).await);
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        assert!(
            again.passwords_asked().is_empty(),
            "the password was asked again"
        );
    });
}

#[test]
fn password_logs_in_on_almalinux_9() {
    password_logs_in_and_is_remembered(Distro::AlmaLinux9);
}
