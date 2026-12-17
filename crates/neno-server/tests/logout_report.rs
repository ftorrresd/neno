//! The client core explains Sessions that didn't survive a logout: a
//! Session whose worker stopped while its Host kept running comes with what
//! `neno-server doctor` finds on the Host (`Bridge::logout_report`). Real
//! bridges, started locally in a sandbox; the container test in
//! neno-client-core (`diagnostics.rs`) adds a Host whose logind ends
//! processes at logout.

mod common;

use std::time::Duration;

use common::{Sandbox, TIMEOUT, kill};
use neno_client_core::bridge::{
    Bridge, BridgeOptions, ClientIdentity, Interruption, Launcher, NewSession, SessionState,
};
use neno_client_core::diagnostics::Severity;

fn launcher(sandbox: &Sandbox) -> Launcher {
    Launcher::Local {
        program: common::server_bin().into(),
        env: sandbox
            .env()
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    }
}

async fn start(sandbox: &Sandbox) -> Bridge {
    let options = BridgeOptions {
        client: ClientIdentity::new("desk"),
        request_timeout: TIMEOUT,
        ..BridgeOptions::default()
    };
    Bridge::start(launcher(sandbox), options)
        .await
        .expect("start the bridge")
}

async fn create(bridge: &Bridge, sandbox: &Sandbox) -> String {
    let session = bridge
        .create_session(&NewSession::default())
        .await
        .expect("create a Session");
    sandbox.track(&session.session_id);
    session.session_id
}

/// Stops the Session's worker with `signal`, as a host policy would at
/// logout, and waits until the bridge lists it Interrupted.
async fn stop_worker(bridge: &Bridge, sandbox: &Sandbox, session: &str, signal: &str) {
    kill(sandbox.worker_pid(session).unwrap(), signal);
    let interrupted = tokio::time::timeout(TIMEOUT, async {
        loop {
            let sessions = bridge.list_sessions().await.unwrap();
            if sessions.iter().any(|listed| {
                listed.session_id == session && listed.state == SessionState::Interrupted
            }) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(interrupted.is_ok(), "the Session never became Interrupted");
}

#[tokio::test]
async fn a_session_stopped_while_the_host_kept_running_comes_with_the_doctors_findings() {
    let sandbox = Sandbox::booted();
    let bridge = start(&sandbox).await;
    let session = create(&bridge, &sandbox).await;
    assert_eq!(
        bridge.logout_report().await.unwrap(),
        None,
        "nothing to explain while the Session runs"
    );

    stop_worker(&bridge, &sandbox, &session, "TERM").await;
    let report = bridge
        .logout_report()
        .await
        .unwrap()
        .expect("the stopped Session is reported");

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
    // What the doctor says about logind depends on this machine; that it
    // says it doesn't.
    let logout = report
        .findings
        .iter()
        .find(|finding| finding.check == "logout")
        .unwrap_or_else(|| panic!("the doctor's logout check: {report:#?}"));
    assert!(!logout.summary.is_empty());
    assert!(
        report
            .causes()
            .all(|finding| finding.severity != Severity::Ok
                && ["logout", "pam"].contains(&finding.check.as_str())),
        "causes are the logout policies that aren't fine: {report:#?}"
    );
}

#[tokio::test]
async fn a_killed_worker_is_reported_too_but_a_reboot_is_not() {
    let sandbox = Sandbox::booted();
    let bridge = start(&sandbox).await;
    let killed = create(&bridge, &sandbox).await;
    stop_worker(&bridge, &sandbox, &killed, "KILL").await;

    let report = bridge.logout_report().await.unwrap().expect("a report");
    assert_eq!(report.sessions.len(), 1, "{report:#?}");
    assert_eq!(report.sessions[0].interruption, Some(Interruption::Killed));

    sandbox.reboot();
    let bridge = start(&sandbox).await;
    let listed = bridge.list_sessions().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].interruption, Some(Interruption::Reboot));
    assert_eq!(bridge.logout_report().await.unwrap(), None);
}
