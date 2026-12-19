//! The Local Host (ADR 0019) through the client core's Session API
//! (Seam 1): this computer's own account, reached without SSH by local
//! `neno-server` processes, in a sandbox with its own home and XDG
//! directories so that tests never touch the real user's Sessions.
//!
//! Needs a `neno-server` for this computer: `NENO_SERVER_BIN`, else the
//! one cargo built (`cargo test --workspace` builds it; on its own, `cargo
//! build -p neno-server` first). Needs `sha256sum`.

mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use common::{release_of, server_bin};
use neno_client_core::bridge::{
    AttachOptions, BridgeOptions, ClientIdentity, NewSession, SessionState,
};
use neno_client_core::connection::{
    Connection, ConnectionState, LocalHostOptions, ReconnectPolicy,
};
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::releases::{
    ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER, UpdateDecision,
};

const TIMEOUT: Duration = Duration::from_secs(30);

/// A sandboxed account on this computer. Dropping it kills its Sessions'
/// workers and deletes its files.
struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Sandbox {
        // Under /tmp with a short name: Session sockets live in here.
        let dir = tempfile::Builder::new()
            .prefix("neno-l")
            .tempdir_in("/tmp")
            .unwrap();
        for sub in ["home", "run", "state", "cache", "data"] {
            std::fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        std::fs::write(
            dir.path().join("home/.bash_profile"),
            "PS1='$ '\nunset PROMPT_COMMAND\n",
        )
        .unwrap();
        Sandbox { dir }
    }

    fn path(&self, sub: &str) -> PathBuf {
        self.dir.path().join(sub)
    }

    /// The releases directory of `XDG_DATA_HOME`.
    fn releases(&self) -> PathBuf {
        self.path("data/neno/releases")
    }

    /// The environment of the neno that reaches the Local Host.
    fn env(&self) -> Vec<(OsString, OsString)> {
        let user = std::env::var("USER").unwrap_or_else(|_| "neno".to_owned());
        [
            ("HOME", self.path("home").into_os_string()),
            ("USER", user.clone().into()),
            ("LOGNAME", user.into()),
            ("SHELL", "/bin/bash".into()),
            ("PATH", "/usr/bin:/bin".into()),
            ("XDG_RUNTIME_DIR", self.path("run").into()),
            ("XDG_STATE_HOME", self.path("state").into()),
            ("XDG_CACHE_HOME", self.path("cache").into()),
            ("XDG_DATA_HOME", self.path("data").into()),
        ]
        .into_iter()
        .map(|(name, value)| (name.into(), value))
        .collect()
    }

    /// Options for a Local Host Connection whose Client carries `release`.
    fn options(&self, release: ServerRelease) -> LocalHostOptions {
        LocalHostOptions {
            env: self.env(),
            releases: HostSessionsOptions {
                client: ClientRelease::new(release, OLDEST_SUPPORTED_SERVER).unwrap(),
                install: InstallOptions::default(),
                bridge: BridgeOptions {
                    client: ClientIdentity::new("desk"),
                    request_timeout: TIMEOUT,
                    ..BridgeOptions::default()
                },
                // Wherever answers would be kept: the Local Host never asks.
                answers: Some(self.path("state/neno/updates.json")),
            },
            reconnect: ReconnectPolicy {
                first_delay: Duration::from_millis(200),
                max_delay: Duration::from_secs(1),
                heartbeat_interval: Duration::from_millis(500),
                heartbeat_timeout: Duration::from_secs(5),
            },
        }
    }

    /// Options for a Local Host Connection whose neno also has `extra` in
    /// its environment.
    fn options_with(&self, release: ServerRelease, extra: &[(&str, &str)]) -> LocalHostOptions {
        let mut options = self.options(release);
        options.env.extend(
            extra
                .iter()
                .map(|(name, value)| ((*name).into(), (*value).into())),
        );
        options
    }

    /// The Session's record, `session.json`, on whichever machine has it.
    fn record(&self, session_id: &str) -> Option<serde_json::Value> {
        let machines = std::fs::read_dir(self.path("state/neno/machines")).ok()?;
        machines.filter_map(Result::ok).find_map(|machine| {
            let path = machine
                .path()
                .join("sessions")
                .join(session_id)
                .join("session.json");
            serde_json::from_slice(&std::fs::read(path).ok()?).ok()
        })
    }

    /// The PID of the Session's shell, as its record names it.
    fn shell_pid(&self, session_id: &str) -> Option<u32> {
        self.record(session_id)?["shell"]["pid"]
            .as_u64()
            .map(|pid| pid as u32)
    }

    /// The environment the Session's shell started with.
    fn shell_env(&self, session_id: &str) -> Vec<(String, String)> {
        let deadline = std::time::Instant::now() + TIMEOUT;
        let pid = loop {
            if let Some(pid) = self.shell_pid(session_id) {
                break pid;
            }
            assert!(std::time::Instant::now() < deadline, "no shell");
            std::thread::sleep(Duration::from_millis(50));
        };
        std::fs::read(format!("/proc/{pid}/environ"))
            .unwrap()
            .split(|&b| b == 0)
            .filter_map(|entry| {
                let entry = String::from_utf8_lossy(entry);
                entry
                    .split_once('=')
                    .map(|(name, value)| (name.to_owned(), value.to_owned()))
            })
            .collect()
    }

    /// Kills every process of every Session at once, as a reboot does.
    /// The next boot is the boot ID the next Connection's neno passes on.
    fn crash(&self, session_ids: &[&str]) {
        let mut doomed = self.workers();
        doomed.extend(session_ids.iter().filter_map(|id| self.shell_pid(id)));
        for pid in doomed {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
        std::thread::sleep(Duration::from_millis(300));
        let _ = std::fs::remove_dir_all(self.path("run/neno"));
    }

    /// Every worker of the sandbox's Sessions.
    fn workers(&self) -> Vec<u32> {
        let run = format!("XDG_RUNTIME_DIR={}", self.path("run").display());
        std::fs::read_dir("/proc")
            .map(|entries| {
                entries
                    .filter_map(|entry| {
                        let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
                        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
                        let worker = cmdline
                            .split(|&b| b == 0)
                            .nth(1)
                            .is_some_and(|arg| arg == b"worker");
                        let environ = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
                        let ours = environ.split(|&b| b == 0).any(|var| var == run.as_bytes());
                        (worker && ours).then_some(pid)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        for pid in self.workers() {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// A `neno-server` that reports itself as `release_id` with its own
/// SHA-256, and can't run a bridge.
fn fake_server(dir: &Path, release_id: &str) -> PathBuf {
    let path = dir.join(format!("fake-{release_id}"));
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\ncase $1 in\n  version)\n    echo 'release-id: {release_id}'\n    \
             echo \"sha256: $(sha256sum \"$0\" | cut -c1-64)\" ;;\n  \
             *) echo 'no bridge in this one' >&2; exit 3 ;;\nesac\n"
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn a_first_connect_installs_the_clients_release_into_the_per_user_releases_directory() {
    let sandbox = Sandbox::new();
    let fake = fake_server(&sandbox.path("."), "0.0.1-0.fake");
    let release = ServerRelease::from_binary("0.0.1-0.fake", std::fs::read(&fake).unwrap())
        .expect("a Release");
    runtime().block_on(async {
        let connection = Connection::open_local(sandbox.options(release));
        let mut states = connection.states();
        let mut seen = Vec::new();
        let settled = tokio::time::timeout(TIMEOUT, async {
            loop {
                let state = states.borrow_and_update().clone();
                if !seen.contains(&state.to_string()) {
                    seen.push(state.to_string());
                }
                if matches!(state, ConnectionState::Failed { .. }) {
                    return state;
                }
                states.changed().await.unwrap();
            }
        })
        .await
        .expect("the Connection settles");
        // No SSH: nothing logs in; the Release is installed.
        assert!(!seen.iter().any(|s| s == "authenticating"), "{seen:?}");
        assert!(
            seen.iter().any(|s| s == "installing neno-server"),
            "{seen:?}"
        );
        // Installed, verified and renamed into place; its bridge can't run.
        assert!(
            settled.to_string().contains("no bridge in this one"),
            "{settled}"
        );
    });
    let installed = sandbox.releases().join("0.0.1-0.fake/neno-server");
    assert_eq!(
        std::fs::read(&installed).unwrap(),
        std::fs::read(&fake).unwrap()
    );
    // Nothing left of staging.
    assert_eq!(entries(&sandbox.releases()), ["0.0.1-0.fake"]);
}

#[test]
fn local_sessions_survive_the_client_and_new_ones_use_its_release_without_an_update_question() {
    let sandbox = Sandbox::new();
    let release = release_of(&server_bin());
    // An older Release is installed: a remote Host would ask about an
    // Update here.
    let older_dir = sandbox.releases().join("0.0.1-0.older");
    std::fs::create_dir_all(&older_dir).unwrap();
    let older = fake_server(&older_dir, "0.0.1-0.older");
    std::fs::rename(&older, older_dir.join("neno-server")).unwrap();

    let session_id = runtime().block_on(async {
        let connection = Connection::open_local(sandbox.options(release.clone()));
        tokio::time::timeout(TIMEOUT, connection.connected())
            .await
            .expect("connected in time")
            .expect("connected");
        let sessions = connection.sessions().expect("the Local Host's Releases");
        assert_eq!(sessions.decision(), UpdateDecision::UpToDate);
        assert_eq!(
            sessions.release_for_new_sessions().as_deref(),
            Some(release.release_id())
        );
        let created = connection
            .create_session(&NewSession::default())
            .await
            .expect("a Session");
        assert_eq!(created.release_id, release.release_id());
        connection.disconnect().await;
        created.session_id
    });
    assert!(
        sandbox
            .releases()
            .join(release.release_id())
            .join("neno-server")
            .is_file()
    );

    // neno quit and started again: the Session is still there, running,
    // and there was nothing to install.
    runtime().block_on(async {
        let connection = Connection::open_local(sandbox.options(release.clone()));
        let mut states = connection.states();
        let mut installing = false;
        tokio::time::timeout(TIMEOUT, async {
            loop {
                let state = states.borrow_and_update().clone();
                installing |= state == ConnectionState::Installing;
                match state {
                    ConnectionState::Connected => return,
                    ConnectionState::Failed { error } => panic!("{error}"),
                    _ => states.changed().await.unwrap(),
                }
            }
        })
        .await
        .expect("connected in time");
        assert!(!installing, "nothing was missing");
        let listed = connection.list_sessions().await.expect("listed");
        let session = listed
            .iter()
            .find(|session| session.session_id == session_id)
            .expect("the Session survived");
        assert_eq!(session.state, SessionState::Running);
        connection.disconnect().await;
    });
}

fn value<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter()
        .find(|(n, _)| n == name)
        .map(|(_, value)| value.as_str())
}

#[test]
fn a_local_session_gets_the_clients_environment_without_nenos_own_variables() {
    let sandbox = Sandbox::new();
    let release = release_of(&server_bin());
    runtime().block_on(async {
        let connection = Connection::open_local(sandbox.options_with(
            release,
            &[
                ("DESKTOP_VAR", "from-the-desktop"),
                ("WAYLAND_DISPLAY", "wayland-9"),
                ("TERM", "xterm-ghostty"),
                ("COLORTERM", "ghostty"),
                ("NENO_LEAK", "1"),
                ("NENO_SERVER_BIN", "/elsewhere/neno-server"),
            ],
        ));
        tokio::time::timeout(TIMEOUT, connection.connected())
            .await
            .expect("connected in time")
            .expect("connected");
        let created = connection
            .create_session(&NewSession::default())
            .await
            .expect("a Session");
        let env = sandbox.shell_env(&created.session_id);
        assert_eq!(
            value(&env, "DESKTOP_VAR"),
            Some("from-the-desktop"),
            "{env:#?}"
        );
        assert_eq!(value(&env, "WAYLAND_DISPLAY"), Some("wayland-9"));
        assert_eq!(value(&env, "TERM"), Some("xterm-256color"));
        assert_eq!(value(&env, "COLORTERM"), Some("truecolor"));
        // The Client's own NENO_* stay behind; the worker sets its own
        // (the Session's ID and Release, and NENO_PATH for bash's
        // integration to give the Client's PATH back).
        assert_eq!(value(&env, "NENO_LEAK"), None, "{env:#?}");
        assert_eq!(value(&env, "NENO_SERVER_BIN"), None, "{env:#?}");
        assert_eq!(
            value(&env, "NENO_SESSION_ID"),
            Some(created.session_id.as_str())
        );
        connection.disconnect().await;
    });
}

#[test]
fn a_local_session_recovered_after_a_reboot_gets_the_new_environment() {
    let sandbox = Sandbox::new();
    let release = release_of(&server_bin());
    let session_id = runtime().block_on(async {
        let connection = Connection::open_local(sandbox.options_with(
            release.clone(),
            &[("NENO_TEST_BOOT_ID", "boot-1"), ("DISPLAY", ":old")],
        ));
        tokio::time::timeout(TIMEOUT, connection.connected())
            .await
            .expect("connected in time")
            .expect("connected");
        let created = connection
            .create_session(&NewSession::default())
            .await
            .expect("a Session");
        assert_eq!(
            value(&sandbox.shell_env(&created.session_id), "DISPLAY"),
            Some(":old")
        );
        connection.disconnect().await;
        created.session_id
    });

    sandbox.crash(&[&session_id]);

    runtime().block_on(async {
        let connection = Connection::open_local(sandbox.options_with(
            release,
            &[("NENO_TEST_BOOT_ID", "boot-2"), ("DISPLAY", ":new")],
        ));
        tokio::time::timeout(TIMEOUT, connection.connected())
            .await
            .expect("connected in time")
            .expect("connected");
        let listed = connection.list_sessions().await.expect("listed");
        let session = listed
            .iter()
            .find(|session| session.session_id == session_id)
            .expect("the Session is there");
        assert_eq!(session.state, SessionState::Interrupted);
        let _attached = connection
            .attach(
                &session_id,
                AttachOptions {
                    cols: 80,
                    rows: 24,
                    ..AttachOptions::default()
                },
            )
            .await
            .expect("Recovered");
        let env = sandbox.shell_env(&session_id);
        assert_eq!(value(&env, "DISPLAY"), Some(":new"), "{env:#?}");
        connection.disconnect().await;
    });
}
