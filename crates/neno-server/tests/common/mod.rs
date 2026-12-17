//! Runs `neno-server` in a sandbox: its own home, XDG directories and runtime
//! directory under `/tmp`, so tests never touch the real user's Sessions.

#![allow(dead_code)]

pub mod bash;
pub mod ssh;
pub mod tty;
pub mod zsh;

use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How long a test waits for anything to show up.
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// The byte the debug attach command treats as "detach": Ctrl+\.
pub const DETACH_KEY: u8 = 0x1c;

pub fn server_bin() -> &'static str {
    env!("CARGO_BIN_EXE_neno-server")
}

/// A private home and set of XDG directories.
pub struct Sandbox {
    pub root: PathBuf,
    pub home: PathBuf,
    pub runtime_dir: PathBuf,
    pub state_home: PathBuf,
    pub cache_home: PathBuf,
    sessions: Mutex<Vec<String>>,
    shell: Mutex<OsString>,
}

impl Sandbox {
    pub fn new() -> Sandbox {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        // Short, so socket paths stay well under the 108-byte limit.
        let root = PathBuf::from(format!("/tmp/neno-t{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let sandbox = Sandbox {
            home: root.join("home"),
            runtime_dir: root.join("run"),
            state_home: root.join("state"),
            cache_home: root.join("cache"),
            root,
            sessions: Mutex::new(Vec::new()),
            shell: Mutex::new("/bin/bash".into()),
        };
        fs::create_dir_all(&sandbox.home).unwrap();
        fs::create_dir_all(&sandbox.runtime_dir).unwrap();
        // A predictable prompt, after the system profile.
        fs::write(
            sandbox.home.join(".bash_profile"),
            "PS1='$ '\nunset PROMPT_COMMAND\n",
        )
        .unwrap();
        sandbox
    }

    /// The environment of a fresh SSH login to the sandbox.
    pub fn env(&self) -> Vec<(&'static str, OsString)> {
        let user = std::env::var("USER").unwrap_or_else(|_| "neno".to_owned());
        vec![
            ("HOME", self.home.clone().into()),
            ("USER", user.clone().into()),
            ("LOGNAME", user.into()),
            ("SHELL", self.shell.lock().unwrap().clone()),
            ("PATH", "/usr/bin:/bin".into()),
            ("XDG_RUNTIME_DIR", self.runtime_dir.clone().into()),
            ("XDG_STATE_HOME", self.state_home.clone().into()),
            ("XDG_CACHE_HOME", self.cache_home.clone().into()),
        ]
    }

    /// Makes `shell` the login shell (`$SHELL`) of later logins; bash
    /// until then.
    pub fn set_shell(&self, shell: &Path) {
        *self.shell.lock().unwrap() = shell.into();
    }

    /// `neno-server` with the sandbox's environment and nothing else.
    pub fn server(&self) -> Command {
        let mut command = Command::new(server_bin());
        command.env_clear().envs(self.env());
        command
    }

    /// `/bin/sh -c <script>` with the sandbox's environment, and the server
    /// binary in `$NENO_SERVER`.
    pub fn shell(&self, script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .env_clear()
            .envs(self.env())
            .env("NENO_SERVER", server_bin());
        command
    }

    /// Runs `neno-server session create` and returns the new Session's ID.
    pub fn create_session(&self) -> String {
        self.create_session_with(|_| {})
    }

    /// Runs `neno-server session create`, after `adjust` changes the
    /// command, and returns the new Session's ID.
    pub fn create_session_with(&self, adjust: impl FnOnce(&mut Command)) -> String {
        let mut command = self.server();
        command.args(["session", "create"]);
        adjust(&mut command);
        let output = command.output().expect("run neno-server session create");
        assert!(output.status.success(), "session create failed: {output:?}");
        let id = String::from_utf8(output.stdout).unwrap().trim().to_owned();
        assert!(!id.is_empty(), "session create printed no ID");
        self.track(&id);
        id
    }

    /// Remembers a Session so dropping the sandbox kills its worker.
    pub fn track(&self, session: &str) {
        self.sessions.lock().unwrap().push(session.to_owned());
    }

    /// Where the Session's worker listens: `$XDG_RUNTIME_DIR/neno/<id>.sock`.
    pub fn socket_path(&self, session: &str) -> PathBuf {
        self.runtime_dir
            .join("neno")
            .join(format!("{session}.sock"))
    }

    /// The PID of the process listening on the Session's socket.
    pub fn socket_owner(&self, session: &str) -> Option<u32> {
        let stream = UnixStream::connect(self.socket_path(session)).ok()?;
        let cred = rustix::net::sockopt::socket_peercred(&stream).ok()?;
        Some(cred.pid.as_raw_nonzero().get() as u32)
    }

    /// The PID of the Session's worker: the `neno-server worker --session
    /// <id>` process.
    pub fn worker_pid(&self, session: &str) -> Option<u32> {
        worker_pid(session)
    }

    /// Starts `neno-server session attach <id>` with pipes for its standard
    /// streams.
    pub fn attach(&self, session: &str) -> Attacher {
        let mut command = self.server();
        command.args(["session", "attach", session]);
        Attacher::spawn(command)
    }

    /// Runs `neno-server session list --json` and returns its entries.
    pub fn list(&self) -> Vec<serde_json::Value> {
        let output = self
            .server()
            .args(["session", "list", "--json"])
            .output()
            .unwrap();
        assert!(output.status.success(), "session list failed: {output:?}");
        match serde_json::from_slice(&output.stdout) {
            Ok(serde_json::Value::Array(entries)) => entries,
            other => panic!("session list printed {other:?}: {output:?}"),
        }
    }

    /// The `session list --json` entry of one Session, if it is listed.
    pub fn listed(&self, session: &str) -> Option<serde_json::Value> {
        self.list()
            .into_iter()
            .find(|entry| entry["session_id"] == session)
    }

    /// Runs `neno-server <args>` to completion.
    pub fn run(&self, args: &[&str]) -> std::process::Output {
        self.server().args(args).output().unwrap()
    }

    /// The state directory of one of this sandbox's Sessions.
    pub fn session_dir(&self, session: &str) -> PathBuf {
        let machines = self.state_home.join("neno/machines");
        let machine = fs::read_dir(&machines)
            .unwrap()
            .next()
            .expect("a machine directory")
            .unwrap()
            .path();
        machine.join("sessions").join(session)
    }

    /// What `session list` knows about the Session's prompt: the number of
    /// prompts reported so far, and the exit status the last one reported.
    pub fn prompt_report(&self, session: &str) -> Option<(u64, i64)> {
        let listed = self.listed(session)?;
        let prompt = &listed["prompt"];
        Some((prompt["prompts"].as_u64()?, prompt["exit_status"].as_i64()?))
    }

    /// Waits until the Session has reported more than `after` prompts, and
    /// returns the latest report and the Session's listed directory.
    pub fn next_prompt(&self, session: &str, after: u64) -> ((u64, i64), String) {
        wait_for("a prompt report", || {
            let report = self
                .prompt_report(session)
                .filter(|&(prompts, _)| prompts > after)?;
            let cwd = self.listed(session)?["cwd"].as_str()?.to_owned();
            Some((report, cwd))
        })
    }

    /// Types each command and waits for the prompt that follows it.
    pub fn run_commands(&self, session: &str, attacher: &mut Attacher, commands: &[&str]) {
        let (mut prompts, _) = self.next_prompt(session, 0).0;
        for command in commands {
            attacher.type_bytes(format!("{command}\n").as_bytes());
            prompts = self.next_prompt(session, prompts).0.0;
        }
    }
}

/// A NUL-separated `/proc/<pid>/<file>`, as a list.
pub fn proc_list(pid: u32, file: &str) -> Vec<String> {
    let bytes = fs::read(format!("/proc/{pid}/{file}")).unwrap();
    bytes
        .split(|&b| b == 0)
        .filter(|item| !item.is_empty())
        .map(|item| String::from_utf8_lossy(item).into_owned())
        .collect()
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let uid = rustix::process::getuid().as_raw();
        for session in self.sessions.lock().unwrap().iter() {
            if let Some(pid) = worker_pid(session) {
                kill(pid, "KILL");
            }
            // Sockets that fell back to the shared private directory.
            let _ = fs::remove_file(format!("/tmp/neno-{uid}/{session}.sock"));
        }
        // A test may have left the root read-only.
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.root, fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Finds the `neno-server worker --session <session>` process.
pub fn worker_pid(session: &str) -> Option<u32> {
    let wanted = ["worker", "--session", session];
    fs::read_dir("/proc").ok()?.find_map(|entry| {
        let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
        let cmdline = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let args: Vec<&[u8]> = cmdline.split(|&b| b == 0).collect();
        let matches = args.len() >= 4
            && args[1..4]
                .iter()
                .zip(wanted)
                .all(|(arg, want)| *arg == want.as_bytes());
        matches.then_some(pid)
    })
}

/// Sends a signal with `kill(1)`.
pub fn kill(pid: u32, signal: &str) {
    let _ = Command::new("kill")
        .arg(format!("-{signal}"))
        .arg(pid.to_string())
        .status();
}

/// Whether a process exists (and isn't a zombie).
pub fn is_running(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            let state = stat[stat.rfind(')')? + 1..].split_whitespace().next()?;
            Some(state != "Z" && state != "X")
        })
        .unwrap_or(false)
}

/// Fields of `/proc/<pid>/stat`, numbered as in proc(5) (field 3 is the
/// state).
pub fn stat_field(pid: u32, field: usize) -> String {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let after_comm = &stat[stat.rfind(')').unwrap() + 1..];
    after_comm
        .split_whitespace()
        .nth(field - 3)
        .unwrap()
        .to_owned()
}

/// Collects everything a reader produces, in the background.
#[derive(Clone, Default)]
pub struct Collected(Arc<Mutex<Vec<u8>>>, Arc<AtomicBool>);

impl Collected {
    pub fn collect(mut reader: impl Read + Send + 'static) -> Collected {
        let collected = Collected::default();
        let sink = collected.clone();
        thread::spawn(move || {
            let mut buf = [0; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => sink.0.lock().unwrap().extend_from_slice(&buf[..n]),
                }
            }
            sink.1.store(true, Ordering::SeqCst);
        });
        collected
    }

    /// Whether the stream has ended: every writer closed it.
    pub fn has_ended(&self) -> bool {
        self.1.load(Ordering::SeqCst)
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes()).into_owned()
    }
}

/// The screen an 80×24 terminal shows after these bytes.
pub fn screen_of(bytes: &[u8]) -> String {
    screen_of_size(bytes, 80, 24)
}

/// The screen a `cols`×`rows` terminal shows after these bytes.
pub fn screen_of_size(bytes: &[u8], cols: u16, rows: u16) -> String {
    let mut terminal = neno_vt::Terminal::new(cols, rows).unwrap();
    terminal.write(bytes);
    terminal.screen_text().unwrap()
}

/// Polls `check` until it returns `Some`, or panics after [`TIMEOUT`].
pub fn wait_for<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(value) = check() {
            return value;
        }
        if Instant::now() > deadline {
            panic!("timed out waiting for {what}");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// A running debug attach command.
pub struct Attacher {
    pub child: Child,
    stdin: Option<ChildStdin>,
    pub stdout: Collected,
    pub stderr: Collected,
}

impl Attacher {
    pub fn spawn(mut command: Command) -> Attacher {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run neno-server session attach");
        let stdout = Collected::collect(child.stdout.take().unwrap());
        let stderr = Collected::collect(child.stderr.take().unwrap());
        Attacher {
            stdin: child.stdin.take(),
            child,
            stdout,
            stderr,
        }
    }

    pub fn type_bytes(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        stdin.write_all(bytes).unwrap();
        stdin.flush().unwrap();
    }

    pub fn screen(&self) -> String {
        screen_of(&self.stdout.bytes())
    }

    /// Waits until a line of the screen matches, and returns it.
    pub fn wait_for_line(&self, what: &str, matches: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let screen = self.screen();
            if let Some(line) = screen.lines().find(|line| matches(line)) {
                return line.to_owned();
            }
            if Instant::now() > deadline {
                panic!(
                    "timed out waiting for {what}; the screen:\n{screen}\nstderr: {}",
                    self.stderr.text()
                );
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Runs `echo` of a marker followed by `$$`, and returns the shell's PID.
    /// The marker is new each time, so a line from an earlier call (which a
    /// re-attach shows again) doesn't count.
    pub fn shell_pid(&mut self) -> u32 {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let marker = format!("shell-pid-{}=", CALLS.fetch_add(1, Ordering::Relaxed));
        self.type_bytes(format!("echo {marker}$$\n").as_bytes());
        let line = self.wait_for_line("the shell's PID", |line| {
            line.strip_prefix(&marker)
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        });
        line[marker.len()..].parse().unwrap()
    }

    /// Waits for the command to exit.
    pub fn wait(&mut self) -> ExitStatus {
        wait_for("the attach command to exit", || {
            self.child.try_wait().unwrap()
        })
    }

    /// Presses the detach key and waits for the command to exit.
    pub fn detach(mut self) -> ExitStatus {
        self.type_bytes(&[DETACH_KEY]);
        self.wait()
    }
}

impl Drop for Attacher {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn is_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket())
}
