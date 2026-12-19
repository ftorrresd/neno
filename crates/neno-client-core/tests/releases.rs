//! Releases side by side on the container Hosts (Seam 1, ADR 0009): a
//! newer Client offers to Update an older `neno-server`, Sessions keep the
//! Release that started them and are served by its bridge, an older Client
//! keeps using its own Release, a Host below the Client's floor must be
//! Updated, and Releases no Session uses are deleted. Sessions come onto
//! the newer Release by a Move or, Interrupted, by Recovery, with the older
//! Release's binary exporting their screens; Clients sync with a Session
//! of a Release with another snapshot format through plain terminal output.
//!
//! Two Releases: `NENO_SERVER_BIN` (this tree's, the newer) and
//! `NENO_OLDER_SERVER_BIN` (older): this tree built with another identity
//! and claiming another libghostty-vt snapshot format, or a Release built
//! from a release tag, which may use the same format (the compatibility
//! matrix, `cargo xtask ci compat`, runs these tests against each). Gated:
//! runs only with `NENO_CONTAINER_TESTS=1`; `cargo xtask ci compat` builds
//! the Releases and sets all three. Each test's name ends with the distro it runs
//! on (see AGENTS.md). Needs `ssh-keygen`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use neno_client_core::bridge::{
    AttachOptions, AttachedSession, BridgeError, BridgeOptions, ClientIdentity, NewSession,
    SessionEvent, SessionState, SessionSummary,
};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::connection::{Connection, ConnectionOptions, ReconnectPolicy};
use neno_client_core::install::{InstallOptions, InstallOutcome, ServerRelease};
use neno_client_core::releases::{
    Availability, ClientRelease, HostSessions, HostSessionsOptions, MoveOffer,
    OLDEST_SUPPORTED_SERVER, ReleaseError, UpdateDecision,
};
use neno_client_core::ssh::{
    BoxFuture, HostKeyDecision, LocalAccount, NewHostKey, Passwords, Prompter, SshConfig,
};
use neno_proto::{ErrorCode, SyncMethod};
use neno_test_hosts::{Distro, Host, TEST_USER};

const TIMEOUT: Duration = Duration::from_secs(30);

/// Trusts every host key; asks nothing else.
struct Trusting;

impl Prompter for Trusting {
    fn confirm_new_host_key<'a>(&'a self, _key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        Box::pin(async { HostKeyDecision::Trust })
    }
}

/// A Release's binary, read once, and its libghostty-vt snapshot format.
fn release_from(path: &Path) -> (ServerRelease, String) {
    let output = Command::new(path).arg("version").output().expect("run it");
    let identity = String::from_utf8(output.stdout).unwrap();
    let field = |name: &str| {
        identity
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .unwrap_or_else(|| panic!("no {name:?} line in:\n{identity}"))
            .to_owned()
    };
    let release = ServerRelease::from_binary(field("release-id: "), std::fs::read(path).unwrap())
        .expect("a Release");
    (release, field("snapshot-format: "))
}

/// A started Host whose account is `lab` in a fresh `~/.ssh/config`, and
/// the two Releases.
struct Fixture {
    host: Host,
    home: tempfile::TempDir,
    older: ServerRelease,
    newer: ServerRelease,
    /// Whether the two Releases' snapshot formats differ, so neither the
    /// newer Release nor its Client can read the older one's snapshots.
    formats_differ: bool,
}

impl Fixture {
    fn start(distro: Distro) -> Option<Fixture> {
        if !neno_test_hosts::enabled() {
            eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
            return None;
        }
        let (older, older_format) = release_from(&neno_test_hosts::older_server_bin());
        let (newer, newer_format) = release_from(&neno_test_hosts::server_bin());
        assert!(
            neno_proto::release::compare(older.release_id(), newer.release_id()).is_lt(),
            "NENO_OLDER_SERVER_BIN ({}) must be older than NENO_SERVER_BIN ({})",
            older.release_id(),
            newer.release_id()
        );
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
        Some(Fixture {
            host,
            home,
            older,
            newer,
            formats_differ: older_format != newer_format,
        })
    }

    /// A Client of the older Release.
    fn older_client(&self) -> ClientRelease {
        ClientRelease::new(self.older.clone(), OLDEST_SUPPORTED_SERVER).unwrap()
    }

    /// A Client of the newer Release that supports the older one.
    fn newer_client(&self) -> ClientRelease {
        ClientRelease::new(self.newer.clone(), OLDEST_SUPPORTED_SERVER).unwrap()
    }

    /// A Client of the newer Release that no longer supports the older one.
    fn newer_client_with_raised_floor(&self) -> ClientRelease {
        ClientRelease::new(self.newer.clone(), self.newer.release_id()).unwrap()
    }

    /// Where this desktop keeps its answers to Update questions.
    fn answers(&self) -> PathBuf {
        self.home.path().join(".local/state/neno/updates.json")
    }

    /// Connects to `lab` over a new SSH connection and opens its Sessions
    /// as `client` would.
    async fn open(&self, client: ClientRelease) -> HostSessions {
        let resolved = ConfigHost::alias("lab")
            .resolve(&self.ssh_config())
            .unwrap();
        let connection = neno_client_core::ssh::connect(&resolved.target, Arc::new(Trusting))
            .await
            .expect("log in");
        HostSessions::open(Arc::new(connection), "lab", self.sessions_options(client))
            .await
            .expect("open the Host's Sessions")
    }

    /// Connects to `lab` as `client` would, through a Connection (which
    /// reattaches Sessions by itself), and waits until it is connected.
    async fn connect(&self, client: ClientRelease) -> Connection {
        let options = ConnectionOptions {
            ssh_config: self.ssh_config(),
            releases: self.sessions_options(client),
            reconnect: ReconnectPolicy::default(),
            passwords: Passwords::new(),
            system_ssh: None,
        };
        let connection = Connection::open(ConfigHost::alias("lab"), Arc::new(Trusting), options);
        tokio::time::timeout(TIMEOUT, connection.connected())
            .await
            .expect("connected in time")
            .expect("connected");
        connection
    }

    fn ssh_config(&self) -> SshConfig {
        SshConfig {
            path: self.home.path().join(".ssh/config"),
            local: LocalAccount {
                user: "alice".to_owned(),
                home: self.home.path().to_owned(),
                uid: 1000,
                host_name: "desk.example.org".to_owned(),
            },
            neno_known_hosts: self.home.path().join("neno/known_hosts"),
        }
    }

    fn sessions_options(&self, client: ClientRelease) -> HostSessionsOptions {
        HostSessionsOptions {
            client,
            install: InstallOptions::default(),
            bridge: BridgeOptions {
                client: ClientIdentity::new("desk"),
                request_timeout: TIMEOUT,
                ..BridgeOptions::default()
            },
            answers: Some(self.answers()),
        }
    }

    /// Runs a shell script on the Host as `user` and returns its stdout.
    fn sh(&self, user: &str, script: &str) -> String {
        let output = self.host.exec(user, &["sh", "-c", script]).expect("exec");
        assert!(output.status.success(), "{script}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// The Release directories on the Host.
    fn releases_on_host(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .sh(TEST_USER, "ls ~/.local/share/neno/releases")
            .lines()
            .map(str::to_owned)
            .collect();
        ids.sort();
        ids
    }

    /// Kills the Session's worker with SIGKILL, as a crash would: the
    /// Session is Interrupted.
    fn kill_worker(&self, session_id: &str) {
        // `[w]orker` keeps the loop's own processes from matching.
        self.sh(
            "root",
            &format!(
                "for p in /proc/[0-9]*; do \
                 if tr '\\0' ' ' < $p/cmdline 2>/dev/null | grep -q '[w]orker --session {session_id}'; \
                 then kill -KILL ${{p#/proc/}}; fi; done"
            ),
        );
    }

    /// Whether a process runs on the Host (a zombie doesn't).
    fn alive(&self, pid: u32) -> bool {
        let state = self.sh(
            "root",
            &format!("cut -d' ' -f3 /proc/{pid}/stat 2>/dev/null || true"),
        );
        !matches!(state.trim(), "" | "Z" | "X")
    }

    /// The command lines of the Host's `bridge` processes.
    fn bridges_on_host(&self) -> Vec<String> {
        self.sh(
            "root",
            "for p in /proc/[0-9]*; do tr '\\0' ' ' < $p/cmdline 2>/dev/null; echo; done",
        )
        .lines()
        .filter(|line| line.contains(" bridge --stdio"))
        .map(str::to_owned)
        .collect()
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn sorted(ids: &[&str]) -> Vec<String> {
    let mut ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
    ids.sort();
    ids
}

fn screen(session: &AttachedSession) -> String {
    session
        .terminal()
        .map(|terminal| terminal.text_with_scrollback().unwrap())
        .unwrap_or_default()
}

/// Types `command` and waits for `output`.
async fn run(session: &mut AttachedSession, command: &str, output: &str) {
    session
        .input(format!("{command}\n").into_bytes())
        .expect("type");
    let found = tokio::time::timeout(TIMEOUT, async {
        while !screen(session).contains(output) {
            if session.next_event().await.is_none() {
                return;
            }
        }
    })
    .await;
    assert!(
        found.is_ok() && screen(session).contains(output),
        "{output:?} never showed up; the screen:\n{}",
        screen(session)
    );
}

/// The Release the Session's shell runs on, and its PID, as the shell
/// reports them.
async fn release_and_shell(session: &mut AttachedSession, marker: &str) -> String {
    run(
        session,
        &format!("echo {marker}=$NENO_RELEASE_ID/$$"),
        &format!("{marker}=0"),
    )
    .await;
    screen(session)
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(&format!("{marker}=")))
        .expect("the answer")
        .trim()
        .to_owned()
}

/// The number a command printed after `marker=`.
async fn number(session: &mut AttachedSession, marker: &str, command: &str) -> u32 {
    run(session, command, &format!("{marker}=")).await;
    let pattern = format!("{marker}=");
    let parsed = |session: &AttachedSession| {
        screen(session)
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix(&pattern))
            .and_then(|rest| rest.trim().parse::<u32>().ok())
    };
    let found = tokio::time::timeout(TIMEOUT, async {
        while parsed(session).is_none() {
            if session.next_event().await.is_none() {
                return;
            }
        }
    })
    .await;
    assert!(found.is_ok(), "no number after {marker}=");
    parsed(session).unwrap()
}

/// Applies events until one matches, and returns it.
async fn wait_for_event(
    session: &mut AttachedSession,
    what: &str,
    matches: impl Fn(&SessionEvent) -> bool,
) -> SessionEvent {
    let found = tokio::time::timeout(TIMEOUT, async {
        while let Some(event) = session.next_event().await {
            if matches(&event) {
                return Some(event);
            }
        }
        None
    })
    .await;
    match found {
        Ok(Some(event)) => event,
        _ => panic!("no {what}"),
    }
}

/// Whether the worker's terminal and the replica agree, by digest.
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

/// Waits until the Host lists the Session as Interrupted.
async fn until_interrupted(sessions: &HostSessions, session_id: &str) {
    let interrupted = tokio::time::timeout(TIMEOUT, async {
        loop {
            let listed = sessions.list_sessions().await.unwrap();
            if find(&listed, session_id).state == SessionState::Interrupted {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    assert!(interrupted.is_ok(), "{session_id} never became Interrupted");
}

/// A Session of `older`'s Release whose saved screen holds `first-42` only
/// in a snapshot in that Release's snapshot format (it was Recovered on
/// that Release once) and `second-44` in the journal after it. Detached.
async fn older_session_with_a_snapshot(fixture: &Fixture, older: &HostSessions) -> String {
    let created = older.create_session(&NewSession::default()).await.unwrap();
    let id = created.session_id;
    let mut session = older.attach(&id, sized()).await.unwrap();
    run(&mut session, "echo first-$((6*7))", "first-42").await;
    session.detach(TIMEOUT).await.unwrap();
    fixture.kill_worker(&id);
    until_interrupted(older, &id).await;
    // Recovering writes a snapshot of the screen at once.
    let mut session = older.attach(&id, sized()).await.unwrap();
    run(&mut session, "echo second-$((4*11))", "second-44").await;
    assert!(screen(&session).contains("first-42"));
    session.detach(TIMEOUT).await.unwrap();
    id
}

fn sized() -> AttachOptions {
    AttachOptions {
        cols: 80,
        rows: 24,
        ..AttachOptions::default()
    }
}

fn find<'a>(listed: &'a [SessionSummary], id: &str) -> &'a SessionSummary {
    listed
        .iter()
        .find(|session| session.session_id == id)
        .unwrap_or_else(|| panic!("{id} isn't listed: {listed:?}"))
}

/// An older Host is offered an Update; declining keeps new Sessions on the
/// old Release and isn't asked again; Updating keeps running Sessions on
/// their Release, each served by its own Release's bridge, and puts new
/// ones on the new Release; the old Release goes once its last Session
/// has Ended.
fn updates_while_sessions_keep_their_release(distro: Distro) {
    let Some(fixture) = Fixture::start(distro) else {
        return;
    };
    let old = fixture.older.release_id().to_owned();
    let new = fixture.newer.release_id().to_owned();
    runtime().block_on(async {
        // An older Client has a Session running on the Host.
        let older = fixture.open(fixture.older_client()).await;
        assert_eq!(older.decision(), UpdateDecision::UpToDate);
        let first = older.create_session(&NewSession::default()).await.unwrap();
        assert_eq!(first.release_id, old);
        let mut session = older.attach(&first.session_id, sized()).await.unwrap();
        let before = release_and_shell(&mut session, "before").await;
        assert!(before.starts_with(&format!("{old}/")), "{before}");
        session.detach(TIMEOUT).await.unwrap();
        older.close().await;

        // The newer Client asks first, and changes nothing meanwhile.
        let newer = fixture.open(fixture.newer_client()).await;
        assert_eq!(
            newer.decision(),
            UpdateDecision::Ask {
                installed: old.clone(),
                update_to: new.clone(),
            }
        );
        assert_eq!(fixture.releases_on_host(), [old.as_str()]);
        let pending = newer.create_session(&NewSession::default()).await.unwrap();
        assert_eq!(
            pending.release_id, old,
            "new Sessions stay on the old Release"
        );

        // Declined: not asked again by this Client release.
        newer.decline_update(false).await.unwrap();
        newer.close().await;
        let newer = fixture.open(fixture.newer_client()).await;
        assert!(
            matches!(
                newer.decision(),
                UpdateDecision::Declined {
                    never_ask: false,
                    ..
                }
            ),
            "{:?}",
            newer.decision()
        );
        assert_eq!(newer.release_for_new_sessions(), Some(old.clone()));
        assert_eq!(fixture.releases_on_host(), [old.as_str()]);

        // An Update on request, at any time.
        let installed = newer.update().await.unwrap();
        assert_eq!(installed.outcome, InstallOutcome::Installed);
        assert_eq!(newer.decision(), UpdateDecision::UpToDate);
        assert_eq!(fixture.releases_on_host(), sorted(&[&old, &new]));
        let fresh = newer.create_session(&NewSession::default()).await.unwrap();
        assert_eq!(fresh.release_id, new);

        // The older Sessions keep running on their Release, served by its
        // bridge, next to the new one's.
        let mut session = newer.attach(&first.session_id, sized()).await.unwrap();
        assert_eq!(release_and_shell(&mut session, "after").await, before);
        let mut other = newer.attach(&fresh.session_id, sized()).await.unwrap();
        let on_new = release_and_shell(&mut other, "fresh").await;
        assert!(on_new.starts_with(&format!("{new}/")), "{on_new}");
        let bridges = fixture.bridges_on_host();
        for release in [&old, &new] {
            assert!(
                bridges
                    .iter()
                    .any(|b| b.contains(&format!("/releases/{release}/neno-server bridge"))),
                "no bridge of {release}: {bridges:?}"
            );
        }
        // A bridge won't serve another Release's running Session.
        let error = newer
            .bridge_of(&new)
            .await
            .unwrap()
            .attach(&first.session_id, sized())
            .await
            .unwrap_err();
        assert_eq!(error.code(), Some(ErrorCode::OtherRelease), "{error}");
        let listed = newer.list_sessions().await.unwrap();
        assert!(
            listed
                .iter()
                .all(|s| newer.availability(&s.release_id).is_attachable()),
            "{listed:?}"
        );
        session.detach(TIMEOUT).await.unwrap();
        other.detach(TIMEOUT).await.unwrap();
        newer.close().await;

        // Updated: nothing to ask any more.
        let newer = fixture.open(fixture.newer_client()).await;
        assert_eq!(newer.decision(), UpdateDecision::UpToDate);

        // The old Release stays while a Session uses it, and goes with the
        // last one.
        newer.terminate_session(&pending.session_id).await.unwrap();
        assert_eq!(fixture.releases_on_host(), sorted(&[&old, &new]));
        newer.terminate_session(&first.session_id).await.unwrap();
        assert_eq!(fixture.releases_on_host(), [new.as_str()]);
        assert_eq!(newer.installed_releases(), [new.as_str()]);
        newer.terminate_session(&fresh.session_id).await.unwrap();
    });
}

#[test]
fn updates_while_sessions_keep_their_release_on_almalinux_8() {
    updates_while_sessions_keep_their_release(Distro::AlmaLinux8);
}

#[test]
fn updates_while_sessions_keep_their_release_on_almalinux_9() {
    updates_while_sessions_keep_their_release(Distro::AlmaLinux9);
}

#[test]
fn updates_while_sessions_keep_their_release_on_ubuntu_20_04() {
    updates_while_sessions_keep_their_release(Distro::Ubuntu2004);
}

#[test]
fn updates_while_sessions_keep_their_release_on_ubuntu_24_04() {
    updates_while_sessions_keep_their_release(Distro::Ubuntu2404);
}

#[test]
fn updates_while_sessions_keep_their_release_on_debian_11() {
    updates_while_sessions_keep_their_release(Distro::Debian11);
}

#[test]
fn updates_while_sessions_keep_their_release_on_centos_7() {
    updates_while_sessions_keep_their_release(Distro::CentOS7);
}

/// An older Client on a Host that has a newer Release: it installs and
/// uses its own, labels the newer Sessions, and deletes nothing newer.
#[test]
fn an_older_client_uses_its_own_release_on_almalinux_9() {
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9) else {
        return;
    };
    let old = fixture.older.release_id().to_owned();
    let new = fixture.newer.release_id().to_owned();
    runtime().block_on(async {
        let newer = fixture.open(fixture.newer_client()).await;
        let newer_session = newer.create_session(&NewSession::default()).await.unwrap();
        assert_eq!(newer_session.release_id, new);
        newer.close().await;

        let older = fixture.open(fixture.older_client()).await;
        assert_eq!(older.decision(), UpdateDecision::UpToDate);
        assert_eq!(older.release_for_new_sessions(), Some(old.clone()));
        assert_eq!(fixture.releases_on_host(), sorted(&[&old, &new]));
        let own = older.create_session(&NewSession::default()).await.unwrap();
        assert_eq!(own.release_id, old);

        let listed = older.list_sessions().await.unwrap();
        let label = older.availability(&find(&listed, &newer_session.session_id).release_id);
        assert_eq!(
            label,
            Availability::NeedsNewerClient {
                release: new.clone()
            }
        );
        assert_eq!(label.to_string(), format!("needs neno {new} or newer"));
        match older.attach(&newer_session.session_id, sized()).await {
            Err(ReleaseError::NotAttachable { availability, .. }) => {
                assert_eq!(availability, label)
            }
            other => panic!("expected NotAttachable, got {other:?}"),
        }
        let mut session = older.attach(&own.session_id, sized()).await.unwrap();
        let shell = release_and_shell(&mut session, "own").await;
        assert!(shell.starts_with(&format!("{old}/")), "{shell}");
        session.detach(TIMEOUT).await.unwrap();
        older.close().await;

        // The newer Client attaches the older Client's Session through the
        // older Release's bridge.
        let newer = fixture.open(fixture.newer_client()).await;
        assert_eq!(newer.decision(), UpdateDecision::UpToDate);
        let mut session = newer.attach(&own.session_id, sized()).await.unwrap();
        assert_eq!(release_and_shell(&mut session, "again").await, shell);
        session.detach(TIMEOUT).await.unwrap();
        assert_eq!(fixture.releases_on_host(), sorted(&[&old, &new]));
    });
}

/// A Host whose newest Release is below the Client's floor must be Updated
/// before it can be used; then its older Sessions are listed but can't be
/// attached.
#[test]
fn a_host_below_the_floor_must_be_updated_on_almalinux_9() {
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9) else {
        return;
    };
    let old = fixture.older.release_id().to_owned();
    let new = fixture.newer.release_id().to_owned();
    runtime().block_on(async {
        let older = fixture.open(fixture.older_client()).await;
        let old_session = older.create_session(&NewSession::default()).await.unwrap();
        older.close().await;

        let newer = fixture.open(fixture.newer_client_with_raised_floor()).await;
        assert_eq!(
            newer.decision(),
            UpdateDecision::Required {
                installed: old.clone(),
                update_to: new.clone(),
                oldest_supported: new.clone(),
            }
        );
        assert_eq!(newer.release_for_new_sessions(), None);
        let required = |result: Result<(), ReleaseError>| match result {
            Err(ReleaseError::UpdateRequired { installed, .. }) => assert_eq!(installed, old),
            other => panic!("expected UpdateRequired, got {other:?}"),
        };
        required(newer.list_sessions().await.map(drop));
        required(newer.create_session(&NewSession::default()).await.map(drop));
        required(newer.decline_update(true).await);
        assert_eq!(fixture.releases_on_host(), [old.as_str()]);

        newer.update().await.unwrap();
        assert_eq!(newer.release_for_new_sessions(), Some(new.clone()));
        let listed = newer.list_sessions().await.unwrap();
        let availability = newer.availability(&find(&listed, &old_session.session_id).release_id);
        assert_eq!(
            availability,
            Availability::BelowFloor {
                release: old.clone(),
                oldest_supported: new.clone(),
            }
        );
        match newer.attach(&old_session.session_id, sized()).await {
            Err(ReleaseError::NotAttachable { availability, .. }) => {
                assert!(!availability.is_attachable())
            }
            other => panic!("expected NotAttachable, got {other:?}"),
        }
        let fresh = newer.create_session(&NewSession::default()).await.unwrap();
        assert_eq!(fresh.release_id, new);
        // The older Session still runs, and keeps its Release.
        assert_eq!(fixture.releases_on_host(), sorted(&[&old, &new]));

        // It can still be terminated; then its Release goes.
        newer
            .terminate_session(&old_session.session_id)
            .await
            .unwrap();
        assert_eq!(fixture.releases_on_host(), [new.as_str()]);
        // A refusal from a bridge is a bridge error, as usual.
        match newer.attach("0123456789abcdef", sized()).await {
            Err(ReleaseError::NoSuchSession { .. }) => {}
            Err(ReleaseError::Bridge(BridgeError::Refused(error))) => {
                assert_eq!(error.code(), ErrorCode::NoSuchSession)
            }
            other => panic!("expected NoSuchSession, got {other:?}"),
        }
    });
}

/// A Session of the older Release is Moved onto the newer one once the
/// user confirms: its programs end, the older Release's binary exports its
/// screen (whose snapshot the newer can't read) for the newer one, and the
/// older Release is deleted once nothing uses it.
fn moves_a_session_onto_the_newer_release(distro: Distro) {
    let Some(fixture) = Fixture::start(distro) else {
        return;
    };
    let old = fixture.older.release_id().to_owned();
    let new = fixture.newer.release_id().to_owned();
    runtime().block_on(async {
        let older = fixture.open(fixture.older_client()).await;
        let id = older_session_with_a_snapshot(&fixture, &older).await;
        let mut session = older.attach(&id, sized()).await.unwrap();
        let shell = number(&mut session, "shell", "echo shell=$$").await;
        // A program that ignores the hang-up.
        let sleeper = number(
            &mut session,
            "sleeper",
            "nohup sleep 1000 >/dev/null 2>&1 & echo sleeper=$!",
        )
        .await;
        session.detach(TIMEOUT).await.unwrap();
        older.close().await;

        let newer = fixture.open(fixture.newer_client()).await;
        newer.update().await.unwrap();
        let listed = newer.list_sessions().await.unwrap();
        let offer = newer
            .move_offer(find(&listed, &id))
            .expect("a Move is offered");
        assert_eq!(
            offer,
            MoveOffer {
                session_id: id.clone(),
                from: old.clone(),
                to: new.clone(),
            }
        );
        assert_eq!(offer.action(), format!("Move to neno-server {new}"));
        // The same from what was last heard of the Session (a Tab's).
        assert_eq!(newer.known_move_offer(&id), Some(offer.clone()));
        assert!(
            offer.warning().contains("ends the programs running in it"),
            "{}",
            offer.warning()
        );
        // A Session on the newest Release has nowhere to go.
        let fresh = newer.create_session(&NewSession::default()).await.unwrap();
        assert_eq!(newer.move_offer(&fresh), None);
        // Nothing happens until the user confirms.
        assert!(fixture.alive(shell) && fixture.alive(sleeper));

        let moved = newer.move_session(offer.confirm()).await.expect("Move");

        assert_eq!(moved.session_id, id);
        assert_eq!(moved.release_id, new);
        assert_eq!(moved.state, SessionState::Running);
        assert!(!fixture.alive(shell), "the old shell still runs");
        assert!(!fixture.alive(sleeper), "a program in it still runs");
        assert_eq!(fixture.releases_on_host(), [new.as_str()]);
        let listed = newer.list_sessions().await.unwrap();
        assert_eq!(find(&listed, &id).release_id, new);
        assert_eq!(newer.move_offer(find(&listed, &id)), None);
        assert_eq!(newer.known_move_offer(&id), None);

        let mut session = newer.attach(&id, sized()).await.unwrap();
        run(&mut session, "echo after-$((5*5))", "after-25").await;
        let text = screen(&session);
        for expected in [
            "first-42",
            "second-44",
            &format!("This Session was moved to neno-server {new}; its programs stopped."),
        ] {
            assert!(text.contains(expected), "no {expected:?} in:\n{text}");
        }
        let shell = release_and_shell(&mut session, "moved").await;
        assert!(shell.starts_with(&format!("{new}/")), "{shell}");
        session.detach(TIMEOUT).await.unwrap();
        newer.terminate_session(&id).await.unwrap();
        newer.terminate_session(&fresh.session_id).await.unwrap();
    });
}

#[test]
fn moves_a_session_onto_the_newer_release_on_almalinux_8() {
    moves_a_session_onto_the_newer_release(Distro::AlmaLinux8);
}

#[test]
fn moves_a_session_onto_the_newer_release_on_almalinux_9() {
    moves_a_session_onto_the_newer_release(Distro::AlmaLinux9);
}

#[test]
fn moves_a_session_onto_the_newer_release_on_ubuntu_20_04() {
    moves_a_session_onto_the_newer_release(Distro::Ubuntu2004);
}

#[test]
fn moves_a_session_onto_the_newer_release_on_ubuntu_24_04() {
    moves_a_session_onto_the_newer_release(Distro::Ubuntu2404);
}

#[test]
fn moves_a_session_onto_the_newer_release_on_debian_11() {
    moves_a_session_onto_the_newer_release(Distro::Debian11);
}

#[test]
fn moves_a_session_onto_the_newer_release_on_centos_7() {
    moves_a_session_onto_the_newer_release(Distro::CentOS7);
}

/// A Session attached through a Connection while its Client Moves it comes
/// back by itself on the newer Release: its channel drops with the old
/// worker, and it attaches again through the newer Release's bridge.
#[test]
fn a_session_attached_through_a_connection_follows_its_move_on_almalinux_9() {
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9) else {
        return;
    };
    let new = fixture.newer.release_id().to_owned();
    runtime().block_on(async {
        let older = fixture.open(fixture.older_client()).await;
        let created = older.create_session(&NewSession::default()).await.unwrap();
        let id = created.session_id;
        let mut session = older.attach(&id, sized()).await.unwrap();
        run(&mut session, "echo before-$((6*7))", "before-42").await;
        session.detach(TIMEOUT).await.unwrap();
        older.close().await;

        let connection = fixture.connect(fixture.newer_client()).await;
        let sessions = connection.sessions().expect("the Host's Sessions");
        sessions.update().await.unwrap();
        let mut session = connection.attach(&id, sized()).await.unwrap();
        run(&mut session, "echo attached-$((5*5))", "attached-25").await;
        let listed = connection.list_sessions().await.unwrap();
        let offer = sessions.move_offer(find(&listed, &id)).expect("a Move");
        sessions.move_session(offer.confirm()).await.expect("Move");

        wait_for_event(&mut session, "Reconnecting", |e| {
            matches!(e, SessionEvent::Reconnecting { .. })
        })
        .await;
        wait_for_event(&mut session, "the catch-up on the new worker", |e| {
            matches!(e, SessionEvent::CaughtUp { .. })
        })
        .await;
        run(&mut session, "echo after-$((4*11))", "after-44").await;
        let text = screen(&session);
        for expected in [
            "before-42",
            "attached-25",
            &format!("This Session was moved to neno-server {new}; its programs stopped."),
        ] {
            assert!(text.contains(expected), "no {expected:?} in:\n{text}");
        }
        let shell = release_and_shell(&mut session, "moved").await;
        assert!(shell.starts_with(&format!("{new}/")), "{shell}");
        session.detach(TIMEOUT).await.unwrap();
        connection.terminate_session(&id).await.unwrap();
        connection.disconnect().await;
    });
}

/// An Interrupted Session of the older Release is Recovered onto the newer
/// one when attached, with the screen the older Release's binary exports,
/// and the older Release goes once nothing uses it.
fn recovers_interrupted_sessions_onto_the_newest_release(distro: Distro) {
    let Some(fixture) = Fixture::start(distro) else {
        return;
    };
    let old = fixture.older.release_id().to_owned();
    let new = fixture.newer.release_id().to_owned();
    runtime().block_on(async {
        let older = fixture.open(fixture.older_client()).await;
        let id = older_session_with_a_snapshot(&fixture, &older).await;
        fixture.kill_worker(&id);
        until_interrupted(&older, &id).await;
        older.close().await;

        let newer = fixture.open(fixture.newer_client()).await;
        newer.update().await.unwrap();
        let listed = newer.list_sessions().await.unwrap();
        let interrupted = find(&listed, &id);
        assert_eq!(interrupted.release_id, old);
        assert_eq!(interrupted.state, SessionState::Interrupted);
        // Nothing runs in it to end: attaching Recovers it onto the newest
        // Release anyway.
        assert_eq!(newer.move_offer(interrupted), None);

        let mut session = newer.attach(&id, sized()).await.unwrap();
        run(&mut session, "echo after-$((5*5))", "after-25").await;
        let text = screen(&session);
        for expected in [
            "first-42",
            "second-44",
            &format!("It now runs on neno-server {new}, not {old}."),
        ] {
            assert!(text.contains(expected), "no {expected:?} in:\n{text}");
        }
        let shell = release_and_shell(&mut session, "recovered").await;
        assert!(shell.starts_with(&format!("{new}/")), "{shell}");
        let listed = newer.list_sessions().await.unwrap();
        assert_eq!(find(&listed, &id).release_id, new);
        assert_eq!(fixture.releases_on_host(), [new.as_str()]);
        session.detach(TIMEOUT).await.unwrap();
        newer.terminate_session(&id).await.unwrap();
    });
}

#[test]
fn recovers_interrupted_sessions_onto_the_newest_release_on_almalinux_8() {
    recovers_interrupted_sessions_onto_the_newest_release(Distro::AlmaLinux8);
}

#[test]
fn recovers_interrupted_sessions_onto_the_newest_release_on_almalinux_9() {
    recovers_interrupted_sessions_onto_the_newest_release(Distro::AlmaLinux9);
}

#[test]
fn recovers_interrupted_sessions_onto_the_newest_release_on_ubuntu_20_04() {
    recovers_interrupted_sessions_onto_the_newest_release(Distro::Ubuntu2004);
}

#[test]
fn recovers_interrupted_sessions_onto_the_newest_release_on_ubuntu_24_04() {
    recovers_interrupted_sessions_onto_the_newest_release(Distro::Ubuntu2404);
}

#[test]
fn recovers_interrupted_sessions_onto_the_newest_release_on_debian_11() {
    recovers_interrupted_sessions_onto_the_newest_release(Distro::Debian11);
}

#[test]
fn recovers_interrupted_sessions_onto_the_newest_release_on_centos_7() {
    recovers_interrupted_sessions_onto_the_newest_release(Distro::CentOS7);
}

/// When the Release that saved a Session's screen is gone, the newer one
/// Recovers what it can read itself: with another snapshot format, the
/// output saved after the snapshot it can't read, with a warning; with the
/// same format, all of it.
#[test]
fn recovers_what_it_can_read_when_the_older_release_is_gone_on_almalinux_9() {
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9) else {
        return;
    };
    let old = fixture.older.release_id().to_owned();
    let new = fixture.newer.release_id().to_owned();
    runtime().block_on(async {
        let older = fixture.open(fixture.older_client()).await;
        let id = older_session_with_a_snapshot(&fixture, &older).await;
        fixture.kill_worker(&id);
        until_interrupted(&older, &id).await;
        older.close().await;
        fixture.sh(
            TEST_USER,
            &format!("rm -rf ~/.local/share/neno/releases/{old}"),
        );

        let newer = fixture.open(fixture.newer_client()).await;
        assert_eq!(newer.decision(), UpdateDecision::UpToDate);
        let mut session = newer.attach(&id, sized()).await.unwrap();
        run(&mut session, "echo after-$((5*5))", "after-25").await;
        let text = screen(&session);
        assert!(text.contains("second-44"), "{text}");
        let warning = format!("Warning: neno-server {old} is gone; part of the screen is lost.");
        if fixture.formats_differ {
            assert!(!text.contains("first-42"), "{text}");
            assert!(text.contains(&warning), "no {warning:?} in:\n{text}");
        } else {
            assert!(text.contains("first-42"), "{text}");
            assert!(!text.contains("Warning:"), "{text}");
        }
        let shell = release_and_shell(&mut session, "recovered").await;
        assert!(shell.starts_with(&format!("{new}/")), "{shell}");
        session.detach(TIMEOUT).await.unwrap();
        newer.terminate_session(&id).await.unwrap();
    });
}

/// A Client attaching a Session of a Release with another snapshot format
/// catches up through plain terminal output (of one with its own format,
/// through a snapshot), and the live output after that is exact: the
/// worker's terminal and the Client's replica agree.
#[test]
fn syncs_through_plain_terminal_output_across_snapshot_formats_on_almalinux_9() {
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9) else {
        return;
    };
    runtime().block_on(async {
        let older = fixture.open(fixture.older_client()).await;
        let created = older.create_session(&NewSession::default()).await.unwrap();
        let id = created.session_id;
        let mut session = older.attach(&id, sized()).await.unwrap();
        run(
            &mut session,
            "printf '\\033[1;31m%s\\033[0m\\n' $(seq -f 'line-%g' 1 300)",
            "line-300",
        )
        .await;
        session.detach(TIMEOUT).await.unwrap();
        older.close().await;

        // The newer Client, not Updating: the Session stays on its Release.
        let newer = fixture.open(fixture.newer_client()).await;
        let mut session = newer.attach(&id, sized()).await.unwrap();
        let caught_up = wait_for_event(&mut session, "the catch-up", |e| {
            matches!(e, SessionEvent::CaughtUp { .. })
        })
        .await;
        let method = if fixture.formats_differ {
            SyncMethod::PlainOutput
        } else {
            SyncMethod::Snapshot
        };
        assert_eq!(caught_up, SessionEvent::CaughtUp { method });
        let text = screen(&session);
        assert!(
            text.contains("line-1\n") && text.contains("line-300"),
            "{text}"
        );
        assert_eq!(digest_agrees(&mut session).await, Some(true));

        // Live output after that point is exact.
        run(
            &mut session,
            "printf '\\033[42m%s\\033[K\\033[0m\\n\\033[4;11H%s\\n' live moved-$((2*3))",
            "moved-6",
        )
        .await;
        session.resize(100, 30).unwrap();
        run(&mut session, "seq -f 'wide-%g' 1 50", "wide-50").await;
        assert_eq!(digest_agrees(&mut session).await, Some(true));
        session.detach(TIMEOUT).await.unwrap();
        newer.terminate_session(&id).await.unwrap();
    });
}
