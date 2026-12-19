//! Connections that reconnect by themselves (Seam 1): a container Host's
//! network is cut and restored (`podman network disconnect`), or the Host
//! is frozen (`podman pause`), while Sessions are attached through a
//! `neno_client_core::connection::Connection`.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` and needs
//! `NENO_SERVER_BIN` (`cargo xtask ci hosts` sets both). Each test's name
//! ends with the distro it runs on (see AGENTS.md). Needs `ssh-keygen`.

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neno_client_core::Secret;
use neno_client_core::bridge::{
    AttachOptions, AttachedSession, BridgeOptions, ClientIdentity, InputError, NewSession,
    SessionEvent,
};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::connection::{
    Connection, ConnectionOptions, ConnectionState, ReconnectPolicy,
};
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::releases::{ClientRelease, HostSessionsOptions, OLDEST_SUPPORTED_SERVER};
use neno_client_core::ssh::{
    BoxFuture, HostKeyDecision, KeyboardInteractiveRequest, LocalAccount, NewHostKey,
    PasswordRequest, Passwords, Prompter, SshConfig,
};
use neno_proto::SyncMethod;
use neno_test_hosts::{Distro, Host, HostOptions, TEST_USER};

const TIMEOUT: Duration = Duration::from_secs(30);

/// SSH keepalives every second, two missed in a row is a dead link, and a
/// connect gives up after three seconds.
const QUICK_SSH: &str =
    "    ServerAliveInterval 1\n    ServerAliveCountMax 2\n    ConnectTimeout 3\n";

/// Retries soon and pings every second.
fn quick() -> ReconnectPolicy {
    ReconnectPolicy {
        first_delay: Duration::from_millis(500),
        max_delay: Duration::from_secs(2),
        heartbeat_interval: Duration::from_secs(1),
        heartbeat_timeout: Duration::from_secs(2),
    }
}

/// Answers the SSH layer's questions and counts them: host keys are
/// trusted, the password and the one-time code are given (unless told to
/// cancel the code).
#[derive(Default)]
struct Answers {
    password: String,
    code: String,
    passwords_asked: AtomicUsize,
    codes_asked: AtomicUsize,
    cancel_codes: AtomicBool,
}

impl Answers {
    fn passwords_asked(&self) -> usize {
        self.passwords_asked.load(Ordering::SeqCst)
    }

    fn codes_asked(&self) -> usize {
        self.codes_asked.load(Ordering::SeqCst)
    }
}

impl Prompter for Answers {
    fn confirm_new_host_key<'a>(&'a self, _key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        Box::pin(async { HostKeyDecision::Trust })
    }

    fn password<'a>(&'a self, _request: &'a PasswordRequest) -> BoxFuture<'a, Option<Secret>> {
        self.passwords_asked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Some(Secret::from(self.password.as_str())) })
    }

    fn keyboard_interactive<'a>(
        &'a self,
        request: &'a KeyboardInteractiveRequest,
    ) -> BoxFuture<'a, Option<Vec<Secret>>> {
        let answers = request
            .prompts
            .iter()
            .map(|prompt| {
                if prompt.text.contains("STRESS") {
                    self.codes_asked.fetch_add(1, Ordering::SeqCst);
                    (!self.cancel_codes.load(Ordering::SeqCst))
                        .then(|| Secret::from(self.code.as_str()))
                } else {
                    self.passwords_asked.fetch_add(1, Ordering::SeqCst);
                    Some(Secret::from(self.password.as_str()))
                }
            })
            .collect();
        Box::pin(async { answers })
    }
}

/// A started Host, and a home directory whose `~/.ssh/config` names it
/// `lab`.
struct Fixture {
    host: Host,
    home: tempfile::TempDir,
}

impl Fixture {
    /// A Host that takes a fresh key, with quick keepalives.
    fn with_key(distro: Distro) -> Option<Fixture> {
        let fixture = Fixture::start(distro, &HostOptions::default())?;
        let ssh = fixture.home.path().join(".ssh");
        let key = ssh.join("id_lab");
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .expect("run ssh-keygen");
        assert!(status.success());
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        fixture
            .host
            .authorize_key(TEST_USER, public.trim())
            .expect("authorize the key");
        fixture.write_config(
            "    IdentityFile ~/.ssh/id_lab\n    IdentitiesOnly yes\n    IdentityAgent none\n",
        );
        Some(fixture)
    }

    fn start(distro: Distro, options: &HostOptions) -> Option<Fixture> {
        if !neno_test_hosts::enabled() {
            eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
            return None;
        }
        let host = Host::start_with(distro, options).expect("start the Host");
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".ssh")).unwrap();
        Some(Fixture { host, home })
    }

    /// Writes `~/.ssh/config` with `lab` and `settings`, and quick
    /// keepalives.
    fn write_config(&self, settings: &str) {
        std::fs::write(
            self.home.path().join(".ssh/config"),
            format!(
                "Host lab\n    HostName 127.0.0.1\n    Port {}\n    User {TEST_USER}\n{QUICK_SSH}{settings}",
                self.host.ssh_addr().port()
            ),
        )
        .unwrap();
    }

    fn options(&self, client: &str) -> ConnectionOptions {
        ConnectionOptions {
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
            releases: HostSessionsOptions {
                client: ClientRelease::new(release_under_test(), OLDEST_SUPPORTED_SERVER)
                    .expect("a Client Release"),
                install: InstallOptions::default(),
                bridge: BridgeOptions {
                    client: ClientIdentity::new(client),
                    request_timeout: TIMEOUT,
                    ..BridgeOptions::default()
                },
                answers: None,
            },
            reconnect: quick(),
            passwords: Passwords::new(),
            system_ssh: None,
        }
    }

    fn open(&self, prompter: Arc<dyn Prompter>) -> Connection {
        Connection::open(ConfigHost::alias("lab"), prompter, self.options("desk"))
    }

    /// Runs a shell script on the Host as `user` and returns its stdout.
    fn sh(&self, user: &str, script: &str) -> String {
        let output = self.host.exec(user, &["sh", "-c", script]).expect("exec");
        assert!(output.status.success(), "{script}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Kills every bridge process on the Host: the far ends of links the
    /// Client has given up on, so nothing still in them can arrive late.
    fn kill_bridges(&self) {
        // The pattern is put together at run time, so this script's own
        // command line doesn't match it.
        self.sh(
            "root",
            "pattern=' bridge'; pattern=\"$pattern --stdio\"; \
             for p in /proc/[0-9]*; do \
               c=$(tr '\\0' ' ' < $p/cmdline 2>/dev/null) || continue; \
               case \"$c\" in *\"$pattern\"*) kill -KILL ${p#/proc/} 2>/dev/null;; esac; \
             done; true",
        );
    }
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

/// The Connection's state now, then every change.
fn record_states(connection: &Connection) -> Arc<Mutex<Vec<ConnectionState>>> {
    let mut states = connection.states();
    let seen = Arc::new(Mutex::new(vec![states.borrow_and_update().clone()]));
    let sink = seen.clone();
    tokio::spawn(async move {
        while states.changed().await.is_ok() {
            let state = states.borrow_and_update().clone();
            sink.lock().unwrap().push(state);
        }
    });
    seen
}

async fn wait_for_state(
    connection: &Connection,
    what: &str,
    matches: impl Fn(&ConnectionState) -> bool,
) -> ConnectionState {
    let mut states = connection.states();
    match tokio::time::timeout(TIMEOUT, states.wait_for(|state| matches(state))).await {
        Ok(Ok(state)) => state.clone(),
        _ => panic!("never {what}; the state is {:?}", connection.state()),
    }
}

fn sized(cols: u16, rows: u16) -> AttachOptions {
    AttachOptions {
        cols,
        rows,
        ..AttachOptions::default()
    }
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

/// Waits for `session` to notice its link dropped, then to attach again
/// and catch up.
async fn wait_for_relink(session: &mut AttachedSession) {
    wait_for_event(session, "the link dropping", |e| {
        matches!(e, SessionEvent::Reconnecting { .. })
    })
    .await;
    wait_for_event(session, "the catch-up", |e| {
        matches!(e, SessionEvent::CaughtUp { .. })
    })
    .await;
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

/// On every distribution: the network drops under two attached Sessions.
/// Heartbeats notice, input is refused, the Connection reconnects with
/// backoff once the network is back, both Sessions catch up with what they
/// missed, and input typed into the dying link is never sent again.
fn reconnects_after_a_network_cut(distro: Distro) {
    let Some(fixture) = Fixture::with_key(distro) else {
        return;
    };
    runtime().block_on(async {
        let connection = fixture.open(Arc::new(Answers::default()));
        let states = record_states(&connection);
        connection.connected().await.expect("connected");
        {
            let recorded = tokio::time::timeout(TIMEOUT, async {
                while !states.lock().unwrap().contains(&ConnectionState::Connected) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await;
            let states = states.lock().unwrap().clone();
            assert!(recorded.is_ok(), "{states:?}");
            let position = |wanted: ConnectionState| states.iter().position(|s| *s == wanted);
            let steps = [
                position(ConnectionState::Connecting),
                position(ConnectionState::Authenticating),
                position(ConnectionState::Installing),
                position(ConnectionState::Connected),
            ];
            assert!(
                steps.iter().all(Option::is_some) && steps.is_sorted(),
                "{states:?}"
            );
        }
        let first = connection
            .create_session(&NewSession::default())
            .await
            .unwrap();
        let second = connection
            .create_session(&NewSession::default())
            .await
            .unwrap();
        let mut typing = connection
            .attach(&first.session_id, sized(80, 24))
            .await
            .unwrap();
        let mut ticking = connection
            .attach(&second.session_id, sized(80, 24))
            .await
            .unwrap();
        run(&mut typing, "echo before-$((1+1))", "before-2").await;
        run(
            &mut ticking,
            "for i in $(seq 1 30); do echo tick-$i; sleep 0.3; done",
            "tick-1",
        )
        .await;
        let generation = typing.generation();

        // The network goes. Input typed now goes into a dead link.
        fixture.host.cut_network().unwrap();
        let cut_at = Instant::now();
        let _ = typing.input(b"touch /tmp/uncertain-input\n".to_vec());
        wait_for_event(&mut typing, "the link dropping", |e| {
            matches!(e, SessionEvent::Reconnecting { .. })
        })
        .await;
        let detected_after = cut_at.elapsed();
        assert!(
            detected_after < Duration::from_secs(10),
            "{detected_after:?}"
        );
        assert_eq!(
            typing.input(b"echo refused\n".to_vec()),
            Err(InputError::NotConnected)
        );
        wait_for_state(
            &connection,
            "reconnecting",
            |state| matches!(state, ConnectionState::Reconnecting { attempt, .. } if *attempt >= 2),
        )
        .await;
        assert!(connection.list_sessions().await.is_err());

        // The far end of the dead link goes too, so nothing in it can
        // still arrive; then the network comes back.
        fixture.kill_bridges();
        fixture.host.restore_network().unwrap();
        wait_for_event(&mut typing, "the catch-up", |e| {
            matches!(e, SessionEvent::CaughtUp { .. })
        })
        .await;
        assert!(typing.in_control());
        assert_eq!(typing.generation(), generation);
        assert_eq!(connection.state(), ConnectionState::Connected);
        run(
            &mut typing,
            "test -e /tmp/uncertain-input || echo absent-$((3+3))",
            "absent-6",
        )
        .await;
        assert_eq!(digest_agrees(&mut typing).await, Some(true));

        // The other Session missed ticks while the link was down; it
        // catches up with them.
        let caught_up = wait_for_event(&mut ticking, "the catch-up", |e| {
            matches!(e, SessionEvent::CaughtUp { .. })
        })
        .await;
        assert_eq!(
            caught_up,
            SessionEvent::CaughtUp {
                method: SyncMethod::Replay
            }
        );
        wait_for_text(&mut ticking, "tick-30").await;
        for tick in 1..=30 {
            assert!(
                screen(&ticking)
                    .lines()
                    .any(|line| line.trim_end() == format!("tick-{tick}")),
                "tick-{tick} missing:\n{}",
                screen(&ticking)
            );
        }
        assert_eq!(digest_agrees(&mut ticking).await, Some(true));
        assert_eq!(connection.list_sessions().await.unwrap().len(), 2);
        connection.disconnect().await;
    });
}

#[test]
fn reconnects_after_a_network_cut_on_almalinux_8() {
    reconnects_after_a_network_cut(Distro::AlmaLinux8);
}

#[test]
fn reconnects_after_a_network_cut_on_almalinux_9() {
    reconnects_after_a_network_cut(Distro::AlmaLinux9);
}

#[test]
fn reconnects_after_a_network_cut_on_ubuntu_20_04() {
    reconnects_after_a_network_cut(Distro::Ubuntu2004);
}

#[test]
fn reconnects_after_a_network_cut_on_ubuntu_24_04() {
    reconnects_after_a_network_cut(Distro::Ubuntu2404);
}

#[test]
fn reconnects_after_a_network_cut_on_debian_11() {
    reconnects_after_a_network_cut(Distro::Debian11);
}

#[test]
fn reconnects_after_a_network_cut_on_centos_7() {
    reconnects_after_a_network_cut(Distro::CentOS7);
}

/// Types into `session` and waits for the output, `rounds` times; returns
/// the slowest round trip. Also lists the Sessions each time.
async fn slowest_round_trip(
    connection: &Connection,
    session: &mut AttachedSession,
    rounds: u32,
    offset: u32,
) -> Duration {
    let mut slowest = Duration::ZERO;
    for round in 0..rounds {
        let n = offset + round;
        let started = Instant::now();
        run(
            session,
            &format!("echo rt-$(({n}+1000))"),
            &format!("rt-{}", n + 1000),
        )
        .await;
        connection.list_sessions().await.expect("list the Sessions");
        slowest = slowest.max(started.elapsed());
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    slowest
}

/// Two Hosts, one Client, one thread: cutting one Host's network, then
/// freezing it, never slows the other, while the first keeps trying to
/// reconnect, and comes back each time.
#[test]
fn two_hosts_one_cut_never_delays_the_other_on_almalinux_9() {
    let (Some(cut), Some(steady)) = (
        Fixture::with_key(Distro::AlmaLinux9),
        Fixture::with_key(Distro::AlmaLinux9),
    ) else {
        return;
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let answers: Arc<dyn Prompter> = Arc::new(Answers::default());
        let flaky = cut.open(answers.clone());
        let stable = steady.open(answers);
        flaky.connected().await.expect("connected");
        stable.connected().await.expect("connected");
        let id = flaky.create_session(&NewSession::default()).await.unwrap();
        let mut away = flaky.attach(&id.session_id, sized(80, 24)).await.unwrap();
        let id = stable.create_session(&NewSession::default()).await.unwrap();
        let mut here = stable.attach(&id.session_id, sized(80, 24)).await.unwrap();
        let before = slowest_round_trip(&stable, &mut here, 3, 0).await;

        // The network goes: links go silent, connects are refused.
        let states = record_states(&flaky);
        cut.host.cut_network().unwrap();
        let during_cut = slowest_round_trip(&stable, &mut here, 35, 100).await;
        let states = states.lock().unwrap().clone();
        let attempts = states
            .iter()
            .filter_map(|state| match state {
                ConnectionState::Reconnecting { attempt, .. } => Some(*attempt),
                _ => None,
            })
            .max();
        assert!(attempts >= Some(2), "{states:?}");
        cut.host.restore_network().unwrap();
        wait_for_relink(&mut away).await;
        run(&mut away, "echo back-$((1+1))", "back-2").await;

        // The Host freezes: links go silent, connects hang in the
        // handshake.
        let states = record_states(&flaky);
        cut.host.pause().unwrap();
        let during_pause = slowest_round_trip(&stable, &mut here, 25, 200).await;
        let states = states.lock().unwrap().clone();
        assert!(
            states
                .iter()
                .any(|state| matches!(state, ConnectionState::Reconnecting { .. })),
            "{states:?}"
        );
        cut.host.unpause().unwrap();
        wait_for_relink(&mut away).await;
        run(&mut away, "echo back-$((2+2))", "back-4").await;

        assert_eq!(stable.state(), ConnectionState::Connected);
        let limit = Duration::from_secs(1);
        assert!(
            during_cut < limit && during_pause < limit,
            "round trips: {before:?} before, {during_cut:?} during the cut, \
             {during_pause:?} while frozen"
        );
    });
}

/// sshd asking keyboard-interactive rounds: the account's password, then a
/// one-time code.
const KEYBOARD_INTERACTIVE: &[&str] = &[
    "-o",
    "ChallengeResponseAuthentication=yes",
    "-o",
    "KbdInteractiveAuthentication=yes",
];

const CODE: &str = "135791";

/// Seconds the Host takes to refuse an empty one-time code: more than
/// `ConnectTimeout` in [`QUICK_SSH`].
const SLOW_REFUSAL: u32 = 4;

fn unique_password() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("Pw-{nanos:x}-{}", std::process::id())
}

/// Sets the account's password, and makes sshd's PAM stack ask for the
/// one-time code [`CODE`] after it (`pam_stress` asks, `pam_exec` checks).
/// A missing code is refused only after [`SLOW_REFUSAL`], longer than the
/// Client's connect timeout, as a loaded Host may take (PAM's own failure
/// delay is 2 s).
fn require_password_and_code(fixture: &Fixture, password: &str) {
    let script = format!(
        r#"set -e
printf '%s:%s\n' {TEST_USER} '{password}' | chpasswd
cat > /usr/local/bin/neno-expect <<'END'
#!/bin/sh
answer=$(tr -d '\000')
[ -n "$answer" ] || sleep {SLOW_REFUSAL}
[ "$answer" = "$1" ]
END
chmod 755 /usr/local/bin/neno-expect
{{
echo 'auth requisite pam_unix.so'
echo 'auth requisite pam_stress.so'
echo 'auth requisite pam_exec.so type=auth expose_authtok quiet /usr/local/bin/neno-expect {CODE}'
echo 'auth sufficient pam_permit.so'
cat /etc/pam.d/sshd
}} > /tmp/sshd.pam
mv /tmp/sshd.pam /etc/pam.d/sshd
"#
    );
    fixture.sh("root", &script);
}

/// Cuts the Host's network until the Connection notices, then restores
/// it.
async fn drop_link(fixture: &Fixture, connection: &Connection) {
    fixture.host.cut_network().unwrap();
    wait_for_state(connection, "reconnecting", |state| {
        matches!(state, ConnectionState::Reconnecting { .. })
    })
    .await;
    fixture.host.restore_network().unwrap();
}

/// Reconnecting with multi-factor logins: the password comes from memory,
/// the one-time code is asked again. A code not given leaves the
/// Connection needing authentication, without retrying by itself, until
/// asked to.
#[test]
fn asks_again_only_for_the_one_time_code_on_almalinux_9() {
    let options = HostOptions {
        sshd_args: KEYBOARD_INTERACTIVE.iter().map(|a| a.to_string()).collect(),
        ..HostOptions::default()
    };
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9, &options) else {
        return;
    };
    let password = unique_password();
    require_password_and_code(&fixture, &password);
    fixture.write_config(
        "    PubkeyAuthentication no\n    PreferredAuthentications keyboard-interactive\n",
    );
    let answers = Arc::new(Answers {
        password,
        code: CODE.to_owned(),
        ..Answers::default()
    });
    runtime().block_on(async {
        let connection = fixture.open(answers.clone());
        connection.connected().await.expect("connected");
        assert_eq!((answers.passwords_asked(), answers.codes_asked()), (1, 1));
        let id = connection
            .create_session(&NewSession::default())
            .await
            .unwrap();
        let mut session = connection
            .attach(&id.session_id, sized(80, 24))
            .await
            .unwrap();

        drop_link(&fixture, &connection).await;
        wait_for_relink(&mut session).await;
        assert_eq!(connection.state(), ConnectionState::Connected);
        assert_eq!((answers.passwords_asked(), answers.codes_asked()), (1, 2));
        run(&mut session, "echo mfa-$((2*3))", "mfa-6").await;

        // This time the user doesn't give the code.
        answers.cancel_codes.store(true, Ordering::SeqCst);
        drop_link(&fixture, &connection).await;
        let state = wait_for_state(&connection, "needing authentication", |state| {
            matches!(state, ConnectionState::AuthenticationRequired { .. })
        })
        .await;
        assert!(state.error().is_some());
        let asked = answers.codes_asked();
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(matches!(
            connection.state(),
            ConnectionState::AuthenticationRequired { .. }
        ));
        assert_eq!(answers.codes_asked(), asked, "it retried by itself");
        assert_eq!(
            session.input(b"echo refused\n".to_vec()),
            Err(InputError::NotConnected)
        );

        answers.cancel_codes.store(false, Ordering::SeqCst);
        connection.retry();
        connection.connected().await.expect("connected again");
        wait_for_event(&mut session, "the catch-up", |e| {
            matches!(e, SessionEvent::CaughtUp { .. })
        })
        .await;
        run(&mut session, "echo mfa-$((3*3))", "mfa-9").await;
        assert_eq!(
            answers.passwords_asked(),
            1,
            "the password came from memory"
        );
    });
}

/// A password login: reconnecting uses the password from memory.
#[test]
fn reuses_the_password_after_a_network_cut_on_almalinux_9() {
    let options = HostOptions {
        sshd_args: vec!["-o".to_owned(), "PasswordAuthentication=yes".to_owned()],
        ..HostOptions::default()
    };
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9, &options) else {
        return;
    };
    let password = unique_password();
    fixture.sh(
        "root",
        &format!("printf '%s:%s\\n' {TEST_USER} '{password}' | chpasswd"),
    );
    fixture.write_config("    PubkeyAuthentication no\n    PreferredAuthentications password\n");
    let answers = Arc::new(Answers {
        password,
        ..Answers::default()
    });
    runtime().block_on(async {
        let connection = fixture.open(answers.clone());
        connection.connected().await.expect("connected");
        assert_eq!(answers.passwords_asked(), 1);
        let id = connection
            .create_session(&NewSession::default())
            .await
            .unwrap();
        let mut session = connection
            .attach(&id.session_id, sized(80, 24))
            .await
            .unwrap();

        drop_link(&fixture, &connection).await;
        wait_for_relink(&mut session).await;
        run(&mut session, "echo pw-$((4*4))", "pw-16").await;
        assert_eq!(answers.passwords_asked(), 1, "asked again");
    });
}
