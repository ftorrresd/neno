//! The Connection reaching a Host through the user's own `ssh` (ADR
//! 0018), without a network: a stand-in `ssh` records the arguments it
//! gets and runs `neno-server mux --stdio` in a sandbox, as the real `ssh`
//! would run it on the Host. `system_ssh.rs` runs the real `ssh` against
//! container Hosts.
//!
//! Needs a `neno-server` for this computer: `NENO_SERVER_BIN`, else the
//! one cargo built (`cargo build -p neno-server` first on its own).

mod common;

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{release_of, server_bin};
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

const TIMEOUT: Duration = Duration::from_secs(30);

/// Asks nothing: `ssh` itself asks the user (ticket 04 brings its prompts
/// to neno).
struct NoQuestions;

impl Prompter for NoQuestions {}

/// A sandboxed Host behind a stand-in `ssh`. Dropping it ends every
/// process of the Host's and deletes its files.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    /// An `ssh` that records its arguments, whether it leads a session of
    /// its own (no controlling terminal), then runs the mux.
    fn new() -> Fixture {
        // Under /tmp with a short name: Session sockets live in here.
        let dir = tempfile::Builder::new()
            .prefix("neno-y")
            .tempdir_in("/tmp")
            .unwrap();
        let fixture = Fixture { dir };
        for sub in ["home", "run", "state", "cache", "data", "client"] {
            std::fs::create_dir_all(fixture.path(sub)).unwrap();
        }
        std::fs::write(
            fixture.path("home/.bash_profile"),
            "PS1='$ '\nunset PROMPT_COMMAND\n",
        )
        .unwrap();
        let env: String = fixture
            .env()
            .into_iter()
            .map(|(name, value)| format!("'{name}={}' ", value.to_str().unwrap()))
            .collect();
        fixture.write_ssh(&format!(
            "exec env -i {env} '{}' mux --stdio",
            server_bin().display()
        ));
        fixture
    }

    fn path(&self, sub: &str) -> PathBuf {
        self.dir.path().join(sub)
    }

    /// The environment of a login to the Host.
    fn env(&self) -> Vec<(&'static str, OsString)> {
        let user = std::env::var("USER").unwrap_or_else(|_| "neno".to_owned());
        vec![
            ("HOME", self.path("home").into()),
            ("USER", user.clone().into()),
            ("LOGNAME", user.into()),
            ("SHELL", "/bin/bash".into()),
            ("PATH", "/usr/bin:/bin".into()),
            ("XDG_RUNTIME_DIR", self.path("run").into()),
            ("XDG_STATE_HOME", self.path("state").into()),
            ("XDG_CACHE_HOME", self.path("cache").into()),
            ("XDG_DATA_HOME", self.path("data").into()),
        ]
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
            session = self.path("client/session").display(),
        );
        write_executable(&self.ssh(), &script);
    }

    fn ssh(&self) -> PathBuf {
        self.path("client/ssh")
    }

    fn args_file(&self) -> PathBuf {
        self.path("client/args")
    }

    fn args(&self) -> Vec<String> {
        std::fs::read_to_string(self.args_file())
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn session_role(&self) -> String {
        std::fs::read_to_string(self.path("client/session"))
            .unwrap()
            .trim()
            .to_owned()
    }

    fn options(&self) -> ConnectionOptions {
        let home = self.path("client");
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
                ..SystemSsh::default()
            }),
        }
    }

    fn open(&self, host: ConfigHost) -> Connection {
        Connection::open(host, Arc::new(NoQuestions), self.options())
    }

    /// Every process running with the Host's environment: the mux, its
    /// bridges, the Sessions' workers and shells.
    fn processes(&self) -> Vec<u32> {
        let run = format!("XDG_RUNTIME_DIR={}", self.path("run").display());
        std::fs::read_dir("/proc")
            .map(|entries| {
                entries
                    .filter_map(|entry| {
                        let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
                        let environ = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
                        let ours = environ.split(|&b| b == 0).any(|var| var == run.as_bytes());
                        ours.then_some(pid)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for _ in 0..3 {
            for pid in self.processes() {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn write_executable(path: &Path, contents: &str) {
    std::fs::write(path, contents).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The neno-server under test, with the Release ID it reports.
fn release_under_test() -> ServerRelease {
    release_of(&server_bin())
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
        [ConnectionState::Connecting, ConnectionState::Connected],
        "Installing is the bootstrap's"
    );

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

#[tokio::test]
async fn an_ssh_that_never_answers_fails_in_time_with_what_it_said() {
    let fixture = Fixture::new();
    fixture.write_ssh("echo 'ProxyCommand: waiting for the gateway' >&2; exec sleep 600");
    let mut options = fixture.options();
    options.system_ssh.as_mut().unwrap().hello_timeout = Duration::from_secs(1);
    let connection = Connection::open(ConfigHost::alias("lab"), Arc::new(NoQuestions), options);
    let state = tokio::time::timeout(TIMEOUT, connection.connected())
        .await
        .expect("in time")
        .expect_err("not connected");
    let message = state.error().expect("an error").to_string();
    assert_eq!(
        message,
        "ssh hadn't started neno-server mux after 1 s; ssh said:\nProxyCommand: waiting for the gateway"
    );
    connection.disconnect().await;
}
