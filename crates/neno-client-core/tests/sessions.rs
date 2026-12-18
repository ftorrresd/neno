//! Sessions on the container Hosts through the client core's Session API
//! (Seam 1): connect to a Host from ssh_config, install the Release, start
//! its bridge, then create, attach, type into, resize, detach, Recover and
//! terminate Sessions, show programs in them the Client's Theme, with the replica agreeing with the worker throughout.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` and needs
//! `NENO_SERVER_BIN` (`cargo xtask ci hosts` sets both). Each test's name
//! ends with the distro it runs on (see AGENTS.md). Needs `ssh-keygen`.

use std::collections::{BTreeSet, HashMap};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use neno_client_core::bridge::{
    AttachOptions, AttachedSession, BridgeOptions, ClientIdentity, ConnectOptions, Connected,
    NewSession, SessionEvent, SessionState, connect,
};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::install::{InstallOptions, InstallOutcome, ServerRelease};
use neno_client_core::ssh::{
    BoxFuture, HostKeyDecision, LocalAccount, NewHostKey, Prompter, SshConfig,
};
use neno_proto::PresentationFacts;
use neno_test_hosts::{Distro, Host, TEST_USER};

const TIMEOUT: Duration = Duration::from_secs(30);

/// Trusts every host key; asks nothing else.
struct Trusting;

impl Prompter for Trusting {
    fn confirm_new_host_key<'a>(&'a self, _key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        Box::pin(async { HostKeyDecision::Trust })
    }
}

/// A started Host, and a home directory whose `~/.ssh/config` names it
/// `lab` with a key it accepts.
struct Fixture {
    host: Host,
    home: tempfile::TempDir,
}

impl Fixture {
    fn start(distro: Distro) -> Option<Fixture> {
        if !neno_test_hosts::enabled() {
            eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
            return None;
        }
        let host = Host::start(distro).expect("start the Host");
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let key = ssh.join("id_lab");
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .expect("run ssh-keygen");
        assert!(status.success());
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        host.authorize_key(TEST_USER, public.trim())
            .expect("authorize the key");
        std::fs::write(
            ssh.join("config"),
            format!(
                "Host lab\n    HostName 127.0.0.1\n    Port {}\n    User {TEST_USER}\n\
                 \x20   IdentityFile ~/.ssh/id_lab\n    IdentitiesOnly yes\n    IdentityAgent none\n",
                host.ssh_addr().port()
            ),
        )
        .unwrap();
        Some(Fixture { host, home })
    }

    fn options(&self, client: &str) -> ConnectOptions {
        ConnectOptions {
            ssh_config: SshConfig {
                path: self.home.path().join(".ssh/config"),
                local: LocalAccount {
                    user: "alice".to_owned(),
                    home: self.home.path().to_owned(),
                    uid: 1000,
                    host_name: "desk.example.org".to_owned(),
                },
                neno_known_hosts: self.home.path().join("neno/known_hosts"),
            },
            release: release_under_test(),
            install: InstallOptions::default(),
            bridge: BridgeOptions {
                client: ClientIdentity::new(client),
                request_timeout: TIMEOUT,
                ..BridgeOptions::default()
            },
        }
    }

    async fn connect(&self, client: &str) -> Connected {
        connect(
            &ConfigHost::alias("lab"),
            Arc::new(Trusting),
            &self.options(client),
        )
        .await
        .expect("connect")
    }

    /// Runs a shell script on the Host as `user` and returns its stdout.
    fn sh(&self, user: &str, script: &str) -> String {
        let output = self.host.exec(user, &["sh", "-c", script]).expect("exec");
        assert!(output.status.success(), "{script}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// The Host's processes, from `/proc`.
    fn processes(&self) -> HashMap<u32, Process> {
        let listing = self.sh(
            "root",
            "for p in /proc/[0-9]*; do \
               s=$(cat $p/stat 2>/dev/null) || continue; \
               c=$(tr '\\0' ' ' < $p/cmdline 2>/dev/null); \
               printf '%s\\t%s\\n' \"$s\" \"$c\"; \
             done",
        );
        listing
            .lines()
            .filter_map(|line| {
                let (stat, cmdline) = line.split_once('\t')?;
                let (pid, rest) = stat.split_once(" (")?;
                let (comm, rest) = rest.rsplit_once(") ")?;
                let ppid = rest.split_whitespace().nth(1)?.parse().ok()?;
                let pid = pid.trim().parse().ok()?;
                Some((
                    pid,
                    Process {
                        ppid,
                        comm: comm.to_owned(),
                        cmdline: cmdline.trim().to_owned(),
                    },
                ))
            })
            .collect()
    }
}

struct Process {
    ppid: u32,
    comm: String,
    cmdline: String,
}

/// The static neno-server from `NENO_SERVER_BIN`, with the Release ID it
/// reports itself.
fn release_under_test() -> ServerRelease {
    let path = neno_test_hosts::server_bin();
    let output = Command::new(&path).arg("version").output().expect("run it");
    let identity = String::from_utf8(output.stdout).unwrap();
    let release_id = identity
        .lines()
        .find_map(|line| line.strip_prefix("release-id: "))
        .expect("a release-id line")
        .to_owned();
    ServerRelease::from_binary(release_id, std::fs::read(&path).unwrap()).expect("a Release")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn screen(session: &AttachedSession) -> String {
    session
        .terminal()
        .map(|terminal| terminal.text_with_scrollback().unwrap())
        .unwrap_or_default()
}

async fn wait_for_text(session: &mut AttachedSession, text: &str) {
    let mut seen = Vec::new();
    let found = tokio::time::timeout(TIMEOUT, async {
        while !screen(session).contains(text) {
            match session.next_event().await {
                Some(event) => seen.push(event),
                None => return,
            }
        }
    })
    .await;
    assert!(
        found.is_ok() && screen(session).contains(text),
        "{text:?} never showed up; events {seen:?}; the screen:\n{}",
        screen(session)
    );
}

async fn wait_for_event(
    session: &mut AttachedSession,
    what: &str,
    matches: impl Fn(&SessionEvent) -> bool,
) -> SessionEvent {
    let mut seen = Vec::new();
    let found = tokio::time::timeout(TIMEOUT, async {
        while let Some(event) = session.next_event().await {
            if matches(&event) {
                return Some(event);
            }
            seen.push(event);
        }
        None
    })
    .await;
    match found {
        Ok(Some(event)) => event,
        _ => panic!("no {what}; events {seen:?}"),
    }
}

async fn run(session: &mut AttachedSession, command: &str, output: &str) {
    session
        .input(format!("{command}\n").into_bytes())
        .expect("type");
    wait_for_text(session, output).await;
}

async fn digest_agrees(session: &mut AttachedSession) -> Option<bool> {
    session.request_digest().unwrap();
    match wait_for_event(session, "a digest", |e| {
        matches!(e, SessionEvent::Digest { .. })
    })
    .await
    {
        SessionEvent::Digest { agrees, .. } => agrees,
        _ => unreachable!(),
    }
}

/// The shell's PID, from `echo $$` with a fresh marker.
async fn shell_pid(session: &mut AttachedSession, marker: &str) -> u32 {
    run(session, &format!("echo {marker}=$$"), &format!("{marker}=")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    while session.try_next_event().is_some() {}
    screen(session)
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(&format!("{marker}=")))
        .and_then(|pid| pid.trim().parse().ok())
        .expect("a PID")
}

fn sized(cols: u16, rows: u16) -> AttachOptions {
    AttachOptions {
        cols,
        rows,
        ..AttachOptions::default()
    }
}

/// The test program of neno-server's Theme tests: it asks the terminal its
/// colours and shows the replies and colour-scheme reports it gets.
const THEME_PROBE: &str = include_str!("../../neno-server/tests/programs/theme-probe.sh");

/// Presentation facts with these default colours and light/dark value.
fn theme_facts(background: u32, foreground: u32, light: bool) -> PresentationFacts {
    PresentationFacts {
        background,
        foreground,
        cursor: foreground,
        palette: (0..256u32).map(|i| i << 16 | 0x4000 | (255 - i)).collect(),
        cell_width: 8,
        cell_height: 16,
        appearance: if light {
            neno_proto::Appearance::Light
        } else {
            neno_proto::Appearance::Dark
        } as i32,
    }
}

/// Programs in a Session on this Host get the Theme of the Client in
/// Control, and a colour-scheme report when a new Theme is kept (themes
/// spec; the full scenarios are neno-server's `tests/themes.rs`).
async fn programs_see_the_theme(fixture: &Fixture, session: &mut AttachedSession) {
    let local = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(local.path(), THEME_PROBE).unwrap();
    fixture
        .host
        .copy_in(local.path(), "/home/neno-test/theme-probe.sh", TEST_USER)
        .expect("install the probe");
    session
        .set_presentation(theme_facts(0xf0f1f2, 0x101112, true))
        .unwrap();
    run(session, "bash ~/theme-probe.sh", "probe ready").await;
    session.input(b"r".to_vec()).unwrap();
    wait_for_text(session, "reports on").await;
    session.input(b"a".to_vec()).unwrap();
    wait_for_text(session, "done 1").await;
    let text = screen(session);
    assert!(text.contains("reply ^[]11;rgb:f0f0/f1f1/f2f2^G"), "{text}");
    assert!(text.contains("reply ^[]4;1;rgb:0101/4040/fefe^G"), "{text}");
    assert!(text.contains("reply ^[[?997;2n"), "light: {text}");

    // Keeping a dark Theme: a report, then the new colours.
    session
        .set_presentation(theme_facts(0x202122, 0xe0e1e2, false))
        .unwrap();
    session.input(b"a".to_vec()).unwrap();
    wait_for_text(session, "done 2").await;
    let text = screen(session);
    assert!(text.contains("report ^[[?997;1n"), "{text}");
    assert!(text.contains("reply ^[]11;rgb:2020/2121/2222^G"), "{text}");
    session.input(b"x".to_vec()).unwrap();
}

/// On every distribution: connect, create and attach a Session, type into
/// it and watch output stream with the replica agreeing, check that every
/// channel shares one SSH connection, Recover the Session after its worker
/// is killed, and terminate it.
fn sessions_through_the_bridge(distro: Distro) {
    let Some(fixture) = Fixture::start(distro) else {
        return;
    };
    runtime().block_on(async {
        let Connected {
            bridge, installed, ..
        } = fixture.connect("desk").await;
        assert_eq!(installed.outcome, InstallOutcome::Installed);
        assert_eq!(bridge.server().release_id, installed.release_id);
        assert!(bridge.server().has(neno_proto::capability::ATTACH));
        let storage = bridge.storage().expect("a storage report");
        assert!(!storage.is_full(), "{storage:?}");
        assert!(bridge.list_sessions().await.unwrap().is_empty());

        // Create, attach, type.
        let created = bridge
            .create_session(&NewSession {
                name: Some("main".to_owned()),
                ..NewSession::default()
            })
            .await
            .expect("create a Session");
        let id = created.session_id.clone();
        assert_eq!(created.state, SessionState::Running);
        let mut session = bridge.attach(&id, sized(100, 30)).await.expect("attach");
        assert!(session.in_control());
        assert_eq!(session.size(), Some((100, 30)));
        assert_eq!(session.name(), Some("main"));
        run(&mut session, "echo hello-$((6*7))", "hello-42").await;
        assert_eq!(digest_agrees(&mut session).await, Some(true));
        run(&mut session, "stty size", "30 100").await;

        // Live output: every digest taken on the way agrees.
        session
            .input(b"seq 1 20000; echo done-$((1+1))\n".to_vec())
            .unwrap();
        session.request_digest().unwrap();
        let mut compared = 0;
        let streamed = tokio::time::timeout(TIMEOUT, async {
            while let Some(event) = session.next_event().await {
                if let SessionEvent::Digest {
                    agrees, sequence, ..
                } = event
                {
                    assert_eq!(agrees, Some(true), "the replica disagrees at {sequence}");
                    compared += 1;
                    if screen(&session).contains("done-2") {
                        return;
                    }
                    session.request_digest().unwrap();
                }
            }
        })
        .await;
        assert!(streamed.is_ok(), "the output never finished");
        assert!(compared >= 2, "{compared} digests");

        // A second Session, attached at once: three bridges (one control
        // channel, two terminal channels), all on one SSH connection.
        let other = bridge.create_session(&NewSession::default()).await.unwrap();
        let mut second = bridge
            .attach(&other.session_id, sized(80, 24))
            .await
            .unwrap();
        run(&mut second, "echo second-$((2+2))", "second-4").await;
        programs_see_the_theme(&fixture, &mut second).await;
        let processes = fixture.processes();
        let bridges: Vec<u32> = processes
            .iter()
            .filter(|(_, p)| p.cmdline.contains(" bridge --stdio"))
            .map(|(pid, _)| *pid)
            .collect();
        assert_eq!(bridges.len(), 3, "a bridge per channel");
        let logins: BTreeSet<u32> = bridges
            .iter()
            .map(|&pid| {
                let mut at = processes[&pid].ppid;
                while !processes
                    .get(&at)
                    .is_some_and(|p| p.comm.starts_with("sshd"))
                {
                    at = processes.get(&at).map(|p| p.ppid).unwrap_or(0);
                    assert_ne!(at, 0, "bridge {pid} doesn't run under sshd");
                }
                at
            })
            .collect();
        assert_eq!(logins.len(), 1, "one SSH connection carries every channel");
        second.detach(TIMEOUT).await.unwrap();
        bridge.terminate_session(&other.session_id).await.unwrap();

        // Recovery: the worker dies without a word, as in a reboot.
        let work = "/home/neno-test/work dir";
        fixture.sh(TEST_USER, &format!("mkdir -p '{work}'"));
        run(&mut session, "cd ~/'work dir' && echo in-$((4+4))", "in-8").await;
        let old_shell = shell_pid(&mut session, "old").await;
        bridge.list_sessions().await.unwrap();
        session.detach(TIMEOUT).await.unwrap();
        let worker = fixture
            .processes()
            .into_iter()
            .find(|(_, p)| p.cmdline.contains(&format!("worker --session {id}")))
            .map(|(pid, _)| pid)
            .expect("the worker");
        fixture.sh("root", &format!("kill -KILL {worker}"));
        let interrupted = tokio::time::timeout(TIMEOUT, async {
            loop {
                let listed = bridge.list_sessions().await.unwrap();
                if listed[0].state == SessionState::Interrupted {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        assert!(interrupted.is_ok(), "never Interrupted");
        let mut recovered = bridge.attach(&id, sized(100, 30)).await.expect("Recover");
        assert_eq!(recovered.generation(), 2);
        assert_eq!(recovered.name(), Some("main"));
        assert_ne!(shell_pid(&mut recovered, "new").await, old_shell);
        run(&mut recovered, "pwd", work).await;
        assert_eq!(digest_agrees(&mut recovered).await, Some(true));
        assert_eq!(
            bridge.list_sessions().await.unwrap()[0].state,
            SessionState::Running
        );

        // The terminal channel outlives the Bridge that opened it.
        bridge.close().await;
        run(&mut recovered, "echo still-$((5+5))", "still-10").await;

        // Another Client terminates it while it is attached.
        let laptop = fixture.connect("laptop").await;
        assert_eq!(laptop.installed.outcome, InstallOutcome::AlreadyInstalled);
        laptop.bridge.terminate_session(&id).await.unwrap();
        wait_for_event(&mut recovered, "the end", |e| {
            matches!(
                e,
                SessionEvent::Ended {
                    terminated: true,
                    ..
                }
            )
        })
        .await;
        assert!(laptop.bridge.list_sessions().await.unwrap().is_empty());
    });
}

#[test]
fn sessions_through_the_bridge_on_almalinux_8() {
    sessions_through_the_bridge(Distro::AlmaLinux8);
}

#[test]
fn sessions_through_the_bridge_on_almalinux_9() {
    sessions_through_the_bridge(Distro::AlmaLinux9);
}

#[test]
fn sessions_through_the_bridge_on_ubuntu_20_04() {
    sessions_through_the_bridge(Distro::Ubuntu2004);
}

#[test]
fn sessions_through_the_bridge_on_ubuntu_24_04() {
    sessions_through_the_bridge(Distro::Ubuntu2404);
}

#[test]
fn sessions_through_the_bridge_on_debian_11() {
    sessions_through_the_bridge(Distro::Debian11);
}

#[test]
fn sessions_through_the_bridge_on_centos_7() {
    sessions_through_the_bridge(Distro::CentOS7);
}
