//! Logging in to a container Host over real SSH, and attaching to a
//! Session there with the debug attach command, as `hosts_session.rs` does.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use neno_test_hosts::{Distro, Host, TEST_USER};

use super::{Collected, DETACH_KEY, screen_of};

pub const SERVER: &str = "/home/neno-test/neno-server";

/// Logs in to a Host with the system `ssh` client and a fresh key.
pub struct Ssh {
    pub host: Host,
    key: PathBuf,
    pub dir: PathBuf,
}

impl Ssh {
    pub fn connect(distro: Distro) -> Ssh {
        // Tests on the same distro run at once: each gets its own key.
        static LOGINS: AtomicUsize = AtomicUsize::new(0);
        let host = Host::start(distro).expect("start the Host");
        let dir = std::env::temp_dir().join(format!(
            "neno-session-{}-{}-{}",
            std::process::id(),
            distro.name(),
            LOGINS.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("id_ed25519");
        let keygen = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .unwrap();
        assert!(keygen.success());
        let public_key = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        host.authorize_key(TEST_USER, public_key.trim()).unwrap();
        host.copy_in(&neno_test_hosts::server_bin(), SERVER, TEST_USER)
            .unwrap();
        Ssh { host, key, dir }
    }

    /// `ssh` running `command` on the Host; `tty` forces a remote PTY.
    pub fn command(&self, tty: bool, command: &str) -> Command {
        let mut ssh = Command::new("ssh");
        ssh.args([
            "-F",
            "/dev/null",
            "-o",
            "BatchMode=yes",
            "-o",
            "IdentitiesOnly=yes",
        ])
        .args([
            "-o",
            "StrictHostKeyChecking=no",
            "-o",
            "UserKnownHostsFile=/dev/null",
        ])
        .args(["-o", "LogLevel=ERROR"])
        .arg("-i")
        .arg(&self.key)
        .args(["-p", &self.host.ssh_addr().port().to_string()]);
        if tty {
            ssh.arg("-tt");
        }
        ssh.arg(format!("{TEST_USER}@127.0.0.1")).arg(command);
        ssh
    }

    /// Runs a command without a PTY, as the bridge's exec channel will.
    pub fn run(&self, command: &str) -> String {
        let mut child = self
            .command(false, command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = Collected::collect(child.stdout.take().unwrap());
        let stderr = Collected::collect(child.stderr.take().unwrap());
        let status = wait_with_timeout(&mut child, &format!("ssh {command}"));
        // The readers may not have read the last bytes yet.
        let deadline = Instant::now() + Duration::from_secs(30);
        while !(stdout.has_ended() && stderr.has_ended()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(status.success(), "{command}: {}", stderr.text());
        stdout.text()
    }

    /// Starts the debug attach command in a remote PTY.
    pub fn attach(&self, session: &str) -> RemoteAttach {
        let mut child = self
            .command(true, &format!("{SERVER} session attach {session}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = Collected::collect(child.stdout.take().unwrap());
        let attach = RemoteAttach {
            stdin: child.stdin.take().unwrap(),
            child,
            output,
        };
        attach.wait_for("the attach banner", |text| text.contains("[attached"));
        attach
    }
}

impl Drop for Ssh {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub struct RemoteAttach {
    child: Child,
    stdin: ChildStdin,
    pub output: Collected,
}

impl RemoteAttach {
    pub fn type_bytes(&mut self, bytes: &[u8]) {
        self.stdin.write_all(bytes).unwrap();
        self.stdin.flush().unwrap();
    }

    pub fn wait_for(&self, what: &str, done: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(&self.output.text()) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}:\n{}",
                self.output.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn wait_for_line(&self, what: &str, matches: impl Fn(&str) -> bool) -> String {
        self.wait_for(what, |_| {
            screen_of(&self.output.bytes()).lines().any(&matches)
        });
        screen_of(&self.output.bytes())
            .lines()
            .find(|line| matches(line))
            .unwrap()
            .to_owned()
    }

    /// The shell's PID, echoed after a marker that is new each time (a
    /// re-attach shows earlier markers again).
    pub fn shell_pid(&mut self) -> String {
        static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let marker = format!("shell-pid-{n}=");
        self.type_bytes(format!("echo {marker}$$\r").as_bytes());
        let line = self.wait_for_line("the shell's PID", |line| {
            line.strip_prefix(&marker)
                .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
        });
        line[marker.len()..].to_owned()
    }

    pub fn detach(mut self) {
        self.type_bytes(&[DETACH_KEY]);
        let status = wait_with_timeout(&mut self.child, "ssh to end after detaching");
        assert!(status.success(), "{status:?}: {}", self.output.text());
        assert!(self.output.text().contains("[detached"));
    }

    /// Waits for the attach command to end by itself, and returns what it
    /// printed.
    pub fn wait_for_end(mut self) -> String {
        let status = wait_with_timeout(&mut self.child, "the attach command to end");
        assert!(status.success(), "{status:?}: {}", self.output.text());
        self.output.text()
    }
}

/// `session list --json`, run over SSH.
pub fn list(ssh: &Ssh) -> Vec<serde_json::Value> {
    let output = ssh.run(&format!("{SERVER} session list --json"));
    match serde_json::from_str(&output) {
        Ok(serde_json::Value::Array(entries)) => entries,
        other => panic!("session list printed {other:?}: {output}"),
    }
}

pub fn wait_with_timeout(child: &mut Child, what: &str) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("timed out waiting for {what}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The screen a remote attach shows, without its banners, which name the
/// Session.
pub fn screen_without_banners(attach: &RemoteAttach) -> String {
    screen_of(&attach.output.bytes())
        .lines()
        .filter(|line| !line.starts_with("[attached"))
        .collect::<Vec<_>>()
        .join("\n")
}
