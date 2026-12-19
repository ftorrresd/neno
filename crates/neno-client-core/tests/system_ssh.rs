//! Hosts reached through the user's own `ssh` (ADR 0018), on the container
//! Hosts (Seam 1): one real `ssh` run per Host, whose remote command is
//! `neno-server mux --stdio`, carrying the Connection's control channel
//! and every attached Session's channel.
//!
//! The Client's Release is installed on the Host beforehand (installing
//! inside the one login comes later). The test machine's `ssh` runs in a
//! sandbox: OpenSSH reads `~/.ssh` from the password database, not from
//! `$HOME`, so the `ssh` the Connection runs is a wrapper that adds `-F`
//! with the test's own ssh_config (keys, `known_hosts`, no agent, no
//! `ControlMaster`). neno itself adds no such option.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` and needs
//! `NENO_SERVER_BIN` (`cargo xtask ci hosts` sets both). Each test's name
//! ends with the distro it runs on (see AGENTS.md). Needs `ssh` and
//! `ssh-keygen`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use neno_client_core::bridge::{
    AttachOptions, AttachedSession, BridgeOptions, ClientIdentity, NewSession,
};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::connection::{Connection, ConnectionOptions, ReconnectPolicy};
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::releases::{ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER};
use neno_client_core::ssh::{LocalAccount, Passwords, Prompter, SshConfig};
use neno_client_core::system_ssh::SystemSsh;
use neno_test_hosts::{Distro, Host, TEST_USER};

const TIMEOUT: Duration = Duration::from_secs(60);

/// Asks nothing: the key logs in.
struct NoQuestions;

impl Prompter for NoQuestions {}

/// A sandboxed home for the test machine's `ssh`: a key, an ssh_config
/// that Hosts are added to, and the wrapper that makes `ssh` read it.
struct Client {
    home: tempfile::TempDir,
    public_key: String,
}

impl Client {
    fn new() -> Client {
        let home = tempfile::tempdir().unwrap();
        let key = home.path().join("id_lab");
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .expect("run ssh-keygen");
        assert!(status.success());
        let public_key = std::fs::read_to_string(key.with_extension("pub"))
            .unwrap()
            .trim()
            .to_owned();
        let client = Client { home, public_key };
        let real_ssh = find_on_path("ssh").expect("ssh on PATH");
        std::fs::create_dir(client.path("bin")).unwrap();
        write_executable(
            &client.ssh(),
            &format!(
                "#!/bin/sh\nexec '{}' -F '{}' \"$@\"\n",
                real_ssh.display(),
                client.config().display()
            ),
        );
        client
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    /// The `ssh` the Connection runs.
    fn ssh(&self) -> PathBuf {
        self.path("bin/ssh")
    }

    fn config(&self) -> PathBuf {
        self.path("ssh_config")
    }

    /// Writes the ssh_config: `hosts`, then settings for every Host.
    fn write_config(&self, hosts: &str) {
        let config = format!(
            "{hosts}\
             Host *\n\
             \x20   User {TEST_USER}\n\
             \x20   IdentityFile {key}\n\
             \x20   IdentitiesOnly yes\n\
             \x20   IdentityAgent none\n\
             \x20   UserKnownHostsFile {known_hosts}\n\
             \x20   GlobalKnownHostsFile /dev/null\n\
             \x20   StrictHostKeyChecking accept-new\n\
             \x20   ControlMaster no\n\
             \x20   ControlPath none\n\
             \x20   BatchMode yes\n\
             \x20   ConnectTimeout 10\n",
            key = self.path("id_lab").display(),
            known_hosts = self.path("known_hosts").display(),
        );
        std::fs::write(self.config(), config).unwrap();
    }

    fn options(&self) -> ConnectionOptions {
        let home = self.home.path().to_owned();
        ConnectionOptions {
            ssh_config: SshConfig {
                path: home.join("unused-ssh-config"),
                local: LocalAccount {
                    user: "alice".to_owned(),
                    home: home.clone(),
                    uid: 1000,
                    host_name: "desk.example.org".to_owned(),
                },
                neno_known_hosts: home.join("neno-known-hosts"),
            },
            releases: HostSessionsOptions {
                client: ClientRelease::new(release_under_test(), OLDEST_SUPPORTED_SERVER)
                    .expect("a Client Release"),
                install: InstallOptions::default(),
                bridge: BridgeOptions {
                    client: ClientIdentity::new("desk"),
                    request_timeout: TIMEOUT,
                    ..BridgeOptions::default()
                },
                answers: None,
            },
            reconnect: ReconnectPolicy::default(),
            passwords: Passwords::new(),
            system_ssh: Some(SystemSsh {
                program: self.ssh().into(),
                ..SystemSsh::default()
            }),
        }
    }

    fn open(&self, host: &str) -> Connection {
        Connection::open(
            ConfigHost::alias(host),
            Arc::new(NoQuestions),
            self.options(),
        )
    }
}

/// Starts a Host that takes `client`'s key, or `None` when container tests
/// are off.
fn start_host(distro: Distro, client: &Client) -> Host {
    let host = Host::start(distro).expect("start the Host");
    host.authorize_key(TEST_USER, &client.public_key)
        .expect("authorize the key");
    host
}

/// Installs the Release under test in the test account's install
/// directory, as an earlier connection would have.
fn install_release(host: &Host) {
    let release = release_under_test();
    let dir = format!(
        "/home/{TEST_USER}/.local/share/neno/releases/{}",
        release.release_id()
    );
    let output = host.exec(TEST_USER, &["mkdir", "-p", &dir]).expect("mkdir");
    assert!(output.status.success(), "{output:?}");
    host.copy_in(
        &neno_test_hosts::server_bin(),
        &format!("{dir}/neno-server"),
        TEST_USER,
    )
    .expect("copy the Release in");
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

fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

/// Writes an executable through a child process, so no descriptor open
/// for writing it leaks into a process another test thread forks.
fn write_executable(path: &Path, contents: &str) {
    use std::io::Write;
    let mut child = Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("run sh");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(contents.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn screen(session: &AttachedSession) -> String {
    session
        .terminal()
        .map(|terminal| terminal.text_with_scrollback().unwrap())
        .unwrap_or_default()
}

async fn wait_for_text(session: &mut AttachedSession, text: &str) {
    let found = tokio::time::timeout(TIMEOUT, async {
        while !screen(session).contains(text) {
            if session.next_event().await.is_none() {
                return;
            }
        }
    })
    .await;
    assert!(
        found.is_ok() && screen(session).contains(text),
        "{text:?} never showed up; the screen:\n{}",
        screen(session)
    );
}

/// Lists, creates and attaches a Session through `connection`, typing into
/// it, then terminates it.
async fn use_sessions(connection: &Connection, logs: impl Fn() -> String) {
    if let Err(state) = tokio::time::timeout(TIMEOUT, connection.connected())
        .await
        .expect("connected in time")
    {
        panic!("not connected: {state}\nsshd:\n{}", logs());
    }
    assert!(connection.list_sessions().await.unwrap().is_empty());
    let created = connection
        .create_session(&NewSession::default())
        .await
        .expect("create a Session");
    let listed = connection.list_sessions().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].session_id, created.session_id);
    let mut session = connection
        .attach(&created.session_id, AttachOptions::default())
        .await
        .expect("attach");
    session
        .input(b"echo \"$(hostname) says $((6*7))\"\n".to_vec())
        .unwrap();
    wait_for_text(&mut session, "says 42").await;
    connection
        .terminate_session(&created.session_id)
        .await
        .expect("terminate");
    connection.disconnect().await;
}

fn key_login_through_the_mux(distro: Distro) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let client = Client::new();
    let host = start_host(distro, &client);
    install_release(&host);
    client.write_config(&format!(
        "Host lab\n    HostName 127.0.0.1\n    Port {}\n",
        host.ssh_addr().port()
    ));
    runtime().block_on(async {
        let connection = client.open("lab");
        use_sessions(&connection, || host.logs().unwrap_or_default()).await;
    });
}

fn through_a_proxycommand_gateway(distro: Distro) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let client = Client::new();
    let gate = start_host(distro, &client);
    let host = start_host(distro, &client);
    install_release(&host);
    // Like `ProxyCommand ssh gate nc %h 22`, with the gateway's sshd
    // forwarding instead of nc. The Host's address is on the Hosts'
    // internal network, which only the gateway reaches.
    client.write_config(&format!(
        "Host gate\n    HostName 127.0.0.1\n    Port {gate_port}\n\
         Host behind\n    HostName {ip}\n    Port 22\n    ProxyCommand {ssh} -W %h:%p gate\n",
        gate_port = gate.ssh_addr().port(),
        ip = host.network_ip().expect("the Host's address"),
        ssh = client.ssh().display(),
    ));
    runtime().block_on(async {
        let connection = client.open("behind");
        use_sessions(&connection, || {
            format!(
                "gateway:\n{}\nHost:\n{}",
                gate.logs().unwrap_or_default(),
                host.logs().unwrap_or_default()
            )
        })
        .await;
    });
    // The Host saw the login come from the gateway.
    let gate_ip = gate.network_ip().expect("the gateway's address");
    let logs = host.logs().unwrap_or_default();
    assert!(
        logs.contains(&format!(
            "Accepted publickey for {TEST_USER} from {gate_ip} "
        )),
        "{logs}"
    );
}

#[test]
fn a_key_login_lists_creates_and_attaches_sessions_through_the_mux_on_almalinux_9() {
    key_login_through_the_mux(Distro::AlmaLinux9);
}

#[test]
fn a_host_behind_a_proxycommand_gateway_is_reached_on_almalinux_9() {
    through_a_proxycommand_gateway(Distro::AlmaLinux9);
}
