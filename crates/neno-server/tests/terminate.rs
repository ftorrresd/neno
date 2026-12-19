//! A Session Ends when its shell exits or when it is terminated: everyone
//! attached is told, and its saved state is deleted. Nothing else ends a
//! Session: detached ones are never cleaned up, and a worker that dies takes
//! only its own Session with it.

mod common;

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use common::{Attacher, Sandbox};

fn session_dir(sandbox: &Sandbox, session: &str) -> PathBuf {
    let machines = sandbox.state_home.join("neno/machines");
    let machine = fs::read_dir(&machines).unwrap().next().unwrap().unwrap();
    machine.path().join("sessions").join(session)
}

fn terminate(sandbox: &Sandbox, session: &str) -> std::process::Output {
    sandbox.run(&["session", "terminate", session])
}

/// Runs a command that prints `<label>=<pid>` and returns the PID.
fn start(attacher: &mut Attacher, label: &str, command: &str) -> u32 {
    attacher.type_bytes(format!("{command}\n").as_bytes());
    let prefix = format!("{label}=");
    let line = attacher.wait_for_line(label, |line| {
        line.strip_prefix(&prefix)
            .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
    });
    line[prefix.len()..].parse().unwrap()
}

fn wait_until_gone(pid: u32) {
    common::wait_for(&format!("process {pid} to end"), || {
        (!common::is_running(pid)).then_some(())
    });
}

#[test]
fn terminate_ends_the_shell_and_every_program_in_it() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();
    let background = start(&mut attacher, "bg", "sleep 1000 & echo bg=$!");
    let deaf = start(
        &mut attacher,
        "deaf",
        "(trap '' HUP; exec sleep 1001) & echo deaf=$!",
    );
    let stopped = start(
        &mut attacher,
        "stopped",
        "sleep 1002 & kill -STOP $!; echo stopped=$!",
    );
    let foreground = start(&mut attacher, "fg", "sh -c 'echo fg=$$; exec sleep 1003'");

    let output = terminate(&sandbox, &session);

    assert!(output.status.success(), "{output:?}");
    // By the time the command returns, the Session is gone.
    assert!(sandbox.listed(&session).is_none(), "{:?}", sandbox.list());
    assert!(!session_dir(&sandbox, &session).exists());
    assert!(!sandbox.socket_path(&session).exists());
    for pid in [shell, background, deaf, stopped, foreground] {
        assert!(!common::is_running(pid), "process {pid} survived");
    }
    let status = attacher.wait();
    assert!(status.success(), "{status:?}");
    assert!(
        attacher
            .stderr
            .text()
            .contains(&format!("[Session {session} was terminated]")),
        "{}",
        attacher.stderr.text()
    );
}

/// A program outside the terminal's foreground that the shell doesn't hang
/// up itself (a prompt theme's background worker, a subshell of zsh) is
/// hung up only once the shell is gone, as a closing terminal leaves it:
/// one hung up while the shell still exits can be killed by it halfway
/// through its own exit (zsh's leaves `$HISTFILE.LOCK` behind).
#[test]
fn programs_the_shell_leaves_alone_are_hung_up_once_it_is_gone() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();
    let file = sandbox.root.join("hung-up");
    // A shell that has exited but isn't reaped yet is a zombie: gone.
    let worker = start(
        &mut attacher,
        "worker",
        &format!(
            "(trap 'state=; read -r _ _ state _ </proc/{shell}/stat; \
             if [ \"${{state:-Z}}\" != Z ]; then echo while-the-shell-ran; \
             else echo after-the-shell; fi >{}; exit' HUP; \
             while :; do sleep 0.05; done) & disown; echo worker=$!",
            file.display()
        ),
    );

    let output = terminate(&sandbox, &session);

    assert!(output.status.success(), "{output:?}");
    assert!(!common::is_running(worker), "process {worker} survived");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "after-the-shell\n",
        "hung up while the shell still ran"
    );
}

/// Starts a background job the shell leaves alone (disowned) that, hung
/// up, waits `linger` seconds and then writes `hung-up` to `file`.
fn start_lingering_job(attacher: &mut Attacher, file: &std::path::Path, linger: &str) -> u32 {
    start(
        attacher,
        "job",
        &format!(
            "(trap 'sleep {linger}; echo hung-up >{}; exit' HUP; \
             while :; do sleep 0.05; done) & disown; echo job=$!",
            file.display()
        ),
    )
}

/// A shell that ignores the hang-up never exits by itself: its other
/// programs still get one, and time to act on it, before they are killed.
#[test]
fn programs_are_hung_up_even_when_the_shell_ignores_the_hang_up() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();
    let file = sandbox.root.join("hung-up");
    let job = start_lingering_job(&mut attacher, &file, "0.2");
    start(&mut attacher, "deaf", "trap '' HUP; echo deaf=$$");

    let output = terminate(&sandbox, &session);

    assert!(output.status.success(), "{output:?}");
    for pid in [shell, job] {
        assert!(!common::is_running(pid), "process {pid} survived");
    }
    assert_eq!(
        fs::read_to_string(&file).ok().as_deref(),
        Some("hung-up\n"),
        "the job was killed without a hang-up, or no time to act on it"
    );
}

/// A shell that takes most of the grace period to exit doesn't leave its
/// other programs without one of their own.
#[test]
fn a_slow_shell_leaves_its_programs_time_after_their_hang_up() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    let shell = attacher.shell_pid();
    let file = sandbox.root.join("hung-up");
    let job = start_lingering_job(&mut attacher, &file, "0.3");
    // 1.9 s of a 2 s grace period, in a busy loop rather than `sleep`,
    // whose process a hang-up of the rest would cut short.
    start(
        &mut attacher,
        "slow",
        "trap 'from=${EPOCHREALTIME/./}; \
         while ((${EPOCHREALTIME/./} - from < 1900000)); do :; done; exit' HUP; \
         echo slow=$$",
    );

    let output = terminate(&sandbox, &session);

    assert!(output.status.success(), "{output:?}");
    for pid in [shell, job] {
        assert!(!common::is_running(pid), "process {pid} survived");
    }
    assert_eq!(
        fs::read_to_string(&file).ok().as_deref(),
        Some("hung-up\n"),
        "the job had no time after its hang-up"
    );
}

#[test]
fn when_the_shell_exits_the_session_is_ended_and_its_state_directory_deleted() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let dir = session_dir(&sandbox, &session);
    assert!(dir.is_dir());
    let mut attacher = sandbox.attach(&session);
    attacher.shell_pid();

    attacher.type_bytes(b"exit 7\n");

    assert!(attacher.wait().success());
    assert!(
        attacher.stderr.text().contains(&format!(
            "[Session {session} ended: its shell exited with status 7]"
        )),
        "{}",
        attacher.stderr.text()
    );
    // The attacher heard of the end only once the state was gone.
    assert!(!dir.exists(), "the state directory is deleted");
    assert!(sandbox.listed(&session).is_none());
}

#[test]
fn terminating_a_session_whose_worker_is_gone_deletes_its_saved_state() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let worker = sandbox.worker_pid(&session).unwrap();
    common::kill(worker, "KILL");
    wait_until_gone(worker);
    assert_eq!(sandbox.listed(&session).unwrap()["state"], "interrupted");

    let output = terminate(&sandbox, &session);

    assert!(output.status.success(), "{output:?}");
    assert!(!session_dir(&sandbox, &session).exists());
    assert!(sandbox.list().is_empty());
}

#[test]
fn terminating_a_session_that_does_not_exist_fails() {
    let sandbox = Sandbox::new();

    let output = terminate(&sandbox, "0123456789abcdef");

    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("no Session"),
        "{output:?}"
    );
}

#[test]
fn detached_sessions_are_never_cleaned_up() {
    let sandbox = Sandbox::new();
    // Never attached.
    let untouched = sandbox.create_session();
    // Attached once, then detached.
    let detached = sandbox.create_session();
    let mut attacher = sandbox.attach(&detached);
    let detached_shell = attacher.shell_pid();
    assert!(attacher.detach().success());
    // Interrupted: its worker was killed, so it keeps its saved state.
    let interrupted = sandbox.create_session();
    let worker = sandbox.worker_pid(&interrupted).unwrap();
    common::kill(worker, "KILL");
    wait_until_gone(worker);

    // Time passes, and other Sessions come and go.
    thread::sleep(Duration::from_secs(3));
    let ended = sandbox.create_session();
    let mut attacher = sandbox.attach(&ended);
    attacher.shell_pid();
    attacher.type_bytes(b"exit\n");
    attacher.wait();
    let terminated = sandbox.create_session();
    assert!(terminate(&sandbox, &terminated).status.success());

    let states: Vec<(String, String)> = sandbox
        .list()
        .iter()
        .map(|entry| {
            (
                entry["session_id"].as_str().unwrap().to_owned(),
                entry["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let mut expected = vec![
        (untouched.clone(), "running".to_owned()),
        (detached.clone(), "running".to_owned()),
        (interrupted.clone(), "interrupted".to_owned()),
    ];
    expected.sort();
    let mut states_sorted = states.clone();
    states_sorted.sort();
    assert_eq!(states_sorted, expected);
    for session in [&untouched, &detached, &interrupted] {
        assert!(session_dir(&sandbox, session).is_dir(), "{session}");
    }
    let mut again = sandbox.attach(&detached);
    assert_eq!(again.shell_pid(), detached_shell);
}

/// How many times the worker's event loop thread has woken up.
fn wake_ups(worker: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{worker}/task/{worker}/status")).unwrap();
    status
        .lines()
        .filter(|line| line.contains("ctxt_switches:"))
        .map(|line| {
            line.split_whitespace()
                .last()
                .unwrap()
                .parse::<u64>()
                .unwrap()
        })
        .sum()
}

/// A detached, idle worker arms no timer at all, so nothing ever wakes it
/// to clean its Session up: once its saved screen is synced and
/// snapshotted it sleeps until something happens.
#[test]
fn a_detached_idle_worker_never_wakes_up() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session_with(|command| {
        command.args(["--snapshot-interval-ms", "300"]);
    });
    let worker = sandbox.worker_pid(&session).unwrap();
    let mut attacher = sandbox.attach(&session);
    attacher.type_bytes(b"echo idle-$((6*7))\n");
    attacher.wait_for_line("the output", |line| line.contains("idle-42"));
    assert!(attacher.detach().success());
    // The journal's sync (1 s) and the snapshot (0.3 s) are behind it.
    thread::sleep(Duration::from_secs(2));

    let before = wake_ups(worker);
    thread::sleep(Duration::from_secs(4));
    assert_eq!(wake_ups(worker), before, "the detached worker slept");
    assert!(sandbox.listed(&session).is_some());
}

#[test]
fn killing_one_worker_leaves_every_other_session_running() {
    let sandbox = Sandbox::new();
    let sessions: Vec<String> = (0..3).map(|_| sandbox.create_session()).collect();
    let shells: Vec<u32> = sessions
        .iter()
        .map(|session| {
            let mut attacher = sandbox.attach(session);
            let shell = attacher.shell_pid();
            assert!(attacher.detach().success());
            shell
        })
        .collect();

    let victim = sandbox.worker_pid(&sessions[1]).unwrap();
    common::kill(victim, "KILL");
    wait_until_gone(victim);
    // Its shell lost its terminal and hung up.
    wait_until_gone(shells[1]);

    for (i, session) in sessions.iter().enumerate() {
        let entry = sandbox.listed(session).unwrap();
        let expected = if i == 1 { "interrupted" } else { "running" };
        assert_eq!(entry["state"], expected, "{entry}");
    }
    for i in [0, 2] {
        assert!(common::is_running(shells[i]));
        let mut attacher = sandbox.attach(&sessions[i]);
        assert_eq!(attacher.shell_pid(), shells[i]);
    }
}
