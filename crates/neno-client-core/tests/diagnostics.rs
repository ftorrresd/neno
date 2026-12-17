//! A Session that doesn't survive a logout, explained (Seam 1): on a Host
//! whose systemd-logind ends users' processes at logout, the client core's
//! `HostSessions::logout_report` returns the lost Session together with
//! `neno-server doctor`'s finding that explains it. On a Host without such
//! a policy the Session is still reported, with no cause.
//!
//! The containers run no systemd: the Host is made to look like one whose
//! logind is configured with `KillUserProcesses=yes` (`/run/systemd/system`
//! and a logind.conf drop-in), and the logout is played by sending the
//! Session's worker SIGTERM, as logind does to a login's processes.
//!
//! Gated: runs only with `NENO_CONTAINER_TESTS=1` and needs
//! `NENO_SERVER_BIN` (`cargo xtask ci hosts` sets both). Each test's name
//! ends with the distro it runs on (see AGENTS.md). Needs `ssh-keygen`.

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use neno_client_core::bridge::{
    BridgeOptions, ClientIdentity, Interruption, NewSession, SessionState,
};
use neno_client_core::config::Host as ConfigHost;
use neno_client_core::diagnostics::{LogoutReport, Severity};
use neno_client_core::install::{InstallOptions, ServerRelease};
use neno_client_core::releases::{ClientRelease, HostSessions, HostSessionsOptions};
use neno_client_core::ssh::{
    BoxFuture, HostKeyDecision, LocalAccount, NewHostKey, Prompter, SshConfig,
};
use neno_test_hosts::{Distro, Host, HostOptions, TEST_USER};

const TIMEOUT: Duration = Duration::from_secs(30);

/// Trusts every host key; asks nothing else.
struct Trusting;

impl Prompter for Trusting {
    fn confirm_new_host_key<'a>(&'a self, _key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        Box::pin(async { HostKeyDecision::Trust })
    }
}

/// A started Host, and a home whose `~/.ssh/config` names it `lab`.
struct Fixture {
    host: Host,
    home: tempfile::TempDir,
}

impl Fixture {
    fn start(distro: Distro, options: HostOptions) -> Option<Fixture> {
        if !neno_test_hosts::enabled() {
            eprintln!("skipped: set NENO_CONTAINER_TESTS=1 (or run `cargo xtask ci hosts`)");
            return None;
        }
        let host = Host::start_with(distro, &options).expect("start the Host");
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

    /// Logs in to `lab` and opens its Sessions, as the Client does.
    async fn open(&self) -> HostSessions {
        let ssh_config = SshConfig {
            path: self.home.path().join(".ssh/config"),
            local: LocalAccount {
                user: "alice".to_owned(),
                home: self.home.path().to_owned(),
                uid: 1000,
                host_name: "desk.example.org".to_owned(),
            },
            neno_known_hosts: self.home.path().join("neno/known_hosts"),
        };
        let resolved = ConfigHost::alias("lab").resolve(&ssh_config).unwrap();
        let connection = neno_client_core::ssh::connect(&resolved.target, Arc::new(Trusting))
            .await
            .expect("log in");
        let client = ClientRelease::new(
            release_under_test(),
            neno_client_core::releases::OLDEST_SUPPORTED_SERVER,
        )
        .unwrap();
        let options = HostSessionsOptions {
            client,
            install: InstallOptions::default(),
            bridge: BridgeOptions {
                client: ClientIdentity::new("desk"),
                request_timeout: TIMEOUT,
                ..BridgeOptions::default()
            },
            answers: Some(self.home.path().join(".local/state/neno/updates.json")),
        };
        HostSessions::open(Arc::new(connection), "lab", options)
            .await
            .expect("open the Host's Sessions")
    }

    /// The logout: every Session worker of the account gets SIGTERM. (No
    /// pkill in the images; the pattern is split so this shell doesn't
    /// match itself.)
    fn log_out(&self) {
        let script = r#"for p in /proc/[0-9]*; do
  c=$(tr '\0' ' ' < "$p/cmdline" 2>/dev/null) || continue
  case "$c" in *"neno-server wo""rker"*) kill -TERM "${p#/proc/}"; n=$((n+1)) ;; esac
done
echo "${n:-0}""#;
        let output = self.host.exec(TEST_USER, &["sh", "-c", script]).unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "1");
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

/// Creates a Session, logs out, and returns what a fresh login reports.
async fn lose_a_session(fixture: &Fixture) -> (String, LogoutReport) {
    let sessions = fixture.open().await;
    let session = sessions
        .create_session(&NewSession::default())
        .await
        .expect("create a Session")
        .session_id;
    assert_eq!(sessions.logout_report().await.unwrap(), None);
    sessions.close().await;

    fixture.log_out();

    let sessions = fixture.open().await;
    let interrupted = tokio::time::timeout(TIMEOUT, async {
        loop {
            let listed = sessions.list_sessions().await.unwrap();
            if listed.iter().any(|listed| {
                listed.session_id == session && listed.state == SessionState::Interrupted
            }) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    assert!(interrupted.is_ok(), "the Session never became Interrupted");
    let report = sessions
        .logout_report()
        .await
        .unwrap()
        .expect("the lost Session is reported");
    sessions.close().await;
    (session, report)
}

#[test]
fn a_session_lost_at_logout_is_explained_by_logind_on_almalinux_9() {
    let options = HostOptions {
        root_setup: Some(
            "mkdir -p /run/systemd/system /etc/systemd/logind.conf.d && \
             printf '[Login]\\nKillUserProcesses=yes\\n' \
               > /etc/systemd/logind.conf.d/90-kill.conf"
                .to_owned(),
        ),
        ..HostOptions::default()
    };
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9, options) else {
        return;
    };

    let (session, report) = runtime().block_on(lose_a_session(&fixture));

    let [lost] = &report.sessions[..] else {
        panic!("one Session: {report:#?}");
    };
    assert_eq!(lost.session_id, session);
    assert!(
        matches!(
            lost.interruption,
            Some(Interruption::Stopped { at: Some(_) })
        ),
        "{lost:?}"
    );
    let causes: Vec<_> = report.causes().collect();
    let [cause] = &causes[..] else {
        panic!("one cause: {report:#?}");
    };
    assert_eq!(cause.check, "logout");
    assert_eq!(cause.severity, Severity::Error);
    assert!(cause.summary.contains("KillUserProcesses=yes"), "{cause:?}");
    assert!(cause.explanation.contains("KillExcludeUsers"), "{cause:?}");
}

#[test]
fn a_session_lost_without_a_logout_policy_has_no_cause_on_almalinux_9() {
    let Some(fixture) = Fixture::start(Distro::AlmaLinux9, HostOptions::default()) else {
        return;
    };

    let (session, report) = runtime().block_on(lose_a_session(&fixture));

    assert_eq!(report.sessions.len(), 1, "{report:#?}");
    assert_eq!(report.sessions[0].session_id, session);
    assert_eq!(report.causes().count(), 0, "{report:#?}");
    assert!(
        report
            .findings
            .iter()
            .any(|finding| finding.check == "logout"),
        "the doctor's findings come along: {report:#?}"
    );
}
