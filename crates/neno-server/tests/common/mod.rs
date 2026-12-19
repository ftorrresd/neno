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
    /// Variables added to [`Sandbox::env`]: the test-only boot ID and
    /// machine ID overrides.
    overrides: Mutex<Vec<(&'static str, OsString)>>,
    /// How many times [`Sandbox::reboot`] ran.
    boots: AtomicUsize,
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
            overrides: Mutex::new(Vec::new()),
            boots: AtomicUsize::new(1),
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

    /// A sandbox whose neno-server reads the boot ID `boot-1` instead of the
    /// kernel's, so that [`Sandbox::reboot`] can change it.
    pub fn booted() -> Sandbox {
        let sandbox = Sandbox::new();
        sandbox.set_boot_id("boot-1");
        sandbox
    }

    /// Makes neno-server read `id` as the kernel's boot ID (test-only
    /// override).
    pub fn set_boot_id(&self, id: &str) {
        self.set_override(BOOT_ID_OVERRIDE, id);
    }

    /// Makes neno-server read `id` as this machine's ID (test-only
    /// override): two machine IDs on one sandbox are two machines sharing
    /// a home directory.
    pub fn set_machine_id(&self, id: &str) {
        self.set_override(MACHINE_ID_OVERRIDE, id);
    }

    /// Makes the command runner wait `ms` milliseconds instead of 30 s for
    /// a prompt that is ready for typing (test-only override).
    pub fn set_prompt_timeout(&self, ms: u64) {
        self.set_override(PROMPT_TIMEOUT_OVERRIDE, &ms.to_string());
    }

    fn set_override(&self, name: &'static str, value: &str) {
        let mut overrides = self.overrides.lock().unwrap();
        overrides.retain(|(existing, _)| *existing != name);
        overrides.push((name, value.into()));
    }

    /// Simulates a reboot of the Host: every process of every Session this
    /// sandbox tracks (worker, shell and programs) is killed at once with
    /// no warning, the runtime directory's sockets are gone, and
    /// neno-server sees a new boot ID. Returns the new boot ID.
    pub fn reboot(&self) -> String {
        let mut doomed = Vec::new();
        for session in self.sessions.lock().unwrap().iter() {
            if let Some(worker) = worker_pid(session) {
                doomed.push(worker);
            }
            if let Some(shell) = self.shell_pid_of(session) {
                doomed.extend(session_members(shell));
            }
        }
        for &pid in &doomed {
            if let Some(pid) = rustix::process::Pid::from_raw(pid as i32) {
                // Some are gone already: their worker went first.
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            }
        }
        wait_for("every process of the Sessions to die", || {
            doomed.iter().all(|&pid| !is_running(pid)).then_some(())
        });
        let _ = fs::remove_dir_all(self.runtime_dir.join("neno"));
        let uid = rustix::process::getuid().as_raw();
        for session in self.sessions.lock().unwrap().iter() {
            let _ = fs::remove_file(format!("/tmp/neno-{uid}/{session}.sock"));
        }
        let boot = self.boots.fetch_add(1, Ordering::Relaxed) + 1;
        let boot_id = format!("boot-{boot}");
        self.set_boot_id(&boot_id);
        boot_id
    }

    /// The Session's state directory, on whichever machine has it.
    pub fn session_dir(&self, session: &str) -> Option<PathBuf> {
        let machines = fs::read_dir(self.state_home.join("neno/machines")).ok()?;
        machines
            .filter_map(Result::ok)
            .map(|machine| machine.path().join("sessions").join(session))
            .find(|dir| dir.is_dir())
    }

    /// The Session's record, `session.json`.
    pub fn record(&self, session: &str) -> Option<serde_json::Value> {
        let bytes = fs::read(self.session_dir(session)?.join("session.json")).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// The PID of the Session's shell, as its record names it.
    pub fn shell_pid_of(&self, session: &str) -> Option<u32> {
        self.record(session)?["shell"]["pid"]
            .as_u64()
            .map(|pid| pid as u32)
    }

    /// The environment of a fresh SSH login to the sandbox.
    pub fn env(&self) -> Vec<(&'static str, OsString)> {
        let user = std::env::var("USER").unwrap_or_else(|_| "neno".to_owned());
        let overrides = self.overrides.lock().unwrap().clone();
        let mut env = vec![
            ("HOME", self.home.clone().into()),
            ("USER", user.clone().into()),
            ("LOGNAME", user.into()),
            ("SHELL", self.shell.lock().unwrap().clone()),
            ("PATH", "/usr/bin:/bin".into()),
            ("XDG_RUNTIME_DIR", self.runtime_dir.clone().into()),
            ("XDG_STATE_HOME", self.state_home.clone().into()),
            ("XDG_CACHE_HOME", self.cache_home.clone().into()),
        ];
        env.extend(overrides);
        env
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
        // The Sessions the test created itself, and any it had a bridge or
        // a Recipe create: every Session directory in the sandbox.
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Ok(machines) = fs::read_dir(self.state_home.join("neno/machines")) {
            for machine in machines.filter_map(Result::ok) {
                if let Ok(dirs) = fs::read_dir(machine.path().join("sessions")) {
                    sessions.extend(
                        dirs.filter_map(Result::ok)
                            .filter_map(|dir| dir.file_name().into_string().ok()),
                    );
                }
            }
        }
        for session in &sessions {
            if let Some(pid) = worker_pid(session) {
                kill(pid, "KILL");
            }
            // Sockets that fell back to the shared private directory.
            let _ = fs::remove_file(format!("/tmp/neno-{uid}/{session}.sock"));
        }
        // A test may have left the root read-only.
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.root, fs::Permissions::from_mode(0o700));
        // A worker killed just now may still be writing its last file.
        for _ in 0..20 {
            if fs::remove_dir_all(&self.root).is_ok() || !self.root.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// The test-only variable that replaces the kernel's boot ID.
pub const BOOT_ID_OVERRIDE: &str = "NENO_TEST_BOOT_ID";

/// The test-only variable that replaces the machine ID.
pub const MACHINE_ID_OVERRIDE: &str = "NENO_TEST_MACHINE_ID";

/// The variable that replaces the command runner's prompt timeout, in
/// milliseconds (`worker::runner::PROMPT_TIMEOUT_OVERRIDE`).
pub const PROMPT_TIMEOUT_OVERRIDE: &str = "NENO_TEST_PROMPT_TIMEOUT_MS";

/// Every live process in the session (`setsid`) led by `leader`, the
/// leader included.
pub fn session_members(leader: u32) -> Vec<u32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&pid| {
            fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rfind(')').is_some_and(|end| {
                    stat[end + 1..].split_whitespace().nth(3) == Some(&leader.to_string())
                })
            })
        })
        .collect()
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
    terminal.text_with_scrollback().unwrap()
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

/// Writes an executable file through a child process, so that no file
/// descriptor open for writing it is ever in this process: another test
/// thread forking meanwhile would carry one into its child, and running
/// the file would then fail with "Text file busy" (ETXTBSY).
#[allow(dead_code)]
pub fn write_executable(path: &Path, contents: &[u8]) {
    use std::io::Write as _;
    let mut child = Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("run sh");
    child.stdin.take().unwrap().write_all(contents).unwrap();
    assert!(child.wait().unwrap().success(), "writing {path:?} failed");
}

/// Copies an executable file the same way as [`write_executable`].
#[allow(dead_code)]
pub fn copy_executable(from: &Path, to: &Path) {
    let status = Command::new("cp")
        .arg(from)
        .arg(to)
        .status()
        .expect("run cp");
    assert!(status.success(), "copying {from:?} to {to:?} failed");
}

/// Waits (up to [`TIMEOUT`]) until no bridge, transfer channel or mux of
/// the sandbox whose home is `home` runs: a mux's channels outlive it for
/// a moment, and would write into the sandbox after it was deleted.
#[allow(dead_code)]
pub fn wait_for_channels_to_end(home: &Path) {
    let marker = format!("HOME={}\0", home.display());
    let running = || -> bool {
        let Ok(entries) = fs::read_dir("/proc") else {
            return false;
        };
        entries.filter_map(Result::ok).any(|entry| {
            let path = entry.path();
            let Ok(cmdline) = fs::read(path.join("cmdline")) else {
                return false;
            };
            let args: Vec<&[u8]> = cmdline.split(|&b| b == 0).collect();
            let channel = matches!(args.get(1), Some(&(b"bridge" | b"transfer" | b"mux")));
            channel
                && fs::read(path.join("environ"))
                    .is_ok_and(|env| env.windows(marker.len()).any(|w| w == marker.as_bytes()))
        })
    };
    let deadline = Instant::now() + TIMEOUT;
    while running() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
}
