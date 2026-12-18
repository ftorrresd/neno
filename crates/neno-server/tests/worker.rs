//! The worker process: detached from whoever created it, starting the login
//! shell from a scrubbed environment, and keeping its files private.

mod common;

use std::fs;
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::{Collected, Sandbox, stat_field};

#[test]
fn creating_a_session_returns_without_the_worker_holding_the_creators_streams() {
    let sandbox = Sandbox::new();
    // Like an SSH exec channel: stdout and stderr are pipes, and the shell
    // leaks two more descriptors (3 and 4) onto the same pipes.
    let mut creator = sandbox
        .shell("exec \"$NENO_SERVER\" session create 3>&1 4>&2")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = Collected::collect(creator.stdout.take().unwrap());
    let stderr = Collected::collect(creator.stderr.take().unwrap());

    let status = creator.wait().unwrap();
    assert!(status.success(), "{}", stderr.text());

    // Both pipes end once the creator has exited: the worker kept neither
    // its standard streams nor the leaked descriptors.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(stdout.has_ended() && stderr.has_ended()) {
        assert!(
            Instant::now() < deadline,
            "the worker still holds the creator's pipes"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // Read only now: the collecting thread may not have read the ID yet
    // when the creator exits.
    let session = stdout.text().trim().to_owned();
    sandbox.track(&session);
    assert!(sandbox.worker_pid(&session).is_some(), "the worker runs");
}

#[test]
fn the_worker_leads_its_own_session_with_no_terminal_and_quiet_streams() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let worker = sandbox.worker_pid(&session).expect("the worker runs");

    assert_eq!(
        stat_field(worker, 6),
        worker.to_string(),
        "session ID is its own PID"
    );
    assert_eq!(stat_field(worker, 7), "0", "no controlling terminal");
    for fd in [0, 1] {
        let target = fs::read_link(format!("/proc/{worker}/fd/{fd}")).unwrap();
        assert_eq!(target.to_str(), Some("/dev/null"), "fd {fd}");
    }
    let stderr = fs::metadata(format!("/proc/{worker}/fd/2")).unwrap();
    assert!(stderr.is_file(), "stderr goes to a log file");
}

#[test]
fn the_shell_is_a_login_shell_started_from_a_scrubbed_environment() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session_with(|command| {
        command
            .env("SSH_AUTH_SOCK", "/tmp/ssh-agent.sock")
            .env("LC_ALL", "fr_FR.UTF-8")
            .env("LANG", "fr_FR.UTF-8")
            .env("TERM", "dumb")
            .env("SOMETHING_ELSE", "1");
    });

    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();

    let cmdline = fs::read(format!("/proc/{shell}/cmdline")).unwrap();
    // bash also gets neno's shell integration (see shell_integration.rs).
    assert_eq!(cmdline, b"-bash\0--posix\0", "argv[0] marks a login shell");
    let cwd = fs::read_link(format!("/proc/{shell}/cwd")).unwrap();
    assert_eq!(cwd, sandbox.home);

    // The environment the shell was started with, before any profile ran.
    let environ = fs::read(format!("/proc/{shell}/environ")).unwrap();
    let mut env: Vec<(String, String)> = environ
        .split(|&b| b == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let entry = String::from_utf8_lossy(entry);
            let (name, value) = entry.split_once('=').unwrap();
            (name.to_owned(), value.to_owned())
        })
        .collect();
    env.sort();
    // ENV names neno's bash integration (see shell_integration.rs).
    env.retain(|(name, _)| name != "ENV");
    let user = std::env::var("USER").unwrap();
    let release_id = env
        .iter()
        .find(|(name, _)| name == "NENO_RELEASE_ID")
        .map(|(_, value)| value.clone())
        .unwrap_or_default();
    assert!(
        release_id.starts_with(env!("CARGO_PKG_VERSION")),
        "{release_id:?}"
    );
    let expected = [
        ("COLORTERM", "truecolor"),
        ("HOME", sandbox.home.to_str().unwrap()),
        ("LANG", "C.UTF-8"),
        ("LOGNAME", &user),
        ("NENO_RELEASE_ID", &release_id),
        ("NENO_SESSION_ID", &session),
        (
            "PATH",
            "/usr/local/bin:/usr/bin:/bin:/usr/local/sbin:/usr/sbin:/sbin",
        ),
        ("SHELL", "/bin/bash"),
        ("TERM", "xterm-256color"),
        ("USER", &user),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()));
    assert_eq!(env, expected);
}

#[test]
fn programs_in_the_session_start_with_no_signals_ignored() {
    let sandbox = Sandbox::new();
    // Created the way `nohup` would: with hangups and more ignored.
    let output = sandbox
        .shell("trap '' HUP INT QUIT TERM USR1; exec \"$NENO_SERVER\" session create")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let session = String::from_utf8(output.stdout).unwrap().trim().to_owned();
    sandbox.track(&session);
    let mut attacher = sandbox.attach(&session);

    // grep is a child of the shell, so it starts with whatever was ignored
    // before the shell started.
    attacher.type_bytes(b"grep SigIgn /proc/self/status\n");

    let line = attacher.wait_for_line("grep's ignored signals", |line| line.starts_with("SigIgn:"));
    let ignored = u64::from_str_radix(line["SigIgn:".len()..].trim(), 16).unwrap();
    // Signals 1-31. The C library reserves 32-34 for itself; its
    // posix_spawn marks them ignored, and it installs its own handlers
    // whenever it needs them.
    assert_eq!(ignored & 0x7fff_ffff, 0, "ignored signals: {ignored:#x}");
}
