//! A Host on this computer: `neno-server bridge` processes started
//! directly (no SSH) in a sandbox with its own home, XDG directories and
//! runtime directory, so tests never touch the real user's Sessions.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

use std::time::Duration;

use neno::app::Connector;
use neno_client_core::bridge::{BridgeOptions, ClientIdentity, Launcher};
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::releases::{ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER};
use neno_client_core::ssh::{LocalAccount, SshConfig};

/// The `neno-server` to run: `NENO_SERVER_BIN`, else the one cargo built
/// next to this test (`cargo test --workspace` builds it; on its own,
/// `cargo build -p neno-server` first).
pub fn server_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("NENO_SERVER_BIN").filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    // The test runs from somewhere under target/<profile>, where cargo
    // puts the binaries.
    let exe = std::env::current_exe().expect("the test's own path");
    let found = exe
        .ancestors()
        .skip(1)
        .map(|dir| dir.join("neno-server"))
        .find(|path| path.is_file());
    found.unwrap_or_else(|| {
        panic!(
            "no neno-server near {}: run `cargo build -p neno-server` (or set NENO_SERVER_BIN)",
            exe.display()
        )
    })
}

/// A sandboxed Host on this computer. Dropping it kills its Sessions'
/// workers and deletes its files.
pub struct LocalHost {
    _dir: tempfile::TempDir,
    pub home: PathBuf,
    runtime_dir: PathBuf,
    state_home: PathBuf,
    pub cache_home: PathBuf,
    /// `XDG_DATA_HOME`: the Local Host installs its Releases in here.
    pub data_home: PathBuf,
    server: PathBuf,
}

impl LocalHost {
    pub fn new() -> LocalHost {
        // Under /tmp with a short name: Session sockets live in here.
        let dir = tempfile::Builder::new()
            .prefix("neno-w")
            .tempdir_in("/tmp")
            .unwrap();
        let root = dir.path();
        let host = LocalHost {
            home: root.join("home"),
            runtime_dir: root.join("run"),
            state_home: root.join("state"),
            cache_home: root.join("cache"),
            data_home: root.join("data"),
            server: server_bin(),
            _dir: dir,
        };
        std::fs::create_dir_all(&host.home).unwrap();
        std::fs::create_dir_all(&host.runtime_dir).unwrap();
        // A predictable prompt, after the system profile.
        std::fs::write(
            host.home.join(".bash_profile"),
            "PS1='$ '\nunset PROMPT_COMMAND\n",
        )
        .unwrap();
        host
    }

    /// The environment of a fresh SSH login to the sandbox.
    pub fn env(&self) -> Vec<(OsString, OsString)> {
        let user = std::env::var("USER").unwrap_or_else(|_| "neno".to_owned());
        [
            ("HOME", self.home.clone().into_os_string()),
            ("USER", user.clone().into()),
            ("LOGNAME", user.into()),
            ("SHELL", "/bin/bash".into()),
            ("PATH", "/usr/bin:/bin".into()),
            ("XDG_RUNTIME_DIR", self.runtime_dir.clone().into()),
            ("XDG_STATE_HOME", self.state_home.clone().into()),
            ("XDG_CACHE_HOME", self.cache_home.clone().into()),
            ("XDG_DATA_HOME", self.data_home.clone().into()),
        ]
        .into_iter()
        .map(|(name, value)| (name.into(), value))
        .collect()
    }

    /// The `neno-server` this Host runs, as the Release a Client carries
    /// (with the Release ID it reports).
    pub fn release(&self) -> ServerRelease {
        let output = Command::new(&self.server)
            .arg("version")
            .output()
            .expect("run neno-server version");
        let release_id = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("release-id: ").map(str::to_owned))
            .expect("a release-id line");
        ServerRelease::from_binary(release_id, std::fs::read(&self.server).unwrap())
            .expect("a Release")
    }

    /// Starts this Host's bridges.
    /// The ssh_config of the sandbox's account: `~/.ssh/config` in its
    /// home (none until a test writes it).
    pub fn ssh_config(&self) -> SshConfig {
        SshConfig {
            path: self.home.join(".ssh/config"),
            local: LocalAccount {
                user: "me".to_owned(),
                home: self.home.clone(),
                uid: 1000,
                host_name: "desk".to_owned(),
            },
            neno_known_hosts: self.home.join(".config/neno/known_hosts"),
        }
    }

    /// What `neno` does, with this sandbox as neno's own environment: the
    /// Local Host through local processes of the Client's Release (this
    /// Host's `neno-server`), which it installs in the sandbox's
    /// XDG_DATA_HOME; any other Host over SSH.
    pub fn connector(&self, request_timeout: Duration) -> Connector {
        Connector::Hosts {
            ssh_config: self.ssh_config(),
            options: Box::new(HostSessionsOptions {
                client: ClientRelease::new(self.release(), OLDEST_SUPPORTED_SERVER).unwrap(),
                install: InstallOptions::default(),
                bridge: BridgeOptions {
                    client: ClientIdentity::new("desk"),
                    request_timeout,
                    ..BridgeOptions::default()
                },
                answers: None,
            }),
            local_env: self.env(),
        }
    }

    pub fn launcher(&self) -> Launcher {
        Launcher::Local {
            program: self.server.clone(),
            env: self.env(),
        }
    }

    /// Starts a detached Session named `name` (none if empty), as another
    /// Client would, and returns its ID.
    pub fn create_session(&self, name: &str) -> String {
        let mut command = Command::new(&self.server);
        command.args(["session", "create"]);
        if !name.is_empty() {
            command.args(["--name", name]);
        }
        let output = command
            .env_clear()
            .envs(self.env())
            .output()
            .expect("run neno-server session create");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// Kills Session `id`'s worker, as a logout or the OOM killer would:
    /// the Session is Interrupted.
    pub fn interrupt(&self, id: &str) {
        let pid = worker_pid(id).expect("the Session's worker");
        let status = Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status()
            .unwrap();
        assert!(status.success());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while self
            .sessions()
            .iter()
            .any(|s| s["session_id"] == id && s["state"] != "interrupted")
        {
            assert!(std::time::Instant::now() < deadline, "never Interrupted");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Kills this Host's bridge processes, as a dropped network would end
    /// them: every window on it loses its link (its Sessions go on).
    pub fn cut_bridges(&self) {
        let runtime = format!("XDG_RUNTIME_DIR={}", self.runtime_dir.display());
        let pids: Vec<u32> = std::fs::read_dir("/proc")
            .map(|entries| {
                entries
                    .filter_map(|entry| {
                        let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
                        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
                        let bridge = cmdline
                            .split(|&b| b == 0)
                            .nth(1)
                            .is_some_and(|arg| arg == b"bridge");
                        let environ = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
                        let ours = environ
                            .split(|&b| b == 0)
                            .any(|var| var == runtime.as_bytes());
                        (bridge && ours).then_some(pid)
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert!(!pids.is_empty(), "no bridge runs for this Host");
        for pid in pids {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
    }

    /// `neno-server session list --json` on this Host.
    pub fn sessions(&self) -> Vec<serde_json::Value> {
        let output = Command::new(&self.server)
            .args(["session", "list", "--json"])
            .env_clear()
            .envs(self.env())
            .output()
            .expect("run neno-server session list");
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).expect("JSON")
    }
}

impl Drop for LocalHost {
    fn drop(&mut self) {
        let ids: Vec<String> = Command::new(&self.server)
            .args(["session", "list", "--json"])
            .env_clear()
            .envs(self.env())
            .output()
            .ok()
            .and_then(|output| {
                serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout).ok()
            })
            .unwrap_or_default()
            .iter()
            .filter_map(|session| Some(session["session_id"].as_str()?.to_owned()))
            .collect();
        for id in ids {
            if let Some(pid) = worker_pid(&id) {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status();
                // Gone before its folder is deleted, so that it writes
                // nothing back into it.
                let proc = PathBuf::from(format!("/proc/{pid}"));
                for _ in 0..40 {
                    if !proc.exists() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
    }
}

/// The `neno-server worker --session <id>` process.
pub fn worker_pid(session: &str) -> Option<u32> {
    let wanted = ["worker", "--session", session];
    std::fs::read_dir("/proc").ok()?.find_map(|entry| {
        let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let args: Vec<&[u8]> = cmdline.split(|&b| b == 0).collect();
        let matches = args.len() >= 4
            && args[1..4]
                .iter()
                .zip(wanted)
                .all(|(arg, want)| *arg == want.as_bytes());
        matches.then_some(pid)
    })
}
