//! Runs `neno-server` in a sandbox: its own home, XDG directories and runtime
//! directory under `/tmp`, so tests never touch the real user's Sessions.

#![allow(dead_code)]

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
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
    workers: Mutex<Vec<u32>>,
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
            workers: Mutex::new(Vec::new()),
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

    /// `neno-server` with the sandbox's environment and nothing else, like a
    /// fresh SSH login.
    pub fn server(&self) -> Command {
        let mut command = Command::new(server_bin());
        let user = std::env::var("USER").unwrap_or_else(|_| "neno".to_owned());
        command
            .env_clear()
            .env("HOME", &self.home)
            .env("USER", &user)
            .env("LOGNAME", &user)
            .env("SHELL", "/bin/bash")
            .env("PATH", "/usr/bin:/bin")
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .env("XDG_STATE_HOME", &self.state_home)
            .env("XDG_CACHE_HOME", &self.cache_home);
        command
    }

    /// Runs `neno-server session create` and returns the new Session's ID.
    pub fn create_session(&self) -> String {
        let output = self
            .server()
            .args(["session", "create"])
            .output()
            .expect("run neno-server session create");
        assert!(output.status.success(), "session create failed: {output:?}");
        let id = String::from_utf8(output.stdout).unwrap().trim().to_owned();
        assert!(!id.is_empty(), "session create printed no ID");
        if let Some(pid) = self.worker_pid(&id) {
            self.workers.lock().unwrap().push(pid);
        }
        id
    }

    /// Where the Session's worker listens: `$XDG_RUNTIME_DIR/neno/<id>.sock`.
    pub fn socket_path(&self, session: &str) -> PathBuf {
        self.runtime_dir
            .join("neno")
            .join(format!("{session}.sock"))
    }

    /// The PID of the process listening on the Session's socket.
    pub fn worker_pid(&self, session: &str) -> Option<u32> {
        let stream = UnixStream::connect(self.socket_path(session)).ok()?;
        let cred = rustix::net::sockopt::socket_peercred(&stream).ok()?;
        Some(cred.pid.as_raw_nonzero().get() as u32)
    }

    /// Starts `neno-server session attach <id>` with pipes for its standard
    /// streams.
    pub fn attach(&self, session: &str) -> Attacher {
        let mut command = self.server();
        command.args(["session", "attach", session]);
        Attacher::spawn(command)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        for pid in self.workers.lock().unwrap().iter() {
            // Only kill it if it is still a neno-server worker.
            let cmdline = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            if cmdline.windows(6).any(|w| w == b"worker") {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status();
            }
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Collects everything a reader produces, in the background.
#[derive(Clone, Default)]
pub struct Collected(Arc<Mutex<Vec<u8>>>);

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
        });
        collected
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
    let mut terminal = neno_vt::Terminal::new(80, 24).unwrap();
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
    pub fn shell_pid(&mut self) -> u32 {
        self.type_bytes(b"echo shell-pid=$$\n");
        let line = self.wait_for_line("the shell's PID", |line| {
            line.strip_prefix("shell-pid=")
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        });
        line["shell-pid=".len()..].parse().unwrap()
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
