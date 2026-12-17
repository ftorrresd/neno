//! A Recipe Tab's Session on each container Host, through the client
//! core's Session API over SSH (Seam 1; ADR 0017): the Host's own bash
//! (4.2 to 5.2) and zsh (5.0 to 5.9) get the commands typed one at a time,
//! each at a prompt that is ready for input, in the starting directory,
//! with no Client connected while they run; a failing command stops the
//! rest and its Alert waits for the next attach.
//!
//! The commands and the login files record what they read from the
//! terminal in `~/log`: a command typed too early would be read there.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` and needs
//! `NENO_SERVER_BIN` (`cargo xtask ci hosts` sets both). Each test's name
//! ends with the distro it runs on (see AGENTS.md). Needs `ssh-keygen`.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neno_client_core::bridge::{
    AttachOptions, BridgeOptions, ClientIdentity, CommandFailed, ConnectOptions, Connected,
    NewSession, RecipeLink, SessionEvent, connect,
};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::ssh::{
    BoxFuture, HostKeyDecision, LocalAccount, NewHostKey, Prompter, SshConfig,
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

    /// Runs a shell script on the Host as `user` and returns its stdout.
    fn sh(&self, user: &str, script: &str) -> String {
        let output = self.host.exec(user, &["sh", "-c", script]).expect("exec");
        assert!(output.status.success(), "{script}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Writes a file in the test user's home directory.
    fn write(&self, name: &str, text: &str) {
        let local = self.home.path().join("upload");
        std::fs::write(&local, text).unwrap();
        self.host
            .copy_in(&local, &format!("/home/{TEST_USER}/{name}"), TEST_USER)
            .unwrap();
    }

    /// Waits until `~/log` on the Host has `lines` lines, then a moment
    /// more, and returns them all.
    fn log(&self, lines: usize) -> Vec<String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let log: Vec<String> = self
                .sh(TEST_USER, "cat ~/log 2>/dev/null || true")
                .lines()
                .map(str::to_owned)
                .collect();
            if log.len() >= lines {
                std::thread::sleep(Duration::from_millis(500));
                return self
                    .sh(TEST_USER, "cat ~/log")
                    .lines()
                    .map(str::to_owned)
                    .collect();
            }
            assert!(
                Instant::now() < deadline,
                "~/log never had {lines} lines: {log:?}"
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

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// A Session of the `api` Recipe's `dev` Tab.
fn recipe_tab(directory: &str, commands: &[&str]) -> NewSession {
    NewSession {
        name: Some("dev".to_owned()),
        directory: Some(PathBuf::from(directory)),
        commands: commands.iter().map(|c| c.to_string()).collect(),
        recipe: Some(RecipeLink {
            recipe: "api".to_owned(),
            tab: "dev".to_owned(),
        }),
        ..NewSession::default()
    }
}

/// Creates the Session, then disconnects: the commands run with no Client.
fn create_and_leave(fixture: &Fixture, new: &NewSession) -> String {
    runtime().block_on(async {
        let Connected { bridge, .. } = fixture.connect().await;
        let created = bridge.create_session(new).await.expect("create a Session");
        assert_eq!(created.recipe, new.recipe);
        bridge.close().await;
        created.session_id
    })
}

fn recipe_commands(distro: Distro) {
    let Some(fixture) = Fixture::start(distro) else {
        return;
    };
    fixture.sh(TEST_USER, "mkdir -p ~/'work dir' ~/zsh-dir");

    // bash: a login file and a prompt command that read the terminal
    // would get any command typed before the line editor reads it.
    fixture.write(
        ".bash_profile",
        "PS1='$ '\nread -t 1 line\necho \"profile read [$line]\" >> ~/log\n\
         PROMPT_COMMAND='read -t 0.3 got && echo \"prompt command read [$got]\" >> ~/log'\n",
    );
    create_and_leave(
        &fixture,
        &recipe_tab(
            "~/work dir",
            &[
                "read -t 1 x; echo \"first read [$x] in $PWD\" >> ~/log",
                "echo second >> ~/log",
            ],
        ),
    );
    assert_eq!(
        fixture.log(3),
        [
            "profile read []".to_owned(),
            format!("first read [] in /home/{TEST_USER}/work dir"),
            "second".to_owned(),
        ]
    );

    // zsh, as the login shell of later logins.
    fixture.sh(TEST_USER, "rm ~/log");
    fixture.sh(
        "root",
        &format!(
            "zsh=$(command -v zsh) && \
             sed -i \"s#^\\({TEST_USER}:.*:\\)[^:]*\\$#\\1$zsh#\" /etc/passwd"
        ),
    );
    fixture.write(
        ".zshrc",
        "PS1='$ '\nread -t 1 line\necho \"zshrc read [$line]\" >> ~/log\n\
         reader() { read -t 0.3 got && echo \"precmd read [$got]\" >> ~/log }\n\
         precmd_functions+=(reader)\n",
    );
    let id = create_and_leave(
        &fixture,
        &recipe_tab(
            "zsh-dir",
            &[
                "read -t 1 x; echo \"first read [$x] in $PWD\" >> ~/log",
                "grep -q missing ~/log",
                "echo never >> ~/log",
            ],
        ),
    );
    assert_eq!(
        fixture.log(2),
        [
            "zshrc read []".to_owned(),
            format!("first read [] in /home/{TEST_USER}/zsh-dir"),
        ]
    );
    runtime().block_on(async {
        let Connected { bridge, .. } = fixture.connect().await;
        let listed = bridge.list_sessions().await.unwrap();
        let session = listed.iter().find(|s| s.session_id == id).unwrap();
        assert_eq!(session.alerts.len(), 1, "{session:?}");
        let mut attached = bridge
            .attach(
                &id,
                AttachOptions {
                    cols: 100,
                    rows: 30,
                    ..AttachOptions::default()
                },
            )
            .await
            .expect("attach");
        let alert = tokio::time::timeout(TIMEOUT, async {
            while let Some(event) = attached.next_event().await {
                if let SessionEvent::Alert(alert) = event {
                    return Some(alert);
                }
            }
            None
        })
        .await
        .ok()
        .flatten()
        .expect("the remembered Alert");
        assert_eq!(
            alert.command_failed,
            Some(CommandFailed {
                command: "grep -q missing ~/log".to_owned(),
                exit_status: 1,
            })
        );

        // That run is over, so the commands can be run again ("Run Recipe
        // commands again"): typed at the prompt the shell sits at.
        attached
            .run_commands(vec!["echo \"again in $PWD\" >> ~/log".to_owned()])
            .unwrap();
        let answer = tokio::time::timeout(TIMEOUT, async {
            while let Some(event) = attached.next_event().await {
                match event {
                    SessionEvent::CommandsRunning => return Some(Ok(())),
                    SessionEvent::Refused(error) => return Some(Err(error)),
                    _ => {}
                }
            }
            None
        })
        .await;
        assert!(matches!(answer, Ok(Some(Ok(())))), "{answer:?}");
    });
    assert_eq!(
        fixture.log(3)[2],
        format!("again in /home/{TEST_USER}/zsh-dir")
    );
}

#[test]
fn recipe_commands_on_almalinux_8() {
    recipe_commands(Distro::AlmaLinux8);
}

#[test]
fn recipe_commands_on_almalinux_9() {
    recipe_commands(Distro::AlmaLinux9);
}

#[test]
fn recipe_commands_on_ubuntu_20_04() {
    recipe_commands(Distro::Ubuntu2004);
}

#[test]
fn recipe_commands_on_ubuntu_24_04() {
    recipe_commands(Distro::Ubuntu2404);
}

#[test]
fn recipe_commands_on_debian_11() {
    recipe_commands(Distro::Debian11);
}

#[test]
fn recipe_commands_on_centos_7() {
    recipe_commands(Distro::CentOS7);
}
