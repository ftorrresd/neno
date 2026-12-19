//! The client core's Connection reaching a Host through the user's own
//! `ssh` (ADR 0018), without a network: a stand-in `ssh` records the
//! arguments it gets and runs `neno-server mux --stdio` in a sandbox, as
//! the real `ssh` would run it on the Host. The container tests in
//! neno-client-core (`system_ssh.rs`) run the real `ssh`.

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use common::{Sandbox, TIMEOUT, write_executable};
use neno_client_core::bridge::{
    AttachOptions, AttachedSession, BridgeOptions, ClientIdentity, NewSession,
};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::connection::{
    Connection, ConnectionOptions, ConnectionState, ReconnectPolicy,
};
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::releases::{ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER};
use neno_client_core::ssh::{LocalAccount, Passwords, Prompter, SshConfig};
use neno_client_core::system_ssh::SystemSsh;

/// Asks nothing: `ssh` itself asks the user (ticket 04 brings its prompts
/// to neno).
struct NoQuestions;

impl Prompter for NoQuestions {}

/// A sandboxed Host behind a stand-in `ssh`.
struct Fixture {
    sandbox: Sandbox,
    /// The Client's side: the stand-in `ssh` and what it records.
    dir: PathBuf,
}

impl Fixture {
    /// An `ssh` that records its arguments, whether it leads a session of
    /// its own (no controlling terminal), then runs the mux.
    fn new() -> Fixture {
        let sandbox = Sandbox::new();
        let dir = sandbox.root.join("client");
        std::fs::create_dir_all(&dir).unwrap();
        let fixture = Fixture { sandbox, dir };
        let env: String = fixture
            .sandbox
            .env()
            .into_iter()
            .map(|(name, value)| format!("'{name}={}' ", value.to_str().unwrap()))
            .collect();
        fixture.write_ssh(&format!(
            "exec env -i {env} '{}' mux --stdio",
            common::server_bin()
        ));
        fixture
    }

    /// Makes the stand-in `ssh` do `then` after recording what it got.
    fn write_ssh(&self, then: &str) {
        let script = format!(
            "#!/bin/sh\n\
             for arg in \"$@\"; do printf '%s\\n' \"$arg\"; done > '{args}'\n\
             set -- $(cat /proc/$$/stat)\n\
             [ \"$1\" = \"$6\" ] && echo leader > '{session}' || echo member > '{session}'\n\
             {then}\n",
            args = self.args_file().display(),
            session = self.dir.join("session").display(),
        );
        write_executable(&self.ssh(), script.as_bytes());
    }

    fn ssh(&self) -> PathBuf {
        self.dir.join("ssh")
    }

    fn args_file(&self) -> PathBuf {
        self.dir.join("args")
    }

    fn args(&self) -> Vec<String> {
        std::fs::read_to_string(self.args_file())
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn session_role(&self) -> String {
        std::fs::read_to_string(self.dir.join("session"))
            .unwrap()
            .trim()
            .to_owned()
    }

    fn options(&self) -> ConnectionOptions {
        let home = self.dir.to_owned();
        ConnectionOptions {
            ssh_config: SshConfig {
                path: home.join("no-ssh-config"),
                local: LocalAccount {
                    user: "alice".to_owned(),
                    home: home.clone(),
                    uid: 1000,
                    host_name: "desk.example.org".to_owned(),
                },
                neno_known_hosts: home.join("known_hosts"),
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
            }),
        }
    }

    fn open(&self, host: ConfigHost) -> Connection {
        Connection::open(host, Arc::new(NoQuestions), self.options())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        common::wait_for_channels_to_end(&self.sandbox.home);
    }
}

/// The neno-server under test, with the Release ID it reports.
fn release_under_test() -> ServerRelease {
    let path = common::server_bin();
    let output = Command::new(path).arg("version").output().expect("run it");
    let identity = String::from_utf8(output.stdout).unwrap();
    let release_id = identity
        .lines()
        .find_map(|line| line.strip_prefix("release-id: "))
        .expect("a release-id line")
        .to_owned();
    ServerRelease::from_binary(release_id, std::fs::read(path).unwrap()).expect("a Release")
}

/// The remote command: the Client's own Release's mux, in the install
/// directory the Host's environment names.
fn remote_command() -> String {
    let release = release_under_test();
    format!(
        "sh -c 'case \"$XDG_DATA_HOME\" in /*) d=\"$XDG_DATA_HOME\" ;; *) d=\"$HOME/.local/share\" ;; esac; \
         exec \"$d/neno/releases/{}/neno-server\" mux --stdio'",
        release.release_id()
    )
}

/// The Connection's state now, then every change (a state set again
/// counts once).
fn record_states(connection: &Connection) -> Arc<Mutex<Vec<ConnectionState>>> {
    let mut states = connection.states();
    let seen = Arc::new(Mutex::new(vec![states.borrow_and_update().clone()]));
    let sink = seen.clone();
    tokio::spawn(async move {
        while states.changed().await.is_ok() {
            let state = states.borrow_and_update().clone();
            let mut seen = sink.lock().unwrap();
            if seen.last() != Some(&state) {
                seen.push(state);
            }
        }
    });
    seen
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

#[tokio::test]
async fn a_host_lists_creates_and_attaches_sessions_through_one_ssh_run() {
    let fixture = Fixture::new();
    let host = ConfigHost {
        address: Some("lab.example.org".to_owned()),
        user: Some("bob".to_owned()),
        port: Some(2222),
        identity_file: Some(PathBuf::from("/keys/id_lab")),
        ..ConfigHost::alias("lab")
    };
    let connection = fixture.open(host);
    let states = record_states(&connection);
    tokio::time::timeout(TIMEOUT, connection.connected())
        .await
        .expect("in time")
        .expect("connected");

    assert_eq!(
        fixture.args(),
        [
            "-T",
            "-l",
            "bob",
            "-p",
            "2222",
            "-i",
            "/keys/id_lab",
            "--",
            "lab.example.org",
            &remote_command(),
        ]
    );
    assert_eq!(fixture.session_role(), "leader", "ssh has a terminal");
    assert_eq!(
        states.lock().unwrap()[..],
        [
            ConnectionState::Connecting,
            ConnectionState::Installing,
            ConnectionState::Connected
        ]
    );

    assert!(connection.list_sessions().await.unwrap().is_empty());
    let created = connection
        .create_session(&NewSession::default())
        .await
        .expect("create a Session");
    fixture.sandbox.track(&created.session_id);
    let listed = connection.list_sessions().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].session_id, created.session_id);

    let mut session = connection
        .attach(&created.session_id, AttachOptions::default())
        .await
        .expect("attach");
    session
        .input(b"echo through-the-$((6*7))-mux\n".to_vec())
        .unwrap();
    wait_for_text(&mut session, "through-the-42-mux").await;
    // A second Tab shares the one ssh run.
    let mut second = connection
        .attach(&created.session_id, AttachOptions::default())
        .await
        .expect("attach again");
    wait_for_text(&mut second, "through-the-42-mux").await;
    connection.disconnect().await;
}

#[tokio::test]
async fn a_host_with_no_settings_of_its_own_is_just_the_destination() {
    let fixture = Fixture::new();
    let connection = fixture.open(ConfigHost::alias("lab"));
    tokio::time::timeout(TIMEOUT, connection.connected())
        .await
        .expect("in time")
        .expect("connected");
    assert_eq!(fixture.args(), ["-T", "--", "lab", &remote_command()]);
    connection.disconnect().await;
}

#[tokio::test]
async fn a_relative_identity_file_is_in_the_home_directory() {
    let fixture = Fixture::new();
    let host = ConfigHost {
        identity_file: Some(PathBuf::from(".ssh/id_lab")),
        ..ConfigHost::alias("lab")
    };
    let connection = fixture.open(host);
    tokio::time::timeout(TIMEOUT, connection.connected())
        .await
        .expect("in time")
        .expect("connected");
    assert_eq!(fixture.args()[1..3], ["-i", "~/.ssh/id_lab"]);
    connection.disconnect().await;
}

#[tokio::test]
async fn when_ssh_fails_the_connection_shows_the_end_of_what_it_said() {
    let fixture = Fixture::new();
    let mut said = String::new();
    for line in 1..=30 {
        said.push_str(&format!("echo 'debug line {line}' >&2\n"));
    }
    fixture.write_ssh(&format!(
        "{said}echo 'ssh: connect to host lab port 22: Connection refused' >&2\nexit 255"
    ));
    let connection = fixture.open(ConfigHost::alias("lab"));
    let state = tokio::time::timeout(TIMEOUT, connection.connected())
        .await
        .expect("in time")
        .expect_err("not connected");
    let ConnectionState::Failed { error } = &state else {
        panic!("expected Failed, got {state:?}");
    };
    let message = error.to_string();
    assert!(
        message.ends_with("debug line 30\nssh: connect to host lab port 22: Connection refused"),
        "{message}"
    );
    assert!(!message.contains("debug line 1\n"), "{message}");
}

#[tokio::test]
async fn an_ssh_that_never_starts_the_mux_fails_with_what_it_printed() {
    let fixture = Fixture::new();
    fixture.write_ssh("echo 'Welcome to lab!'; echo 'neno-server: not found' >&2; exit 127");
    let connection = fixture.open(ConfigHost::alias("lab"));
    let state = tokio::time::timeout(TIMEOUT, connection.connected())
        .await
        .expect("in time")
        .expect_err("not connected");
    let message = state.error().expect("an error").to_string();
    assert!(message.contains("neno-server: not found"), "{message}");
}
