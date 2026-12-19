//! On every container Host, over real SSH: create a Session from one SSH
//! login, attach from another, run `echo hi` and see it, detach, and find
//! the same shell still running from a third login. Then name it, list it,
//! and terminate it while it is attached and running a background job. And
//! a program started in a detached Session gets answers to its terminal
//! queries. And Control moves between two logins attached at once. And the
//! Host's own bash, with neno's shell integration, starts up and draws its
//! prompts as a plain login bash does, and reports them; with a profile
//! that shares history (`history -a; history -n`) it leaves the history
//! file as plain bash does. And a Session's
//! saved screen can be exported once its worker was killed. And after a
//! simulated reboot, attaching Recovers a Session with its screen, working
//! directory and history. And a Local Host Session's bash keeps the
//! Client's PATH through the distribution's `/etc/profile`.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1`, and needs `NENO_SERVER_BIN`
//! pointing at a static `neno-server`. `cargo xtask ci hosts` sets both.

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{Collected, DETACH_KEY, screen_of};
use neno_proto::environment::EnvVar;
use neno_proto::{
    Body, CreateSession, Envelope, Hello, PROTOCOL_REVISION, read_frame, write_frame,
};
use neno_test_hosts::{Distro, Host, TEST_USER};

const SERVER: &str = "/home/neno-test/neno-server";

/// Logs in to a Host with the system `ssh` client and a fresh key.
struct Ssh {
    host: Host,
    key: PathBuf,
    dir: PathBuf,
}

impl Ssh {
    fn connect(distro: Distro) -> Ssh {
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
    fn command(&self, tty: bool, command: &str) -> Command {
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
    fn run(&self, command: &str) -> String {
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
    fn attach(&self, session: &str) -> RemoteAttach {
        self.attach_with(SERVER, session)
    }

    /// Starts the debug attach command in a remote PTY, run as `server`.
    fn attach_with(&self, server: &str, session: &str) -> RemoteAttach {
        let mut child = self
            .command(true, &format!("{server} session attach {session}"))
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

struct RemoteAttach {
    child: Child,
    stdin: ChildStdin,
    output: Collected,
}

impl RemoteAttach {
    fn type_bytes(&mut self, bytes: &[u8]) {
        self.stdin.write_all(bytes).unwrap();
        self.stdin.flush().unwrap();
    }

    fn wait_for(&self, what: &str, done: impl Fn(&str) -> bool) {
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

    fn wait_for_line(&self, what: &str, matches: impl Fn(&str) -> bool) -> String {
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
    fn shell_pid(&mut self) -> String {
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

    fn detach(mut self) {
        self.type_bytes(&[DETACH_KEY]);
        let status = wait_with_timeout(&mut self.child, "ssh to end after detaching");
        assert!(status.success(), "{status:?}: {}", self.output.text());
        assert!(self.output.text().contains("[detached"));
    }

    /// Waits for the attach command to end by itself, and returns what it
    /// printed.
    fn wait_for_end(mut self) -> String {
        let status = wait_with_timeout(&mut self.child, "the attach command to end");
        assert!(status.success(), "{status:?}: {}", self.output.text());
        self.output.text()
    }
}

/// `session list --json`, run over SSH.
fn list(ssh: &Ssh) -> Vec<serde_json::Value> {
    let output = ssh.run(&format!("{SERVER} session list --json"));
    match serde_json::from_str(&output) {
        Ok(serde_json::Value::Array(entries)) => entries,
        other => panic!("session list printed {other:?}: {output}"),
    }
}

fn wait_with_timeout(child: &mut Child, what: &str) -> std::process::ExitStatus {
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

fn check_session_over_ssh(distro: Distro) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let ssh = Ssh::connect(distro);

    // One login creates the Session and ends. Without a PTY, ssh only
    // returns once nothing holds the channel's pipes, so this also checks
    // that the worker let go of them.
    let session = ssh.run(&format!("{SERVER} session create"));
    let session = session.trim();
    assert_eq!(session.len(), 16, "{session:?}");

    // A second login attaches, uses the shell, and detaches.
    let mut attach = ssh.attach(session);
    attach.type_bytes(b"echo hi\r");
    attach.wait_for_line("the output of echo hi", |line| line == "hi");
    let shell = attach.shell_pid();
    attach.detach();

    // A third login shows the screen as it was, and finds the same shell
    // still running.
    let mut again = ssh.attach(session);
    again.wait_for_line("the earlier output", |line| line == "hi");
    assert_eq!(again.shell_pid(), shell);
    again.detach();

    // These images have an empty /etc/machine-id and no XDG_RUNTIME_DIR:
    // state is keyed by the hostname, and the socket is in /tmp/neno-<uid>.
    let found = ssh.run(&format!(
        "test -s /etc/machine-id || echo host-$(cat /proc/sys/kernel/hostname); \
         ls ~/.local/state/neno/machines; \
         ls /tmp/neno-$(id -u); \
         stat -c %a ~/.local/state/neno/machines/*/sessions/{session} /tmp/neno-$(id -u)"
    ));
    let lines: Vec<&str> = found.lines().collect();
    assert_eq!(lines[0], lines[1], "state keyed by the hostname: {found}");
    assert_eq!(lines[2], format!("{session}.sock"), "{found}");
    assert_eq!(&lines[3..], ["700", "700"], "{found}");

    // Name it from one login; another lists it.
    ssh.run(&format!("{SERVER} session rename {session} 'over ssh'"));
    let listed = list(&ssh);
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["session_id"], session);
    assert_eq!(listed[0]["name"], "over ssh");
    assert_eq!(listed[0]["state"], "running");
    assert_eq!(listed[0]["attachers"], 0);
    assert_eq!(listed[0]["cwd"], format!("/home/{TEST_USER}"));

    // Terminate it while it is attached and runs a background job.
    let mut attach = ssh.attach(session);
    attach.type_bytes(b"sleep 1000 & echo job=$!\r");
    let job = attach.wait_for_line("the job's PID", |line| {
        line.strip_prefix("job=")
            .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
    });
    let job = &job["job=".len()..];
    assert_eq!(list(&ssh)[0]["attachers"], 1);
    ssh.run(&format!("{SERVER} session terminate {session}"));
    let printed = attach.wait_for_end();
    assert!(
        printed.contains(&format!("[Session {session} was terminated]")),
        "{printed}"
    );
    assert!(list(&ssh).is_empty());
    let gone = ssh.run(&format!(
        "kill -0 {shell} {job} 2>/dev/null || echo gone; \
         ls ~/.local/state/neno/machines/*/sessions"
    ));
    assert_eq!(
        gone.trim(),
        "gone",
        "the shell, its job or its state is left"
    );
}

#[test]
fn keeps_a_session_over_ssh_on_almalinux_8() {
    check_session_over_ssh(Distro::AlmaLinux8);
}

#[test]
fn keeps_a_session_over_ssh_on_almalinux_9() {
    check_session_over_ssh(Distro::AlmaLinux9);
}

#[test]
fn keeps_a_session_over_ssh_on_ubuntu_20_04() {
    check_session_over_ssh(Distro::Ubuntu2004);
}

#[test]
fn keeps_a_session_over_ssh_on_ubuntu_24_04() {
    check_session_over_ssh(Distro::Ubuntu2404);
}

#[test]
fn keeps_a_session_over_ssh_on_debian_11() {
    check_session_over_ssh(Distro::Debian11);
}

#[test]
fn keeps_a_session_over_ssh_on_centos_7() {
    check_session_over_ssh(Distro::CentOS7);
}

const QUERY_PROBE: &str = include_str!("programs/query-probe.sh");

/// The probe from `programs/query-probe.sh` runs in a Session with nothing
/// attached, on the Host's own bash, and gets one answer per query from the
/// static worker.
fn check_queries_answered_while_detached(distro: Distro) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let ssh = Ssh::connect(distro);
    let probe = ssh.dir.join("query-probe.sh");
    std::fs::write(&probe, QUERY_PROBE).unwrap();
    ssh.host
        .copy_in(&probe, "/home/neno-test/query-probe.sh", TEST_USER)
        .unwrap();
    let session = ssh.run(&format!("{SERVER} session create"));

    let mut attach = ssh.attach(session.trim());
    attach.type_bytes(b"bash query-probe.sh replies go\r");
    attach.detach();
    ssh.run("touch go");

    let deadline = Instant::now() + Duration::from_secs(30);
    let replies = loop {
        let replies = ssh.run("cat replies 2>/dev/null || true");
        if !replies.is_empty() {
            break replies;
        }
        assert!(Instant::now() < deadline, "the probe never finished");
        std::thread::sleep(Duration::from_millis(200));
    };
    let reply = |name: &str| {
        replies
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('\t'))
            .unwrap_or_else(|| panic!("no {name} in {replies:?}"))
            .to_owned()
    };
    assert_eq!(reply("da1"), "\x1b[?62;22c", "{replies:?}");
    assert_eq!(reply("cursor-position"), "\x1b[5;7R");
    // Tokyo Night, the default Theme, before any Client sent its own.
    assert_eq!(reply("background"), "\x1b]11;rgb:1a1a/1b1b/2626\x07");
    assert_eq!(reply("light-or-dark"), "\x1b[?997;1n");
    assert_eq!(reply("cell-size"), "\x1b[6;16;8t");
    assert_eq!(reply("text-area-cells"), "\x1b[8;24;80t");
    assert_eq!(reply("clipboard-read"), "");
    assert_eq!(reply("leftover"), "");
}

#[test]
fn answers_queries_while_detached_on_almalinux_8() {
    check_queries_answered_while_detached(Distro::AlmaLinux8);
}

#[test]
fn answers_queries_while_detached_on_almalinux_9() {
    check_queries_answered_while_detached(Distro::AlmaLinux9);
}

#[test]
fn answers_queries_while_detached_on_ubuntu_20_04() {
    check_queries_answered_while_detached(Distro::Ubuntu2004);
}

#[test]
fn answers_queries_while_detached_on_ubuntu_24_04() {
    check_queries_answered_while_detached(Distro::Ubuntu2404);
}

#[test]
fn answers_queries_while_detached_on_debian_11() {
    check_queries_answered_while_detached(Distro::Debian11);
}

#[test]
fn answers_queries_while_detached_on_centos_7() {
    check_queries_answered_while_detached(Distro::CentOS7);
}

/// The screen a remote attach shows, without its banners, which name the
/// Session.
fn screen_without_banners(attach: &RemoteAttach) -> String {
    screen_of(&attach.output.bytes())
        .lines()
        .filter(|line| !line.starts_with("[attached"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The Host's bash with neno's integration, against the same bash started
/// as a plain login shell, both reading the distribution's own login files
/// plus a Starship-like prompt: the same screen and the same state after
/// start-up. Then neno's Session reports its prompts, keeps history, has a
/// `neno` command, and the prompt hook's cost is measured on this bash.
fn check_bash_integration_over_ssh(distro: Distro) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let ssh = Ssh::connect(distro);
    let profile = ssh.dir.join("profile");
    std::fs::write(
        &profile,
        format!(
            "case $- in *i*) until [ -e ~/.go ]; do sleep 0.1; done ;; esac\n\
             {}export NENO_TEST_RC=read\n",
            common::bash::STARSHIP_LIKE
        ),
    )
    .unwrap();
    ssh.host
        .copy_in(&profile, "/home/neno-test/profile", TEST_USER)
        .unwrap();
    ssh.run(
        "cat ~/profile >>~/.bashrc; mkdir ~/plain ~/real; \
         ln -s /bin/bash ~/plain/bash-plain; ln -s real ~/link",
    );
    let neno = ssh
        .run(&format!("{SERVER} session create"))
        .trim()
        .to_owned();
    let plain = ssh
        .run(&format!(
            "SHELL=$HOME/plain/bash-plain {SERVER} session create"
        ))
        .trim()
        .to_owned();
    let mut attaches = [ssh.attach(&neno), ssh.attach(&plain)];
    ssh.run("touch ~/.go");

    // The same lines, one per prompt, in both shells.
    let lines = [
        "(exit 3)",
        "",
        "true",
        "cd ~/link && (exit 4)",
        "echo done-$((6 * 7))",
    ];
    for attach in &mut attaches {
        for (typed, line) in lines.iter().enumerate() {
            attach.wait_for("a prompt", |_| {
                common::bash::prompts_drawn(&screen_without_banners(attach)) > typed
            });
            std::thread::sleep(Duration::from_millis(500));
            attach.type_bytes(format!("{line}\r").as_bytes());
        }
        attach.wait_for_line("the last command", |line| line == "done-42");
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let neno_screen = screen_without_banners(&attaches[0]);
        let plain_screen = screen_without_banners(&attaches[1]);
        if neno_screen == plain_screen {
            assert!(
                neno_screen.contains("[3 ran quick] $\n[3 ran quick] $ true\n"),
                "{neno_screen}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "neno's bash shows\n{neno_screen}\nwhere plain bash shows\n{plain_screen}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let listed = list(&ssh);
    let session = listed
        .iter()
        .find(|entry| entry["session_id"] == neno)
        .unwrap();
    assert_eq!(session["prompt"]["shell"], "bash", "{session}");
    assert_eq!(session["cwd"], format!("/home/{TEST_USER}/link"));
    let history = ssh.run("cat ~/.bash_history");
    assert!(
        history
            .lines()
            .filter(|line| *line == "cd ~/link && (exit 4)")
            .count()
            == 1,
        "{history}"
    );

    // The state after start-up.
    for (attach, name) in attaches.iter_mut().zip(["neno", "plain"]) {
        attach.type_bytes(format!("{}\r", common::bash::dump_state(name)).as_bytes());
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while ssh
        .run("ls ~/state-neno ~/state-plain 2>/dev/null | wc -l")
        .trim()
        != "2"
    {
        assert!(
            Instant::now() < deadline,
            "no state from neno's bash:\n{}\nor from plain bash:\n{}",
            screen_without_banners(&attaches[0]),
            screen_without_banners(&attaches[1])
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let dumps = ssh.run("cat ~/state-neno; echo '<<neno|plain>>'; cat ~/state-plain");
    let (neno_dump, plain_dump) = dumps.split_once("<<neno|plain>>\n").unwrap();
    common::bash::assert_same_state(neno_dump, plain_dump);
    assert!(neno_dump.contains("NENO_TEST_RC=\"read\""), "{neno_dump}");

    let [mut attach, _] = attaches;
    attach.type_bytes(b"tr '\\0' ' ' </proc/$$/cmdline; echo\r");
    attach.wait_for_line("the shell's command line", |line| line == "-bash --posix");
    attach.type_bytes(b"neno version | grep release-id\r");
    attach.wait_for_line("neno's Release", |line| line.starts_with("release-id: "));

    attach.type_bytes(format!("{}\r", common::bash::TIME_HOOK).as_bytes());
    attach.wait_for_line("the times taken", |line| line == common::bash::TIMED);
    let (hook, fork) = common::bash::hook_and_fork(&screen_of(&attach.output.bytes())).unwrap();
    eprintln!(
        "{}: neno's prompt hook takes {hook:?} per prompt, a fork {fork:?}",
        distro.name()
    );
    assert!(hook < fork, "{hook:?} per prompt, a fork {fork:?}");
}

#[test]
fn integrates_bash_on_almalinux_8() {
    check_bash_integration_over_ssh(Distro::AlmaLinux8);
}

#[test]
fn integrates_bash_on_almalinux_9() {
    check_bash_integration_over_ssh(Distro::AlmaLinux9);
}

#[test]
fn integrates_bash_on_ubuntu_20_04() {
    check_bash_integration_over_ssh(Distro::Ubuntu2004);
}

#[test]
fn integrates_bash_on_ubuntu_24_04() {
    check_bash_integration_over_ssh(Distro::Ubuntu2404);
}

#[test]
fn integrates_bash_on_debian_11() {
    check_bash_integration_over_ssh(Distro::Debian11);
}

#[test]
fn integrates_bash_on_centos_7() {
    check_bash_integration_over_ssh(Distro::CentOS7);
}

/// The Host's bash with a `.bashrc` that shares history between terminals
/// the common way (`history -a; history -n` at each prompt, timestamps,
/// histappend off, its own history file): neno's Session leaves in that
/// file what the same bash started plainly does. From bash 5.0 on that is
/// each command once with its timestamp; bash 4.4 by itself writes each
/// twice, and bash 4.2 the last one only at a later prompt.
fn check_history_shared_by_the_profile(distro: Distro) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let ssh = Ssh::connect(distro);
    // One history file per shell: `-bash` and `-bash-plain`.
    ssh.run(
        "printf '%s\\n' 'shopt -u histappend' \"PROMPT_COMMAND='history -a; history -n'\" \
         \"HISTTIMEFORMAT='%F %T '\" 'HISTFILE=~/.history$0' >>~/.bashrc; \
         mkdir ~/plain; ln -s /bin/bash ~/plain/bash-plain",
    );
    let neno = ssh
        .run(&format!("{SERVER} session create"))
        .trim()
        .to_owned();
    let plain = ssh
        .run(&format!(
            "SHELL=$HOME/plain/bash-plain {SERVER} session create"
        ))
        .trim()
        .to_owned();
    let commands = ["echo one-$((1))", "echo two-$((2))", "echo three-$((3))"];
    let mut histories = Vec::new();
    for (session, file) in [
        (&neno, "~/.history-bash"),
        (&plain, "~/.history-bash-plain"),
    ] {
        let mut attach = ssh.attach(session);
        for (command, output) in commands.iter().zip(["one-1", "two-2", "three-3"]) {
            attach.type_bytes(format!("{command}\r").as_bytes());
            attach.wait_for_line("the command's output", |line| line == output);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let history = loop {
            let history = ssh.run(&format!("cat {file} 2>/dev/null; true"));
            if history.lines().any(|line| line == commands[2]) || Instant::now() > deadline {
                break history;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        attach.detach();
        let entries: Vec<String> = history
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(str::to_owned)
            .collect();
        let stamps = history
            .lines()
            .filter(|line| line.len() > 1 && line[1..].bytes().all(|b| b.is_ascii_digit()))
            .count();
        histories.push((entries, stamps, history));
    }
    let (neno, plain) = (&histories[0], &histories[1]);
    assert_eq!(
        (&neno.0, neno.1),
        (&plain.0, plain.1),
        "neno's bash wrote\n{}\nwhere plain bash wrote\n{}",
        neno.2,
        plain.2
    );
    // bash 4.2 writes the last command only at a later prompt.
    if !matches!(distro, Distro::CentOS7) {
        for command in commands {
            assert!(neno.0.iter().any(|entry| entry == command), "{}", neno.2);
        }
    }
}

#[test]
fn keeps_history_a_profile_shares_on_almalinux_8() {
    check_history_shared_by_the_profile(Distro::AlmaLinux8);
}

#[test]
fn keeps_history_a_profile_shares_on_almalinux_9() {
    check_history_shared_by_the_profile(Distro::AlmaLinux9);
}

#[test]
fn keeps_history_a_profile_shares_on_ubuntu_20_04() {
    check_history_shared_by_the_profile(Distro::Ubuntu2004);
}

#[test]
fn keeps_history_a_profile_shares_on_ubuntu_24_04() {
    check_history_shared_by_the_profile(Distro::Ubuntu2404);
}

#[test]
fn keeps_history_a_profile_shares_on_debian_11() {
    check_history_shared_by_the_profile(Distro::Debian11);
}

#[test]
fn keeps_history_a_profile_shares_on_centos_7() {
    check_history_shared_by_the_profile(Distro::CentOS7);
}

/// Ctrl+]: takes Control back in a read-only debug attach.
const TAKE_CONTROL_KEY: u8 = 0x1d;

fn check_control_handover(distro: Distro) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let ssh = Ssh::connect(distro);
    let session = ssh.run(&format!("{SERVER} session create"));
    let session = session.trim();
    let mut first = ssh.attach(session);
    first.shell_pid();

    // A second login attaches: it takes Control, the first is read-only.
    let mut second = ssh.attach(session);
    first.wait_for("the first login to become read-only", |text| {
        text.contains("is read-only here")
    });
    first.type_bytes(b"echo typed-read-only\r");
    first.wait_for("the read-only keys to be refused", |text| {
        text.contains("[refused:")
    });
    second.type_bytes(b"echo typed-in-control\r");
    first.wait_for_line("the output of the login in Control", |line| {
        line == "typed-in-control"
    });

    // The first login takes Control back.
    first.type_bytes(&[TAKE_CONTROL_KEY]);
    first.wait_for("Control to come back", |text| text.contains("is here now"));
    second.wait_for("the second login to become read-only", |text| {
        text.contains("is read-only here")
    });
    first.type_bytes(b"echo typed-after-taking-back\r");
    second.wait_for_line("the output after taking Control back", |line| {
        line == "typed-after-taking-back"
    });
    assert!(
        !second.output.text().contains("typed-read-only"),
        "{}",
        second.output.text()
    );
    second.detach();
    first.detach();
}

#[test]
fn hands_control_over_between_two_logins_on_almalinux_8() {
    check_control_handover(Distro::AlmaLinux8);
}

#[test]
fn hands_control_over_between_two_logins_on_almalinux_9() {
    check_control_handover(Distro::AlmaLinux9);
}

#[test]
fn hands_control_over_between_two_logins_on_ubuntu_20_04() {
    check_control_handover(Distro::Ubuntu2004);
}

#[test]
fn hands_control_over_between_two_logins_on_ubuntu_24_04() {
    check_control_handover(Distro::Ubuntu2404);
}

#[test]
fn hands_control_over_between_two_logins_on_debian_11() {
    check_control_handover(Distro::Debian11);
}

#[test]
fn hands_control_over_between_two_logins_on_centos_7() {
    check_control_handover(Distro::CentOS7);
}

/// A Session's screen is saved on the Host: once its worker is killed, the
/// Session is listed as interrupted and `session export` still prints its
/// screen, read with the Host's own file system and kernel.
fn check_export_after_the_worker_dies(distro: Distro) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let ssh = Ssh::connect(distro);
    let session = ssh.run(&format!("{SERVER} session create"));
    let session = session.trim();
    let mut attach = ssh.attach(session);
    attach.type_bytes(b"echo saved-$((6*7))\r");
    attach.wait_for_line("the output", |line| line == "saved-42");
    attach.detach();

    ssh.run(&format!(
        "record=$(echo ~/.local/state/neno/machines/*/sessions/{session}/session.json); \
         worker=$(tr -d ' \\n' < $record | sed 's/.*\"worker\":{{\"pid\":\\([0-9]*\\).*/\\1/'); \
         kill -9 $worker; \
         while kill -0 $worker 2>/dev/null; do sleep 0.1; done"
    ));
    assert_eq!(list(&ssh)[0]["state"], "interrupted");

    let exported = ssh.run(&format!("{SERVER} session export {session}"));
    let screen = screen_of(exported.as_bytes());
    let lines: Vec<&str> = screen.lines().collect();
    let echo = lines
        .iter()
        .position(|line| line.ends_with("echo saved-$((6*7))"))
        .unwrap_or_else(|| panic!("no command line in the export:\n{screen}"));
    assert_eq!(lines.get(echo + 1), Some(&"saved-42"), "{screen}");
}

#[test]
fn exports_the_saved_screen_after_the_worker_dies_on_almalinux_8() {
    check_export_after_the_worker_dies(Distro::AlmaLinux8);
}

#[test]
fn exports_the_saved_screen_after_the_worker_dies_on_almalinux_9() {
    check_export_after_the_worker_dies(Distro::AlmaLinux9);
}

#[test]
fn exports_the_saved_screen_after_the_worker_dies_on_ubuntu_20_04() {
    check_export_after_the_worker_dies(Distro::Ubuntu2004);
}

#[test]
fn exports_the_saved_screen_after_the_worker_dies_on_ubuntu_24_04() {
    check_export_after_the_worker_dies(Distro::Ubuntu2404);
}

#[test]
fn exports_the_saved_screen_after_the_worker_dies_on_debian_11() {
    check_export_after_the_worker_dies(Distro::Debian11);
}

#[test]
fn exports_the_saved_screen_after_the_worker_dies_on_centos_7() {
    check_export_after_the_worker_dies(Distro::CentOS7);
}

/// Kills a Session's worker and then its shell, as a reboot would, with no
/// clean-up.
fn kill_like_a_reboot(ssh: &Ssh, session: &str, shell: &str) {
    ssh.run(&format!(
        "record=$(echo ~/.local/state/neno/machines/*/sessions/{session}/session.json); \
         worker=$(tr -d ' \\n' < $record | sed 's/.*\"worker\":{{\"pid\":\\([0-9]*\\).*/\\1/'); \
         kill -9 $worker; \
         while kill -0 $worker 2>/dev/null; do sleep 0.1; done; \
         kill -9 -- -{shell} 2>/dev/null; \
         while kill -0 {shell} 2>/dev/null; do sleep 0.1; done"
    ));
}

/// After a simulated reboot (another boot ID), a Session is listed as
/// Interrupted, and attaching Recovers it on the Host's own bash: the old
/// screen under a banner, a fresh shell in the old working directory, the
/// Session's command history on the Up arrow, and nothing run again.
fn check_recovery_after_a_reboot(distro: Distro) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let before = format!("NENO_TEST_BOOT_ID=boot-1 {SERVER}");
    let after = format!("NENO_TEST_BOOT_ID=boot-2 {SERVER}");
    let ssh = Ssh::connect(distro);
    ssh.run("mkdir ~/work");
    let session = ssh.run(&format!("{before} session create"));
    let session = session.trim();
    let mut attach = ssh.attach_with(&before, session);
    let typed = "cd work && echo before-$((20+22)) | tee -a ../ran";
    attach.type_bytes(format!("{typed}\r").as_bytes());
    attach.wait_for_line("the output", |line| line == "before-42");
    let shell = attach.shell_pid();
    attach.detach();

    kill_like_a_reboot(&ssh, session, &shell);
    let listed: serde_json::Value =
        serde_json::from_str(&ssh.run(&format!("{after} session list --json"))).unwrap();
    assert_eq!(listed[0]["session_id"], session, "{listed}");
    assert_eq!(listed[0]["state"], "interrupted", "{listed}");

    let mut recovered = ssh.attach_with(&after, session);
    recovered.wait_for_line("the banner", |line| line.contains("This machine restarted"));
    recovered.wait_for_line("the working directory", |line| {
        line.ends_with(&format!(
            "Recovered with a new shell in /home/{TEST_USER}/work."
        ))
    });
    recovered.wait_for_line("the history", |line| {
        line.ends_with("Its command history is back. Nothing was run again.")
    });
    let screen = screen_without_banners(&recovered);
    let output = screen
        .lines()
        .position(|line| line == "before-42")
        .unwrap_or_else(|| panic!("the old screen is not back:\n{screen}"));
    let banner = screen
        .lines()
        .position(|line| line.contains("This machine restarted"))
        .unwrap();
    assert!(output < banner, "{screen}");

    assert_ne!(recovered.shell_pid(), shell);
    recovered.type_bytes(b"echo cwd=$(pwd)\r");
    recovered.wait_for_line("the working directory", |line| {
        line == format!("cwd=/home/{TEST_USER}/work")
    });
    // Up four times: past `echo cwd=…` and two `echo shell-pid-…`, the
    // command typed before the reboot.
    recovered.type_bytes(b"\x1b[A\x1b[A\x1b[A\x1b[A");
    recovered.wait_for_line("the old command on the Up arrow", |line| {
        line.ends_with(typed)
    });
    recovered.type_bytes(b"\x15");
    assert_eq!(ssh.run("cat ~/ran"), "before-42\n", "nothing ran again");
    // The history read back is not written out again as new.
    let deadline = Instant::now() + Duration::from_secs(30);
    let history = loop {
        let history = ssh.run("cat ~/.bash_history");
        if history.lines().any(|line| line == "echo cwd=$(pwd)") {
            break history;
        }
        assert!(Instant::now() < deadline, "{history}");
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(
        history.lines().filter(|line| *line == typed).count(),
        1,
        "{history}"
    );
    recovered.detach();
    let listed: serde_json::Value =
        serde_json::from_str(&ssh.run(&format!("{after} session list --json"))).unwrap();
    assert_eq!(listed[0]["state"], "running", "{listed}");
}

#[test]
fn recovers_a_session_after_a_reboot_on_almalinux_8() {
    check_recovery_after_a_reboot(Distro::AlmaLinux8);
}

#[test]
fn recovers_a_session_after_a_reboot_on_almalinux_9() {
    check_recovery_after_a_reboot(Distro::AlmaLinux9);
}

#[test]
fn recovers_a_session_after_a_reboot_on_ubuntu_20_04() {
    check_recovery_after_a_reboot(Distro::Ubuntu2004);
}

#[test]
fn recovers_a_session_after_a_reboot_on_ubuntu_24_04() {
    check_recovery_after_a_reboot(Distro::Ubuntu2404);
}

#[test]
fn recovers_a_session_after_a_reboot_on_debian_11() {
    check_recovery_after_a_reboot(Distro::Debian11);
}

#[test]
fn recovers_a_session_after_a_reboot_on_centos_7() {
    check_recovery_after_a_reboot(Distro::CentOS7);
}

// ---- A Local Host Session's PATH (ADR 0019) ----

/// A bridge started as the Local Host's Client starts one
/// (`NENO_LOCAL_HOST`), here over SSH, creates a Session whose bash keeps
/// the Client's PATH through the distribution's `/etc/profile` (Debian's
/// assigns PATH outright; AlmaLinux's adds to it) and adds the user's own on top.
fn check_local_path_survives_the_system_profile(distro: Distro) {
    if !neno_test_hosts::enabled() {
        eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
        return;
    }
    let ssh = Ssh::connect(distro);
    ssh.run(
        "printf '%s\\n' 'PATH=$PATH:/user/added' \
         'printf \"%s\\n\" \"$PATH\" > ~/login.tmp && mv ~/login.tmp ~/login.out' \
         > ~/.bash_profile",
    );
    let mut bridge = ssh
        .command(false, &format!("NENO_LOCAL_HOST=1 {SERVER} bridge --stdio"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = bridge.stdin.take().unwrap();
    let mut stdout = bridge.stdout.take().unwrap();
    let mut request = |request_id: u64, body: Body| -> Body {
        write_frame(&mut stdin, &Envelope::request(request_id, body)).unwrap();
        stdin.flush().unwrap();
        loop {
            let reply = read_frame(&mut stdout).unwrap().expect("a reply");
            if reply.request_id == request_id {
                return reply.body.unwrap();
            }
        }
    };
    request(
        1,
        Body::Hello(Hello {
            release_id: "test-client".to_owned(),
            protocol_revision: PROTOCOL_REVISION,
            ..Hello::default()
        }),
    );
    let created = request(
        2,
        Body::CreateSession(CreateSession {
            cols: 80,
            rows: 24,
            environment: vec![EnvVar {
                name: b"PATH".to_vec(),
                value: b"/client/bin:/usr/bin:/bin".to_vec(),
            }],
            ..CreateSession::default()
        }),
    );
    let session = match created {
        Body::SessionCreated(created) => created.session.unwrap().session_id,
        other => panic!("expected SessionCreated, got {other:?}"),
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let path = loop {
        let out = ssh.run("cat ~/login.out 2>/dev/null || true");
        if !out.is_empty() {
            break out;
        }
        assert!(Instant::now() < deadline, "the login files never ran");
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(path.trim_end(), "/client/bin:/usr/bin:/bin:/user/added");
    ssh.run(&format!("{SERVER} session terminate {session}"));
    let _ = bridge.kill();
    let _ = bridge.wait();
}

#[test]
fn a_local_sessions_bash_keeps_the_clients_path_on_debian_11() {
    check_local_path_survives_the_system_profile(Distro::Debian11);
}

#[test]
fn a_local_sessions_bash_keeps_the_clients_path_on_ubuntu_24_04() {
    check_local_path_survives_the_system_profile(Distro::Ubuntu2404);
}

#[test]
fn a_local_sessions_bash_keeps_the_clients_path_on_almalinux_9() {
    check_local_path_survives_the_system_profile(Distro::AlmaLinux9);
}
