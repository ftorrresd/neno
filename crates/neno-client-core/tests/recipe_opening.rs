//! Opening a Recipe (ADR 0017) through the client core on each container
//! Host, over SSH (Seam 1): two Clients opening it at once create one
//! Session per Tab, with its name, starting directory, commands and Recipe
//! link; opening it again, after a Tab's Session was renamed, reuses every
//! Session and runs nothing in them.
//!
//! The Tabs' commands append to `~/log` on the Host, so the log says what
//! ran, and how often.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` and needs
//! `NENO_SERVER_BIN` (`cargo xtask ci hosts` sets both). Each test's name
//! ends with the distro it runs on (see AGENTS.md). Needs `ssh-keygen`.

use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neno_client_core::bridge::{AttachOptions, BridgeOptions, ClientIdentity, RecipeLink};
use neno_client_core::config::{Host as ConfigHost, Recipe, RecipeTab};
use neno_client_core::connection::{Connection, ConnectionOptions, ReconnectPolicy};
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::recipes::{
    HostOpened, HostPart, OpenOptions, Opened, RecipeOpening, RecipePlan,
};
use neno_client_core::releases::{ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER};
use neno_client_core::ssh::{
    BoxFuture, HostKeyDecision, LocalAccount, NewHostKey, Passwords, Prompter, SshConfig,
};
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
    host: Host,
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
        Some(Fixture { host, home })
    }

    /// A Connection of the Client `client` to the Host, connected.
    async fn connect(&self, client: &str) -> Connection {
        let options = ConnectionOptions {
            ssh_config: SshConfig {
                path: self.home.path().join(".ssh/config"),
                local: LocalAccount {
                    user: "alice".to_owned(),
                    home: self.home.path().to_owned(),
                    uid: 1000,
                    host_name: format!("{client}.example.org"),
                },
                neno_known_hosts: self.home.path().join(format!("{client}/known_hosts")),
            },
            releases: HostSessionsOptions {
                client: ClientRelease::new(release_under_test(), OLDEST_SUPPORTED_SERVER)
                    .expect("a Client Release"),
                install: InstallOptions::default(),
                bridge: BridgeOptions {
                    client: ClientIdentity::new(client),
                    request_timeout: TIMEOUT,
                    ..BridgeOptions::default()
                },
                answers: None,
            },
            reconnect: ReconnectPolicy::default(),
            passwords: Passwords::new(),
            system_ssh: None,
        };
        let connection = Connection::open(ConfigHost::alias("lab"), Arc::new(Trusting), options);
        tokio::time::timeout(TIMEOUT * 2, connection.connected())
            .await
            .expect("connected in time")
            .expect("connected");
        connection
    }

    /// Runs a shell script on the Host as the test user; its stdout.
    fn sh(&self, script: &str) -> String {
        let output = self
            .host
            .exec(TEST_USER, &["sh", "-c", script])
            .expect("exec");
        assert!(output.status.success(), "{script}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// `~/log` on the Host, sorted.
    fn log(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .sh("cat ~/log 2>/dev/null || true")
            .lines()
            .map(str::to_owned)
            .collect();
        lines.sort();
        lines
    }

    /// Waits until `~/log` has `lines` lines, then a moment more for any
    /// that shouldn't come, and returns them, sorted.
    fn wait_for_log(&self, lines: usize) -> Vec<String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if self.log().len() >= lines {
                std::thread::sleep(Duration::from_millis(1500));
                return self.log();
            }
            assert!(
                Instant::now() < deadline,
                "~/log never had {lines} lines: {:?}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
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

/// The `api` Recipe on `lab`: `dev` in `~/project`, and `logs`.
fn api() -> Recipe {
    let tab = |name: &str, directory: Option<&str>| RecipeTab {
        name: name.to_owned(),
        host: "lab".to_owned(),
        directory: directory.map(str::to_owned),
        commands: vec![format!("echo {name} ran in $PWD >> ~/log")],
        focus: false,
    };
    Recipe {
        name: "api".to_owned(),
        tabs: vec![tab("dev", Some("project")), tab("logs", None)],
    }
}

/// Opens `api` on `lab` through each of `connections` at once, and
/// returns what each opened.
async fn open(connections: &[&Connection]) -> Vec<HostOpened> {
    let plan = RecipePlan::new(&api());
    let mut results = Vec::new();
    for connection in connections {
        // One RecipeOpening per Client, all started before any finishes.
        let opening = RecipeOpening::start(
            "api",
            vec![HostPart {
                tabs: plan.host("lab").unwrap().clone(),
                connection: (*connection).clone(),
                options: OpenOptions {
                    run_commands: true,
                    attach: AttachOptions {
                        cols: 100,
                        rows: 30,
                        ..AttachOptions::default()
                    },
                    open_sessions: Vec::new(),
                },
            }],
            None,
        );
        results.push(opening);
    }
    let mut opened = Vec::new();
    for mut opening in results {
        let part = tokio::time::timeout(TIMEOUT * 2, opening.next())
            .await
            .expect("opened in time")
            .expect("the Host's part");
        assert!(part.error.is_none(), "{:?}", part.error);
        assert_eq!(part.host, "lab");
        opened.push(part);
    }
    opened
}

fn ids(opened: &HostOpened) -> Vec<String> {
    opened
        .tabs
        .iter()
        .map(|tab| tab.session.session_id.clone())
        .collect()
}

fn recipe_opening(distro: Distro) {
    let Some(fixture) = Fixture::start(distro) else {
        return;
    };
    fixture.sh("mkdir -p ~/project");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let desk = fixture.connect("desk").await;
        let laptop = fixture.connect("laptop").await;

        // Two Clients at once: one Session per Tab, each Tab's commands once.
        let first = open(&[&desk, &laptop]).await;
        assert_eq!(ids(&first[0]), ids(&first[1]));
        let created: Vec<(&str, Opened)> = first
            .iter()
            .flat_map(|part| &part.tabs)
            .filter(|tab| tab.opened == Opened::Created)
            .map(|tab| (tab.tab.as_str(), tab.opened))
            .collect();
        assert_eq!(created.len(), 2, "each Tab created once: {first:?}");
        for tab in &first[0].tabs {
            assert_eq!(tab.session.name.as_deref(), Some(tab.tab.as_str()));
            assert_eq!(
                tab.session.recipe,
                Some(RecipeLink {
                    recipe: "api".to_owned(),
                    tab: tab.tab.clone(),
                })
            );
            assert!(tab.attached.is_some());
        }
        let home = format!("/home/{TEST_USER}");
        assert_eq!(
            fixture.wait_for_log(2),
            [
                format!("dev ran in {home}/project"),
                format!("logs ran in {home}"),
            ]
        );
        let session_ids = ids(&first[0]);
        drop(first);
        assert_eq!(desk.list_sessions().await.unwrap().len(), 2);

        // Renamed, it is still `dev`'s Session; reopening runs nothing.
        desk.rename_session(&session_ids[0], "renamed")
            .await
            .expect("rename");
        let again = open(&[&desk]).await;
        assert_eq!(ids(&again[0]), session_ids);
        assert!(
            again[0]
                .tabs
                .iter()
                .all(|tab| tab.opened == Opened::Reused && tab.attached.is_some()),
            "{again:?}"
        );
        assert_eq!(fixture.wait_for_log(2).len(), 2, "{:?}", fixture.log());
        assert_eq!(desk.list_sessions().await.unwrap().len(), 2);

        drop(again);
        for id in &session_ids {
            desk.terminate_session(id).await.expect("terminate");
        }
        desk.disconnect().await;
        laptop.disconnect().await;
    });
}

#[test]
fn recipe_opening_on_almalinux_8() {
    recipe_opening(Distro::AlmaLinux8);
}

#[test]
fn recipe_opening_on_almalinux_9() {
    recipe_opening(Distro::AlmaLinux9);
}

#[test]
fn recipe_opening_on_ubuntu_20_04() {
    recipe_opening(Distro::Ubuntu2004);
}

#[test]
fn recipe_opening_on_ubuntu_24_04() {
    recipe_opening(Distro::Ubuntu2404);
}

#[test]
fn recipe_opening_on_debian_11() {
    recipe_opening(Distro::Debian11);
}

#[test]
fn recipe_opening_on_centos_7() {
    recipe_opening(Distro::CentOS7);
}
