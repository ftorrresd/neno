//! Password, keyboard-interactive and certificate logins against the
//! container Hosts (Seam 1), and the methods neno refuses to pretend it
//! supports.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` (`cargo xtask ci hosts`
//! sets it). Each test's name ends with the distro it runs on, so that
//! `cargo xtask ci hosts --distro NAME` picks it. Needs `ssh-keygen`,
//! `ssh-agent` and `ssh-add`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use neno_client_core::Secret;
use neno_client_core::ssh::{
    AgentSocket, AuthMethod, BoxFuture, HostKeyDecision, KeyboardInteractiveRequest,
    KnownHostsFiles, NewHostKey, PassphraseRequest, PasswordRequest, Passwords, Prompter,
    SshConnection, SshTarget, connect,
};
use neno_test_hosts::{Distro, Host, HostOptions, TEST_USER};

/// Starts a Host whose sshd runs with `sshd_options` (`-o Key=Value`
/// pairs), or returns `None` when container tests are off.
fn start(distro: Distro, sshd_options: &[&str]) -> Option<Host> {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return None;
    }
    let options = HostOptions {
        sshd_args: sshd_options.iter().map(|arg| arg.to_string()).collect(),
        ..HostOptions::default()
    };
    Some(Host::start_with(distro, &options).expect("start the Host"))
}

/// Every log record any test in this binary produces, at every level.
fn captured_logs() -> &'static Mutex<String> {
    struct Capture(Mutex<String>);
    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            let line = format!(
                "{} {}: {}\n",
                record.level(),
                record.target(),
                record.args()
            );
            self.0.lock().unwrap().push_str(&line);
        }
        fn flush(&self) {}
    }
    static CAPTURE: OnceLock<&'static Capture> = OnceLock::new();
    let capture = CAPTURE.get_or_init(|| {
        let capture: &'static Capture = Box::leak(Box::new(Capture(Mutex::new(String::new()))));
        log::set_logger(capture).expect("no other logger");
        log::set_max_level(log::LevelFilter::Trace);
        capture
    });
    &capture.0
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
    rounds: Mutex<Vec<Option<Vec<String>>>>,
    rounds_asked: Mutex<Vec<KeyboardInteractiveRequest>>,
    passphrase: Option<String>,
    passphrases_asked: Mutex<Vec<PassphraseRequest>>,
}

impl Answers {
    /// Answers password requests with `passwords`, in order, then declines.
    fn with_passwords(passwords: &[&str]) -> Arc<Answers> {
        Arc::new(Answers {
            passwords: Mutex::new(passwords.iter().map(|p| Some(p.to_string())).collect()),
            ..Answers::default()
        })
    }

    /// Answers keyboard-interactive rounds with `rounds`, in order (one
    /// answer per prompt), then declines.
    fn with_rounds(rounds: &[&[&str]]) -> Arc<Answers> {
        let rounds = rounds
            .iter()
            .map(|answers| Some(answers.iter().map(|a| a.to_string()).collect()))
            .collect();
        Arc::new(Answers {
            rounds: Mutex::new(rounds),
            ..Answers::default()
        })
    }

    fn passwords_asked(&self) -> Vec<PasswordRequest> {
        self.passwords_asked.lock().unwrap().clone()
    }

    fn rounds_asked(&self) -> Vec<KeyboardInteractiveRequest> {
        self.rounds_asked.lock().unwrap().clone()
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

    fn key_passphrase<'a>(
        &'a self,
        request: &'a PassphraseRequest,
    ) -> BoxFuture<'a, Option<Secret>> {
        self.passphrases_asked.lock().unwrap().push(request.clone());
        let answer = self.passphrase.clone().map(Secret::from);
        Box::pin(async move { answer })
    }

    fn password<'a>(&'a self, request: &'a PasswordRequest) -> BoxFuture<'a, Option<Secret>> {
        self.passwords_asked.lock().unwrap().push(request.clone());
        let answer = next(&self.passwords).map(Secret::from);
        Box::pin(async move { answer })
    }

    fn keyboard_interactive<'a>(
        &'a self,
        request: &'a KeyboardInteractiveRequest,
    ) -> BoxFuture<'a, Option<Vec<Secret>>> {
        self.rounds_asked.lock().unwrap().push(request.clone());
        let answers =
            next(&self.rounds).map(|answers| answers.into_iter().map(Secret::from).collect());
        Box::pin(async move { answers })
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
        // A store of its own: a later Host in this process may get the same
        // port, and must not see this one's password.
        target.passwords = Passwords::new();
        target
    }

    /// Runs `ssh-keygen` with `args` in the scratch directory.
    fn ssh_keygen(&self, args: &[&str]) {
        let output = Command::new("ssh-keygen")
            .arg("-q")
            .args(args)
            .current_dir(self.dir.path())
            .output()
            .expect("run ssh-keygen");
        assert!(output.status.success(), "ssh-keygen {args:?}: {output:?}");
    }

    /// Makes an unencrypted key pair `name` and `name.pub`.
    fn key(&self, name: &str, kind: &str) -> PathBuf {
        self.ssh_keygen(&["-t", kind, "-N", "", "-C", name, "-f", name]);
        self.path(name)
    }
}

/// An `ssh-agent` of our own, holding the given keys (and, as `ssh-add`
/// does, the certificates next to them).
struct Agent {
    child: Child,
    socket: PathBuf,
}

impl Agent {
    fn start(scratch: &Scratch, keys: &[&Path]) -> Agent {
        let socket = scratch.path("agent.sock");
        let child = Command::new("ssh-agent")
            .arg("-D")
            .arg("-a")
            .arg(&socket)
            .stdout(Stdio::null())
            .spawn()
            .expect("run ssh-agent");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !socket.exists() {
            assert!(Instant::now() < deadline, "ssh-agent did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        for key in keys {
            let status = Command::new("ssh-add")
                .arg("-q")
                .arg(key)
                .env("SSH_AUTH_SOCK", &socket)
                .stderr(Stdio::null())
                .status()
                .expect("run ssh-add");
            assert!(status.success(), "ssh-add {}", key.display());
        }
        Agent { child, socket }
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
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
fn password_logs_in_on_almalinux_8() {
    password_logs_in_and_is_remembered(Distro::AlmaLinux8);
}

#[test]
fn password_logs_in_on_almalinux_9() {
    password_logs_in_and_is_remembered(Distro::AlmaLinux9);
}

#[test]
fn password_logs_in_on_ubuntu_20_04() {
    password_logs_in_and_is_remembered(Distro::Ubuntu2004);
}

#[test]
fn password_logs_in_on_ubuntu_24_04() {
    password_logs_in_and_is_remembered(Distro::Ubuntu2404);
}

#[test]
fn password_logs_in_on_debian_11() {
    password_logs_in_and_is_remembered(Distro::Debian11);
}

#[test]
fn password_logs_in_on_centos_7() {
    password_logs_in_and_is_remembered(Distro::CentOS7);
}

/// Every file under `dir`, recursively.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(files_under(&path));
        } else {
            files.push(path);
        }
    }
    files
}

/// The command lines of every process this machine shows us.
fn local_command_lines() -> Vec<String> {
    let mut lines = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        if let Ok(bytes) = std::fs::read(entry.path().join("cmdline")) {
            lines.push(String::from_utf8_lossy(&bytes).replace('\0', " "));
        }
    }
    lines
}

/// The command lines of every process on `host`.
fn host_command_lines(host: &Host) -> String {
    let script = "for f in /proc/[0-9]*/cmdline; do tr '\\0' ' ' < \"$f\"; echo; done";
    let output = host
        .exec("root", &["sh", "-c", script])
        .expect("list processes");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A wrong password is asked again; the right one logs in, by password
/// and by keyboard-interactive, and neither shows up in the logs (at every
/// level), the files the Client writes, or any command line, here or on
/// the Host.
#[test]
fn a_password_never_leaks_on_almalinux_9() {
    let mut options = vec!["-o", "PasswordAuthentication=yes"];
    options.extend_from_slice(KEYBOARD_INTERACTIVE);
    let Some(host) = start(Distro::AlmaLinux9, &options) else {
        return;
    };
    let logs = captured_logs();
    let password = unique_password();
    let wrong = format!("wrong-{}", unique_password());
    set_password(&host, &password);
    let scratch = Scratch::new();
    let target = scratch.target(&host, vec![AuthMethod::Password]);

    runtime().block_on(async {
        let answers = Answers::with_passwords(&[&wrong, &password]);
        let connection = assert_logged_in(connect(&target, answers.clone()).await);
        let attempts: Vec<u32> = answers
            .passwords_asked()
            .iter()
            .map(|r| r.attempt)
            .collect();
        assert_eq!(attempts, [1, 2]);
        assert_eq!(run(&connection, "id -un").await, TEST_USER);

        // While connected.
        let remote = host_command_lines(&host);
        assert!(remote.contains("sshd"), "{remote}");
        for secret in [&password, &wrong] {
            assert!(!remote.contains(secret.as_str()), "on the Host: {remote}");
            for line in local_command_lines() {
                assert!(!line.contains(secret.as_str()), "local command line {line}");
            }
            assert!(!format!("{target:?}").contains(secret.as_str()));
        }
        connection.disconnect().await.expect("disconnect");

        let target = scratch.target(&host, vec![AuthMethod::KeyboardInteractive]);
        let answers = Answers::with_rounds(&[&[&password]]);
        let connection = assert_logged_in(connect(&target, answers.clone()).await);
        assert_eq!(answers.rounds_asked().len(), 1);
        assert!(!host_command_lines(&host).contains(password.as_str()));
        for line in local_command_lines() {
            assert!(
                !line.contains(password.as_str()),
                "local command line {line}"
            );
        }
        connection.disconnect().await.expect("disconnect");
    });

    let logs = logs.lock().unwrap();
    assert!(logs.contains("russh"), "the logs were captured");
    let files = files_under(scratch.dir.path());
    assert!(!files.is_empty());
    for secret in [&password, &wrong] {
        assert!(!logs.contains(secret.as_str()), "the logs hold a password");
        for file in &files {
            let bytes = std::fs::read(file).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains(secret.as_str()), "{}", file.display());
        }
    }
}

/// A remembered password that the Host no longer takes is forgotten, and
/// the user is asked for the new one, which is remembered instead.
#[test]
fn a_changed_password_is_asked_again_on_debian_11() {
    let Some(host) = start(Distro::Debian11, &["-o", "PasswordAuthentication=yes"]) else {
        return;
    };
    let old = unique_password();
    set_password(&host, &old);
    let scratch = Scratch::new();
    let mut target = scratch.target(&host, vec![AuthMethod::Password]);
    let port = host.ssh_addr().port();

    runtime().block_on(async {
        let answers = Answers::with_passwords(&[&old]);
        assert_logged_in(connect(&target, answers).await);
        assert!(target.passwords.contains(TEST_USER, "127.0.0.1", port));

        let new = format!("new-{}", unique_password());
        set_password(&host, &new);
        let answers = Answers::with_passwords(&[&new]);
        let connection = assert_logged_in(connect(&target, answers.clone()).await);
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        let attempts: Vec<u32> = answers
            .passwords_asked()
            .iter()
            .map(|r| r.attempt)
            .collect();
        assert_eq!(attempts, [2], "the remembered password was attempt 1");

        let again = Answers::with_passwords(&[]);
        assert_logged_in(connect(&target, again.clone()).await);
        assert!(again.passwords_asked().is_empty());

        target.passwords.forget(TEST_USER, "127.0.0.1", port);
        let declined = Answers::with_passwords(&[]);
        let error = connect(&target, declined.clone())
            .await
            .expect_err("no password, no login");
        assert_eq!(declined.passwords_asked().len(), 1);
        let message = error.to_string();
        assert!(
            message.contains("password: no answer was given"),
            "{message}"
        );

        // `NumberOfPasswordPrompts 1`: one wrong password, and no more
        // questions.
        target.password_attempts = 1;
        let once = Answers::with_passwords(&["wrong", &new]);
        let error = connect(&target, once.clone())
            .await
            .expect_err("only one password is asked");
        assert_eq!(once.passwords_asked().len(), 1);
        assert!(
            error.to_string().contains("password: refused by the Host"),
            "{error}"
        );
    });
}

/// sshd options that turn keyboard-interactive (PAM) logins on, on every
/// OpenSSH version the Hosts run (7.4 knows only the first name).
const KEYBOARD_INTERACTIVE: &[&str] = &[
    "-o",
    "ChallengeResponseAuthentication=yes",
    "-o",
    "KbdInteractiveAuthentication=yes",
];

/// The one-time code and the answer to the security question that
/// [`require_code_and_question`] sets up.
const CODE: &str = "246810";
const ANSWER: &str = "Lisbon";

/// Makes sshd's PAM stack ask three rounds: the account's password, then
/// a one-time code, then a security question. `pam_stress` asks a
/// question (`STRESS Password: `) and takes any answer; `pam_exec` then
/// checks it. Every image ships both modules.
fn require_code_and_question(host: &Host) {
    let script = format!(
        r#"set -e
cat > /usr/local/bin/neno-expect <<'END'
#!/bin/sh
answer=$(tr -d '\000')
[ "$answer" = "$1" ]
END
chmod 755 /usr/local/bin/neno-expect
{{
echo 'auth requisite pam_unix.so'
echo 'auth requisite pam_stress.so'
echo 'auth requisite pam_exec.so type=auth expose_authtok quiet /usr/local/bin/neno-expect {CODE}'
echo 'auth requisite pam_stress.so'
echo 'auth requisite pam_exec.so type=auth expose_authtok quiet /usr/local/bin/neno-expect {ANSWER}'
echo 'auth sufficient pam_permit.so'
cat /etc/pam.d/sshd
}} > /tmp/sshd.pam
mv /tmp/sshd.pam /etc/pam.d/sshd
"#
    );
    let output = host
        .exec("root", &["sh", "-c", &script])
        .expect("set up PAM");
    assert!(output.status.success(), "{output:?}");
}

/// Three rounds of prompts (password, one-time code, security question)
/// log in. Every round reaches the Prompter with its own text, hidden
/// input, and its round number.
fn keyboard_interactive_asks_every_round(distro: Distro) {
    let Some(host) = start(distro, KEYBOARD_INTERACTIVE) else {
        return;
    };
    let password = unique_password();
    set_password(&host, &password);
    require_code_and_question(&host);
    let scratch = Scratch::new();
    let target = scratch.target(&host, vec![AuthMethod::KeyboardInteractive]);

    runtime().block_on(async {
        let answers = Answers::with_rounds(&[&[&password], &[CODE], &[ANSWER]]);
        let connection = assert_logged_in(connect(&target, answers.clone()).await);
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        let asked = answers.rounds_asked();
        let rounds: Vec<u32> = asked.iter().map(|r| r.round).collect();
        assert_eq!(rounds, [1, 2, 3]);
        for request in &asked {
            assert_eq!(request.attempt, 1);
            assert_eq!(request.user, TEST_USER);
            assert_eq!(request.prompts.len(), 1);
            assert!(!request.prompts[0].echo, "{request:?}");
        }
        // Each round shows the Host's own prompt: pam_unix's, then
        // pam_stress's.
        assert!(asked[0].prompts[0].text.contains("Password"), "{asked:?}");
        assert!(asked[1].prompts[0].text.contains("STRESS"), "{asked:?}");
        assert!(asked[2].prompts[0].text.contains("STRESS"), "{asked:?}");
        connection.disconnect().await.expect("disconnect");

        // Reconnecting answers the password prompt from memory, but asks
        // for a fresh code. A wrong code fails the exchange, and the Host
        // starts over, every prompt asked again.
        let answers = Answers::with_rounds(&[&["000000"], &[&password], &[CODE], &[ANSWER]]);
        let connection = assert_logged_in(connect(&target, answers.clone()).await);
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        let asked: Vec<(u32, u32)> = answers
            .rounds_asked()
            .iter()
            .map(|r| (r.attempt, r.round))
            .collect();
        assert_eq!(asked, [(1, 2), (2, 1), (2, 2), (2, 3)]);
    });
}

#[test]
fn keyboard_interactive_asks_every_round_on_almalinux_8() {
    keyboard_interactive_asks_every_round(Distro::AlmaLinux8);
}

#[test]
fn keyboard_interactive_asks_every_round_on_almalinux_9() {
    keyboard_interactive_asks_every_round(Distro::AlmaLinux9);
}

#[test]
fn keyboard_interactive_asks_every_round_on_ubuntu_20_04() {
    keyboard_interactive_asks_every_round(Distro::Ubuntu2004);
}

#[test]
fn keyboard_interactive_asks_every_round_on_ubuntu_24_04() {
    keyboard_interactive_asks_every_round(Distro::Ubuntu2404);
}

#[test]
fn keyboard_interactive_asks_every_round_on_debian_11() {
    keyboard_interactive_asks_every_round(Distro::Debian11);
}

#[test]
fn keyboard_interactive_asks_every_round_on_centos_7() {
    keyboard_interactive_asks_every_round(Distro::CentOS7);
}

/// Where the Hosts in the certificate tests read the user CA's public key.
const USER_CA: &str = "/etc/ssh/neno_user_ca.pub";

/// Makes a user CA, and has `host` trust it for user certificates.
fn trust_user_ca(scratch: &Scratch, host: &Host) -> PathBuf {
    let ca = scratch.key("user_ca", "ed25519");
    host.copy_in(&ca.with_extension("pub"), USER_CA, "root")
        .expect("copy the CA key in");
    ca
}

/// Signs `key.pub` with `ca` for the test account, which writes
/// `key-cert.pub`.
fn certify(scratch: &Scratch, ca: &Path, key: &Path) -> PathBuf {
    let ca = ca.to_str().unwrap();
    let public = format!("{}.pub", key.display());
    scratch.ssh_keygen(&[
        "-s",
        ca,
        "-I",
        "neno-test",
        "-n",
        TEST_USER,
        "-V",
        "-5m:+1h",
        &public,
    ]);
    PathBuf::from(format!("{}-cert.pub", key.display()))
}

/// A key the Host doesn't authorize logs in with its OpenSSH certificate:
/// from `<key>-cert.pub` next to the key file, from a certificate file
/// named on its own, and from an ssh-agent holding the key and its
/// certificate.
fn certificates_log_in(distro: Distro) {
    let Some(host) = start(distro, &["-o", &format!("TrustedUserCAKeys={USER_CA}")]) else {
        return;
    };
    let scratch = Scratch::new();
    let ca = trust_user_ca(&scratch, &host);
    let key = scratch.key("id_ed25519", "ed25519");
    let certificate = certify(&scratch, &ca, &key);
    let elsewhere = scratch.path("certificates/mine.pub");
    std::fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
    std::fs::copy(&certificate, &elsewhere).unwrap();
    let agent_key = scratch.key("id_agent", "ed25519");
    let agent_certificate = certify(&scratch, &ca, &agent_key);
    let agent = Agent::start(&scratch, &[&agent_key]);
    std::fs::remove_file(&agent_key).unwrap();
    std::fs::remove_file(&agent_certificate).unwrap();

    runtime().block_on(async {
        let targets = [
            vec![AuthMethod::KeyFile(key.clone())],
            vec![AuthMethod::Certificate {
                certificate: elsewhere.clone(),
                key: key.clone(),
            }],
            vec![AuthMethod::Agent(AgentSocket::Path(agent.socket.clone()))],
        ];
        for auth in targets {
            let target = scratch.target(&host, auth.clone());
            let connection = connect(&target, Answers::with_passwords(&[]))
                .await
                .unwrap_or_else(|e| panic!("{auth:?}: {e}"));
            assert_eq!(run(&connection, "id -un").await, TEST_USER);
        }

        // Without the certificate, the same key is refused.
        std::fs::remove_file(&certificate).unwrap();
        let target = scratch.target(&host, vec![AuthMethod::KeyFile(key.clone())]);
        assert!(
            connect(&target, Answers::with_passwords(&[]))
                .await
                .is_err()
        );
    });
}

#[test]
fn certificates_log_in_on_almalinux_8() {
    certificates_log_in(Distro::AlmaLinux8);
}

#[test]
fn certificates_log_in_on_almalinux_9() {
    certificates_log_in(Distro::AlmaLinux9);
}

#[test]
fn certificates_log_in_on_ubuntu_20_04() {
    certificates_log_in(Distro::Ubuntu2004);
}

#[test]
fn certificates_log_in_on_ubuntu_24_04() {
    certificates_log_in(Distro::Ubuntu2404);
}

#[test]
fn certificates_log_in_on_debian_11() {
    certificates_log_in(Distro::Debian11);
}

#[test]
fn certificates_log_in_on_centos_7() {
    certificates_log_in(Distro::CentOS7);
}

/// A certificate from `CertificateFile` and its `IdentityFile` share one
/// private key: its passphrase is asked once, although the Host refuses
/// the certificate (it doesn't trust the CA) and takes the plain key.
#[test]
fn a_certified_key_s_passphrase_is_asked_once_on_almalinux_9() {
    let Some(host) = start(Distro::AlmaLinux9, &[]) else {
        return;
    };
    let scratch = Scratch::new();
    let ca = scratch.key("untrusted_ca", "ed25519");
    let key = authorized_key(&scratch, &host, "id_ed25519");
    let certificate = certify(&scratch, &ca, &key);
    let elsewhere = scratch.path("mine-cert.pub");
    std::fs::rename(&certificate, &elsewhere).unwrap();
    let passphrase = "neno-test-passphrase";
    scratch.ssh_keygen(&["-p", "-P", "", "-N", passphrase, "-f", "id_ed25519"]);

    let target = scratch.target(
        &host,
        vec![
            AuthMethod::Certificate {
                certificate: elsewhere,
                key: key.clone(),
            },
            AuthMethod::KeyFile(key),
        ],
    );
    let answers = Arc::new(Answers {
        passphrase: Some(passphrase.to_owned()),
        ..Answers::default()
    });
    runtime().block_on(async {
        let connection = assert_logged_in(connect(&target, answers.clone()).await);
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
    });
    assert_eq!(answers.passphrases_asked.lock().unwrap().len(), 1);
}

/// RSA certificates log in from a file and from the agent (signed with
/// rsa-sha2-*, or SHA-1 for OpenSSH before 7.8), and a certificate paired
/// with the wrong key says so.
fn rsa_certificates_log_in(distro: Distro, through_agent: bool) {
    let Some(host) = start(distro, &["-o", &format!("TrustedUserCAKeys={USER_CA}")]) else {
        return;
    };
    let scratch = Scratch::new();
    let ca = trust_user_ca(&scratch, &host);
    let key = scratch.key("id_rsa", "rsa");
    let certificate = certify(&scratch, &ca, &key);
    let other = scratch.key("id_other", "ed25519");
    let agent = Agent::start(&scratch, &[&key]);

    runtime().block_on(async {
        let mut methods = vec![AuthMethod::KeyFile(key.clone())];
        if through_agent {
            methods.push(AuthMethod::Agent(AgentSocket::Path(agent.socket.clone())));
        }
        for auth in methods {
            let target = scratch.target(&host, vec![auth.clone()]);
            let connection = connect(&target, Answers::with_passwords(&[]))
                .await
                .unwrap_or_else(|e| panic!("{auth:?}: {e}"));
            assert_eq!(run(&connection, "id -un").await, TEST_USER);
        }

        let mismatched = AuthMethod::Certificate {
            certificate: certificate.clone(),
            key: other.clone(),
        };
        let target = scratch.target(&host, vec![mismatched]);
        let error = connect(&target, Answers::with_passwords(&[]))
            .await
            .expect_err("the certificate is for another key");
        let message = error.to_string();
        assert!(
            message.contains("id_rsa-cert.pub certifies a different key than"),
            "{message}"
        );
    });
}

#[test]
fn rsa_certificates_log_in_on_almalinux_9() {
    rsa_certificates_log_in(Distro::AlmaLinux9, true);
}

/// OpenSSH 7.4 takes RSA certificates only with SHA-1 signatures. A key
/// file works; the agent is left out because an ssh-agent on a machine
/// whose crypto policy forbids SHA-1 signatures (RHEL 9's default) refuses
/// to make one, for `ssh` as much as for neno.
#[test]
fn rsa_certificates_log_in_on_centos_7() {
    rsa_certificates_log_in(Distro::CentOS7, false);
}

/// Authorizes a fresh Ed25519 key on `host` and returns its file.
fn authorized_key(scratch: &Scratch, host: &Host, name: &str) -> PathBuf {
    let key = scratch.key(name, "ed25519");
    let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    host.authorize_key(TEST_USER, public.trim())
        .expect("authorize the key");
    key
}

/// A Host that wants a key and then keyboard-interactive answers gets
/// both, even though the target lists keyboard-interactive first: it isn't
/// offered until the key has been accepted.
#[test]
fn a_login_that_needs_two_methods_gets_both_on_ubuntu_24_04() {
    let mut options = vec!["-o", "AuthenticationMethods=publickey,keyboard-interactive"];
    options.extend_from_slice(KEYBOARD_INTERACTIVE);
    let Some(host) = start(Distro::Ubuntu2404, &options) else {
        return;
    };
    let password = unique_password();
    set_password(&host, &password);
    let scratch = Scratch::new();
    let key = authorized_key(&scratch, &host, "id_ed25519");

    runtime().block_on(async {
        let target = scratch.target(
            &host,
            vec![
                AuthMethod::KeyboardInteractive,
                AuthMethod::KeyFile(key.clone()),
            ],
        );
        let answers = Answers::with_rounds(&[&[&password]]);
        let connection = assert_logged_in(connect(&target, answers.clone()).await);
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        assert_eq!(answers.rounds_asked().len(), 1);

        // The key alone isn't enough, and the error says so.
        let target = scratch.target(&host, vec![AuthMethod::KeyFile(key.clone())]);
        let error = connect(&target, Answers::with_passwords(&[]))
            .await
            .expect_err("half a login");
        let message = error.to_string();
        assert!(
            message.contains("accepted, but the Host also wants another method"),
            "{message}"
        );
    });
}

/// A Host that accepts only Kerberos/GSSAPI, on its own or after a key,
/// fails with an error that says neno doesn't support it, without asking
/// for a password it couldn't use.
fn kerberos_is_not_supported(distro: Distro, authentication_methods: &str) {
    let methods = format!("AuthenticationMethods={authentication_methods}");
    let options = ["-o", "GSSAPIAuthentication=yes", "-o", &methods];
    let Some(host) = start(distro, &options) else {
        return;
    };
    let scratch = Scratch::new();
    let key = authorized_key(&scratch, &host, "id_ed25519");
    let target = scratch.target(
        &host,
        vec![
            AuthMethod::Password,
            AuthMethod::KeyboardInteractive,
            AuthMethod::KeyFile(key),
        ],
    );

    runtime().block_on(async {
        let answers = Answers::with_passwords(&["unused"]);
        let error = connect(&target, answers.clone())
            .await
            .expect_err("Kerberos only");
        assert!(answers.passwords_asked().is_empty());
        assert!(answers.rounds_asked().is_empty());
        let message = error.to_string();
        assert!(
            message.contains(
                "accepts only Kerberos/GSSAPI (gssapi-with-mic), which neno does not support"
            ),
            "{message}"
        );
    });
}

#[test]
fn kerberos_alone_is_not_supported_on_almalinux_9() {
    kerberos_is_not_supported(Distro::AlmaLinux9, "gssapi-with-mic");
}

#[test]
fn kerberos_after_a_key_is_not_supported_on_debian_11() {
    kerberos_is_not_supported(Distro::Debian11, "publickey,gssapi-with-mic");
}

/// A hardware security key file can't sign without an ssh-agent: the
/// login says so, and goes on to the next method.
#[test]
fn a_security_key_file_is_not_supported_on_ubuntu_20_04() {
    let Some(host) = start(Distro::Ubuntu2004, &["-o", "PasswordAuthentication=yes"]) else {
        return;
    };
    let password = unique_password();
    set_password(&host, &password);
    let scratch = Scratch::new();
    let security_key = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/keys/sk-ed25519");
    host.authorize_key(
        TEST_USER,
        std::fs::read_to_string(security_key.with_extension("pub"))
            .unwrap()
            .trim(),
    )
    .expect("authorize the key");

    runtime().block_on(async {
        let target = scratch.target(&host, vec![AuthMethod::KeyFile(security_key.clone())]);
        let error = connect(&target, Answers::with_passwords(&[]))
            .await
            .expect_err("no agent");
        let message = error.to_string();
        assert!(
            message.contains("is a hardware security key (sk-ssh-ed25519@openssh.com), which is not supported without an ssh-agent"),
            "{message}"
        );

        let target = scratch.target(
            &host,
            vec![AuthMethod::KeyFile(security_key), AuthMethod::Password],
        );
        let answers = Answers::with_passwords(&[&password]);
        assert_logged_in(connect(&target, answers).await);
    });
}
