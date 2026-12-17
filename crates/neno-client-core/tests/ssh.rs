//! neno's SSH client against the container Hosts (Seam 1): key and
//! ssh-agent logins, and neno's own host-key checking (ADR 0008).
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` (`cargo xtask ci hosts`
//! sets it). Each test's name ends with the distro it runs on, so that
//! `cargo xtask ci hosts --distro NAME` picks it. Every Host publishes sshd
//! on a random port of 127.0.0.1, so every test here connects on a
//! non-standard port. Needs `ssh-keygen`, `ssh-agent` and `ssh-add`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neno_client_core::Secret;
use neno_client_core::ssh::{
    AgentSocket, AuthMethod, BoxFuture, HostKeyDecision, KnownHosts, KnownHostsFiles, NewHostKey,
    PassphraseRequest, Prompter, SshConnection, SshError, SshTarget, connect,
};
use neno_test_hosts::{Distro, Host, TEST_USER};

const PASSPHRASE: &str = "neno-test-passphrase";

/// Starts a Host, or returns `None` when container tests are off.
fn start(distro: Distro) -> Option<Host> {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return None;
    }
    Some(Host::start(distro).expect("start the Host"))
}

/// Answers the SSH layer's questions and records them.
#[derive(Default)]
struct Answers {
    refuse_host_keys: bool,
    passphrase: Option<&'static str>,
    host_keys_asked: Mutex<Vec<NewHostKey>>,
    passphrases_asked: Mutex<Vec<PassphraseRequest>>,
}

impl Answers {
    fn trusting() -> Arc<Answers> {
        Arc::new(Answers::default())
    }

    fn host_keys_asked(&self) -> Vec<NewHostKey> {
        self.host_keys_asked.lock().unwrap().clone()
    }
}

impl Prompter for Answers {
    fn confirm_new_host_key<'a>(&'a self, key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        self.host_keys_asked.lock().unwrap().push(key.clone());
        let decision = if self.refuse_host_keys {
            HostKeyDecision::Refuse
        } else {
            HostKeyDecision::Trust
        };
        Box::pin(async move { decision })
    }

    fn key_passphrase<'a>(
        &'a self,
        request: &'a PassphraseRequest,
    ) -> BoxFuture<'a, Option<Secret>> {
        self.passphrases_asked.lock().unwrap().push(request.clone());
        let passphrase = self.passphrase.map(Secret::from);
        Box::pin(async move { passphrase })
    }
}

/// A scratch directory with an OpenSSH known_hosts file (which neno must
/// never modify) and a place for neno's own file.
struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    fn new(openssh_known_hosts: &str) -> Scratch {
        let dir = tempfile::tempdir().expect("temporary directory");
        std::fs::write(dir.path().join("openssh_known_hosts"), openssh_known_hosts).unwrap();
        Scratch { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn files(&self) -> KnownHostsFiles {
        KnownHostsFiles {
            openssh: vec![self.path("openssh_known_hosts")],
            neno: self.path("neno/known_hosts"),
        }
    }

    fn openssh_known_hosts(&self) -> String {
        std::fs::read_to_string(self.path("openssh_known_hosts")).unwrap()
    }

    fn target(&self, host: &Host, auth: Vec<AuthMethod>) -> SshTarget {
        let mut target =
            SshTarget::new("127.0.0.1", host.ssh_addr().port(), TEST_USER, self.files());
        target.auth = auth;
        target
    }

    /// Makes a key with `ssh-keygen` and authorizes it on `host`.
    fn authorized_key(&self, host: &Host, name: &str, args: &[&str]) -> PathBuf {
        let path = self.path(name);
        let status = Command::new("ssh-keygen")
            .args(["-q", "-C", name])
            .args(args)
            .arg("-f")
            .arg(&path)
            .status()
            .expect("run ssh-keygen");
        assert!(status.success());
        authorize(host, &path.with_extension("pub"));
        path
    }
}

fn authorize(host: &Host, public_key: &Path) {
    let line = std::fs::read_to_string(public_key).expect("public key");
    host.authorize_key(TEST_USER, line.trim())
        .expect("authorize the key");
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/keys")
        .join(name)
}

/// The Host's own public host key of `kind` (`ed25519`, `ecdsa`, `rsa`).
fn host_key(host: &Host, kind: &str) -> String {
    let output = host
        .exec(
            "root",
            &["cat", &format!("/etc/ssh/ssh_host_{kind}_key.pub")],
        )
        .expect("read the host key");
    assert!(output.status.success(), "{output:?}");
    let line = String::from_utf8(output.stdout).unwrap();
    let mut fields = line.split_whitespace();
    format!("{} {}", fields.next().unwrap(), fields.next().unwrap())
}

/// The fingerprint OpenSSH itself shows for the Host's key of `kind`.
fn host_key_fingerprint(host: &Host, kind: &str) -> String {
    let path = format!("/etc/ssh/ssh_host_{kind}_key.pub");
    let output = host
        .exec("root", &["ssh-keygen", "-l", "-E", "sha256", "-f", &path])
        .expect("run ssh-keygen -l");
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    text.split_whitespace().nth(1).unwrap().to_owned()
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

/// An `ssh-agent` of our own, holding the given keys.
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

/// On every distribution: the first login with a key asks about the new
/// host key and records it in neno's own file only; the next login asks
/// nothing; an agent's RSA key logs in too, and the agent is not forwarded.
fn logs_in_with_a_key_and_the_agent(distro: Distro) {
    let Some(host) = start(distro) else { return };
    assert_ne!(host.ssh_addr().port(), 22);
    let unrelated = format!("other.example {}\n", host_key(&host, "ed25519"));
    let scratch = Scratch::new(&unrelated);
    let key = scratch.authorized_key(&host, "id_ed25519", &["-t", "ed25519", "-N", ""]);
    let rsa = scratch.authorized_key(&host, "id_rsa", &["-t", "rsa", "-b", "2048", "-N", ""]);
    let agent = Agent::start(&scratch, &[&rsa]);

    runtime().block_on(async {
        let answers = Answers::trusting();
        let target = scratch.target(&host, vec![AuthMethod::KeyFile(key.clone())]);
        let connection = connect(&target, answers.clone()).await.expect("connect");
        assert_eq!(run(&connection, "id -un").await, TEST_USER);

        let asked = answers.host_keys_asked();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].port, host.ssh_addr().port());
        assert_eq!(asked[0].algorithm(), "ssh-ed25519");
        assert_eq!(
            asked[0].fingerprint(),
            host_key_fingerprint(&host, "ed25519")
        );
        let neno = std::fs::read_to_string(scratch.files().neno).expect("neno's known_hosts");
        assert_eq!(
            neno,
            format!(
                "[127.0.0.1]:{} {}\n",
                host.ssh_addr().port(),
                host_key(&host, "ed25519")
            )
        );
        assert_eq!(scratch.openssh_known_hosts(), unrelated);

        let again = Answers::trusting();
        let connection = connect(&target, again.clone()).await.expect("reconnect");
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        assert!(again.host_keys_asked().is_empty());

        let agent_target = scratch.target(
            &host,
            vec![AuthMethod::Agent(AgentSocket::Path(agent.socket.clone()))],
        );
        let connection = connect(&agent_target, again.clone())
            .await
            .expect("connect with the agent");
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        assert_eq!(
            run(&connection, "echo \"forwarded=${SSH_AUTH_SOCK:-no}\"").await,
            "forwarded=no"
        );
        connection.disconnect().await.expect("disconnect");
    });
}

#[test]
fn logs_in_on_almalinux_8() {
    logs_in_with_a_key_and_the_agent(Distro::AlmaLinux8);
}

#[test]
fn logs_in_on_almalinux_9() {
    logs_in_with_a_key_and_the_agent(Distro::AlmaLinux9);
}

#[test]
fn logs_in_on_ubuntu_20_04() {
    logs_in_with_a_key_and_the_agent(Distro::Ubuntu2004);
}

#[test]
fn logs_in_on_ubuntu_24_04() {
    logs_in_with_a_key_and_the_agent(Distro::Ubuntu2404);
}

#[test]
fn logs_in_on_debian_11() {
    logs_in_with_a_key_and_the_agent(Distro::Debian11);
}

#[test]
fn logs_in_on_centos_7() {
    logs_in_with_a_key_and_the_agent(Distro::CentOS7);
}

#[test]
fn every_key_format_logs_in_on_almalinux_9() {
    let Some(host) = start(Distro::AlmaLinux9) else {
        return;
    };
    let scratch = Scratch::new("");
    let mut keys = vec![
        scratch.authorized_key(
            &host,
            "openssh-ed25519",
            &["-t", "ed25519", "-N", PASSPHRASE],
        ),
        scratch.authorized_key(&host, "openssh-rsa", &["-t", "rsa", "-b", "2048", "-N", ""]),
        scratch.authorized_key(
            &host,
            "pkcs8-rsa",
            &["-t", "rsa", "-b", "2048", "-m", "PKCS8", "-N", PASSPHRASE],
        ),
        scratch.authorized_key(
            &host,
            "pkcs8-ecdsa",
            &["-t", "ecdsa", "-m", "PKCS8", "-N", ""],
        ),
        scratch.authorized_key(
            &host,
            "pem-rsa",
            &["-t", "rsa", "-b", "2048", "-m", "PEM", "-N", PASSPHRASE],
        ),
    ];
    for name in ["ppk3-ed25519", "ppk3-ecdsa-encrypted", "ppk2-rsa-encrypted"] {
        authorize(&host, &fixture(&format!("{name}.pub")));
        keys.push(fixture(&format!("{name}.ppk")));
    }

    runtime().block_on(async {
        for key in keys {
            let answers = Arc::new(Answers {
                passphrase: Some(PASSPHRASE),
                ..Answers::default()
            });
            let target = scratch.target(&host, vec![AuthMethod::KeyFile(key.clone())]);
            let connection = connect(&target, answers.clone())
                .await
                .unwrap_or_else(|e| panic!("{}: {e}", key.display()));
            assert_eq!(
                run(&connection, "id -un").await,
                TEST_USER,
                "{}",
                key.display()
            );
        }
    });
}

/// Runs in a child process that has `SSH_AUTH_SOCK` set (see
/// `agent_keys_work_through_ssh_auth_sock_on_ubuntu_24_04`). Does nothing on its own.
#[test]
#[ignore = "run by agent_keys_work_through_ssh_auth_sock_on_ubuntu_24_04"]
fn agent_child() {
    let (Ok(port), Ok(dir)) = (
        std::env::var("NENO_TEST_AGENT_PORT"),
        std::env::var("NENO_TEST_AGENT_DIR"),
    ) else {
        return;
    };
    let dir = PathBuf::from(dir);
    let files = KnownHostsFiles {
        openssh: vec![dir.join("openssh_known_hosts")],
        neno: dir.join("neno/known_hosts"),
    };
    let mut target = SshTarget::new("127.0.0.1", port.parse().unwrap(), TEST_USER, files);
    target.auth = vec![AuthMethod::Agent(AgentSocket::Env)];
    runtime().block_on(async {
        let connection = connect(&target, Answers::trusting())
            .await
            .expect("connect");
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        assert_eq!(
            run(&connection, "echo \"forwarded=${SSH_AUTH_SOCK:-no}\"").await,
            "forwarded=no"
        );
    });
}

#[test]
fn agent_keys_work_through_ssh_auth_sock_on_ubuntu_24_04() {
    let Some(host) = start(Distro::Ubuntu2404) else {
        return;
    };
    let scratch = Scratch::new("");
    let key = scratch.authorized_key(&host, "id_ed25519", &["-t", "ed25519", "-N", ""]);
    let agent = Agent::start(&scratch, &[&key]);
    std::fs::remove_file(&key).unwrap();

    let output = Command::new(std::env::current_exe().unwrap())
        .args(["agent_child", "--exact", "--ignored", "--nocapture"])
        .env("SSH_AUTH_SOCK", &agent.socket)
        .env("NENO_TEST_AGENT_PORT", host.ssh_addr().port().to_string())
        .env("NENO_TEST_AGENT_DIR", scratch.dir.path())
        .output()
        .expect("run the child test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_changed_host_key_blocks_the_connection_until_trusted_on_almalinux_9() {
    let Some(host) = start(Distro::AlmaLinux9) else {
        return;
    };
    let port = host.ssh_addr().port();
    // Another Host's key, recorded for this one: what OpenSSH's file
    // would hold after the Host was reinstalled (or impersonated).
    let outdated =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINB637VsaNf5ZEG70x/wMKUxaSrW/0WYMthwrbtb4KVL";
    let openssh = format!("[127.0.0.1]:{port} {outdated}\n");
    let scratch = Scratch::new(&openssh);
    let key = scratch.authorized_key(&host, "id_ed25519", &["-t", "ed25519", "-N", ""]);
    let target = scratch.target(&host, vec![AuthMethod::KeyFile(key)]);

    runtime().block_on(async {
        let answers = Answers::trusting();
        let error = connect(&target, answers.clone())
            .await
            .expect_err("refused");
        let SshError::HostKeyChanged(changed) = &error else {
            panic!("expected a changed host key, got {error:?}");
        };
        assert!(
            answers.host_keys_asked().is_empty(),
            "a changed key is never just asked about"
        );
        assert_eq!(
            changed.fingerprint(),
            host_key_fingerprint(&host, "ed25519")
        );
        let message = error.to_string();
        assert!(
            message.contains(&format!("ssh-keygen -R '[127.0.0.1]:{port}'")),
            "{message}"
        );

        // Still refused on the next try: nothing was trusted implicitly.
        assert!(matches!(
            connect(&target, answers.clone()).await,
            Err(SshError::HostKeyChanged(_))
        ));

        KnownHosts::new(scratch.files())
            .trust(&changed.host, changed.port, &changed.key)
            .expect("trust the new key");
        let connection = connect(&target, answers.clone()).await.expect("connect");
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        assert!(answers.host_keys_asked().is_empty());
    });
    assert_eq!(scratch.openssh_known_hosts(), openssh);
}

#[test]
fn a_revoked_host_key_is_refused_on_almalinux_9() {
    let Some(host) = start(Distro::AlmaLinux9) else {
        return;
    };
    let port = host.ssh_addr().port();
    let host_key = host_key(&host, "ed25519");
    let scratch = Scratch::new(&format!(
        "[127.0.0.1]:{port} {host_key}\n@revoked * {host_key}\n"
    ));
    let key = scratch.authorized_key(&host, "id_ed25519", &["-t", "ed25519", "-N", ""]);
    let target = scratch.target(&host, vec![AuthMethod::KeyFile(key)]);

    runtime().block_on(async {
        let answers = Answers::trusting();
        let result = connect(&target, answers.clone()).await;
        assert!(
            matches!(result, Err(SshError::HostKeyRevoked(_))),
            "{:?}",
            result.err()
        );
        assert!(answers.host_keys_asked().is_empty());
    });
}

#[test]
fn wildcard_tab_separated_known_hosts_entries_need_no_question_on_almalinux_9() {
    let Some(host) = start(Distro::AlmaLinux9) else {
        return;
    };
    let host_key = host_key(&host, "ed25519").replace(' ', "\t");
    let scratch = Scratch::new(&format!("[127.0.0.?]:*,!other\t{host_key}\n"));
    let key = scratch.authorized_key(&host, "id_ed25519", &["-t", "ed25519", "-N", ""]);
    let target = scratch.target(&host, vec![AuthMethod::KeyFile(key)]);

    runtime().block_on(async {
        let answers = Answers::trusting();
        let connection = connect(&target, answers.clone()).await.expect("connect");
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        assert!(answers.host_keys_asked().is_empty());
    });
    assert!(!scratch.files().neno.exists());
}

#[test]
fn the_known_key_type_is_asked_for_first_on_almalinux_9() {
    let Some(host) = start(Distro::AlmaLinux9) else {
        return;
    };
    let port = host.ssh_addr().port();
    // The Host has Ed25519, ECDSA and RSA keys; only its ECDSA key is known.
    let scratch = Scratch::new(&format!(
        "[127.0.0.1]:{port} {}\n",
        host_key(&host, "ecdsa")
    ));
    let key = scratch.authorized_key(&host, "id_ed25519", &["-t", "ed25519", "-N", ""]);
    let target = scratch.target(&host, vec![AuthMethod::KeyFile(key)]);

    runtime().block_on(async {
        let answers = Answers::trusting();
        let connection = connect(&target, answers.clone()).await.expect("connect");
        assert_eq!(run(&connection, "id -un").await, TEST_USER);
        assert!(answers.host_keys_asked().is_empty());
    });
}

#[test]
fn refusing_a_new_host_key_refuses_the_connection_on_debian_11() {
    let Some(host) = start(Distro::Debian11) else {
        return;
    };
    let scratch = Scratch::new("");
    let key = scratch.authorized_key(&host, "id_ed25519", &["-t", "ed25519", "-N", ""]);
    let target = scratch.target(&host, vec![AuthMethod::KeyFile(key)]);

    runtime().block_on(async {
        let answers = Arc::new(Answers {
            refuse_host_keys: true,
            ..Answers::default()
        });
        let result = connect(&target, answers.clone()).await;
        assert!(
            matches!(result, Err(SshError::HostKeyNotTrusted(_))),
            "{:?}",
            result.err()
        );
        assert_eq!(answers.host_keys_asked().len(), 1);
    });
    assert!(!scratch.files().neno.exists());
}

#[test]
fn a_failed_login_says_what_was_tried_on_ubuntu_20_04() {
    let Some(host) = start(Distro::Ubuntu2004) else {
        return;
    };
    let scratch = Scratch::new("");
    // A key the Host doesn't accept, an encrypted key whose passphrase the
    // user doesn't give, and an agent socket that doesn't exist.
    let stranger = scratch.path("id_stranger");
    assert!(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&stranger)
            .status()
            .unwrap()
            .success()
    );
    let locked = scratch.authorized_key(&host, "id_locked", &["-t", "ed25519", "-N", PASSPHRASE]);
    let target = scratch.target(
        &host,
        vec![
            AuthMethod::KeyFile(stranger),
            AuthMethod::KeyFile(locked),
            AuthMethod::Agent(AgentSocket::Path(scratch.path("no-agent.sock"))),
        ],
    );

    runtime().block_on(async {
        let error = connect(&target, Answers::trusting()).await.expect_err("refused");
        assert!(
            matches!(&error, SshError::AuthenticationFailed { attempts, .. } if attempts.len() == 3),
            "{error:?}"
        );
        let message = error.to_string();
        for part in ["id_stranger", "id_locked", "no-agent.sock"] {
            assert!(message.contains(part), "{message}");
        }
    });
}

/// Needs no container.
#[test]
fn a_host_that_never_answers_times_out() {
    // A listener that accepts connections but never sends an SSH banner.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let scratch = Scratch::new("");
    let mut target = SshTarget::new("127.0.0.1", port, TEST_USER, scratch.files());
    target.connect_timeout = Duration::from_millis(500);

    runtime().block_on(async {
        let started = Instant::now();
        let result = connect(&target, Answers::trusting()).await;
        assert!(
            matches!(result, Err(SshError::Timeout { .. })),
            "{:?}",
            result.err()
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    });
    drop(listener);
}
