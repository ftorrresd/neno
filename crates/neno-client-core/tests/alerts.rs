//! Alerts while detached on each container Host, through the client
//! core's Session API over SSH (Seam 1): a program in a detached Session
//! rings the bell and sends OSC 9; the Session list shows the remembered
//! Alerts; attaching delivers them, and the Host forgets them.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` and needs
//! `NENO_SERVER_BIN` (`cargo xtask ci hosts` sets both). Each test's name
//! ends with the distro it runs on (see AGENTS.md). Needs `ssh-keygen`.

use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neno_client_core::bridge::{
    Alert, AttachOptions, BridgeOptions, ClientIdentity, ConnectOptions, Connected, NewSession,
    SessionEvent, connect,
};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::ssh::{
    BoxFuture, HostKeyDecision, LocalAccount, NewHostKey, Prompter, SshConfig,
};
use neno_proto::{AlertBell, AlertNotification};
use neno_test_hosts::{Distro, Host, TEST_USER};

const TIMEOUT: Duration = Duration::from_secs(30);

/// Trusts every host key; asks nothing else.
struct Trusting;

impl Prompter for Trusting {
    fn confirm_new_host_key<'a>(&'a self, _key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        Box::pin(async { HostKeyDecision::Trust })
    }
}

/// A started Host, and a home directory whose `~/.ssh/config` names it
/// `lab` with a key it accepts.
struct Fixture {
    // Keeps the container running.
    _host: Host,
    home: tempfile::TempDir,
}

impl Fixture {
    fn start(distro: Distro) -> Option<Fixture> {
        if !neno_test_hosts::enabled() {
            eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
            return None;
        }
        let host = Host::start(distro).expect("start the Host");
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let key = ssh.join("id_lab");
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .expect("run ssh-keygen");
        assert!(status.success());
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        host.authorize_key(TEST_USER, public.trim())
            .expect("authorize the key");
        std::fs::write(
            ssh.join("config"),
            format!(
                "Host lab\n    HostName 127.0.0.1\n    Port {}\n    User {TEST_USER}\n\
                 \x20   IdentityFile ~/.ssh/id_lab\n    IdentitiesOnly yes\n    IdentityAgent none\n",
                host.ssh_addr().port()
            ),
        )
        .unwrap();
        Some(Fixture { _host: host, home })
    }

    async fn connect(&self) -> Connected {
        let options = ConnectOptions {
            ssh_config: SshConfig {
                path: self.home.path().join(".ssh/config"),
                local: LocalAccount {
                    user: "alice".to_owned(),
                    home: self.home.path().to_owned(),
                    uid: 1000,
                    host_name: "desk.example.org".to_owned(),
                },
                neno_known_hosts: self.home.path().join("neno/known_hosts"),
            },
            release: release_under_test(),
            install: InstallOptions::default(),
            bridge: BridgeOptions {
                client: ClientIdentity::new("desk"),
                request_timeout: TIMEOUT,
                ..BridgeOptions::default()
            },
        };
        connect(&ConfigHost::alias("lab"), Arc::new(Trusting), &options)
            .await
            .expect("connect")
    }
}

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

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn options() -> AttachOptions {
    AttachOptions {
        cols: 100,
        rows: 30,
        ..AttachOptions::default()
    }
}

fn alerts_while_detached(distro: Distro) {
    let Some(fixture) = Fixture::start(distro) else {
        return;
    };
    runtime().block_on(async {
        let Connected { bridge, .. } = fixture.connect().await;
        let id = bridge
            .create_session(&NewSession::default())
            .await
            .expect("create a Session")
            .session_id;
        let mut session = bridge.attach(&id, options()).await.expect("attach");
        session
            .input(
                b"sleep 2; printf 'ding\\007\\n'; printf '\\033]9;Build finished\\033\\\\'\n"
                    .to_vec(),
            )
            .unwrap();
        session.detach(TIMEOUT).await.expect("detach");
        drop(session);

        // The Alerts are remembered while nothing is attached.
        let deadline = Instant::now() + TIMEOUT;
        let remembered = loop {
            let listed = bridge.list_sessions().await.unwrap();
            let alerts = listed
                .iter()
                .find(|s| s.session_id == id)
                .map(|s| s.alerts.clone())
                .unwrap_or_default();
            if alerts.len() >= 2 {
                break alerts;
            }
            assert!(
                Instant::now() < deadline,
                "Alerts never remembered: {alerts:?}"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        assert_eq!(
            remembered,
            [
                Alert {
                    title: "Bell".to_owned(),
                    body: "A program rang the bell.".to_owned(),
                    bell: Some(AlertBell {}),
                    ..Alert::default()
                },
                Alert {
                    title: "Notification".to_owned(),
                    body: "Build finished".to_owned(),
                    notification: Some(AlertNotification {
                        title: String::new(),
                        body: "Build finished".to_owned(),
                    }),
                    ..Alert::default()
                },
            ]
        );

        // Attaching delivers them, and clears them on the Host.
        let mut again = bridge.attach(&id, options()).await.expect("attach again");
        let mut delivered = Vec::new();
        let _ = tokio::time::timeout(TIMEOUT, async {
            while let Some(event) = again.next_event().await {
                if let SessionEvent::Alert(alert) = event {
                    delivered.push(alert);
                    if delivered.len() == 2 {
                        return;
                    }
                }
            }
        })
        .await;
        assert_eq!(delivered, remembered);
        let listed = bridge.list_sessions().await.unwrap();
        let session = listed.iter().find(|s| s.session_id == id).unwrap();
        assert!(session.alerts.is_empty(), "{session:?}");
        again.detach(TIMEOUT).await.expect("detach");
        bridge.terminate_session(&id).await.ok();
        bridge.close().await;
    });
}

#[test]
fn alerts_while_detached_on_almalinux_8() {
    alerts_while_detached(Distro::AlmaLinux8);
}

#[test]
fn alerts_while_detached_on_almalinux_9() {
    alerts_while_detached(Distro::AlmaLinux9);
}

#[test]
fn alerts_while_detached_on_ubuntu_20_04() {
    alerts_while_detached(Distro::Ubuntu2004);
}

#[test]
fn alerts_while_detached_on_ubuntu_24_04() {
    alerts_while_detached(Distro::Ubuntu2404);
}

#[test]
fn alerts_while_detached_on_debian_11() {
    alerts_while_detached(Distro::Debian11);
}

#[test]
fn alerts_while_detached_on_centos_7() {
    alerts_while_detached(Distro::CentOS7);
}
