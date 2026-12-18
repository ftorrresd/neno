//! Moving a Session onto a newer Release (ADR 0009) through a bridge: the
//! programs running in it end, and it is Recovered on the bridge's Release
//! with its screen, scrollback and history, under a banner that says so.
//!
//! A sandbox has one Release, the debug `neno-server`, so a Session of an
//! older Release is one whose record names an older Release. Moves between
//! two real Releases, where the older one's binary exports the screen, are
//! tested on the container Hosts (`neno-client-core`'s `tests/releases.rs`).

mod common;

use std::time::Duration;

use common::{Sandbox, TIMEOUT, is_running};
use neno_client_core::bridge::{
    AttachOptions, AttachedSession, Bridge, BridgeOptions, ClientIdentity, Launcher, NewSession,
    SessionEvent, SessionState,
};
use neno_proto::ErrorCode;

async fn connect(sandbox: &Sandbox) -> Bridge {
    let launcher = Launcher::Local {
        program: common::server_bin().into(),
        env: sandbox
            .env()
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    };
    let options = BridgeOptions {
        client: ClientIdentity::new("desk"),
        request_timeout: TIMEOUT,
        ..BridgeOptions::default()
    };
    Bridge::start(launcher, options)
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

fn sized() -> AttachOptions {
    AttachOptions {
        cols: 80,
        rows: 24,
        ..AttachOptions::default()
    }
}

/// The replica's screen, scrollback included.
fn screen(session: &AttachedSession) -> String {
    session
        .terminal()
        .map(|terminal| terminal.text_with_scrollback().unwrap())
        .unwrap_or_default()
}

/// Applies events until the screen passes `check`.
async fn until_screen(session: &mut AttachedSession, what: &str, check: impl Fn(&str) -> bool) {
    let found = tokio::time::timeout(TIMEOUT, async {
        while !check(&screen(session)) {
            if session.next_event().await.is_none() {
                return;
            }
        }
    })
    .await;
    assert!(
        found.is_ok() && check(&screen(session)),
        "no {what}; the screen:\n{}",
        screen(session)
    );
}

/// Types a command and waits for `output`.
async fn run(session: &mut AttachedSession, command: &str, output: &str) {
    session
        .input(format!("{command}\n").into_bytes())
        .expect("type");
    until_screen(session, output, |text| text.contains(output)).await;
}

/// The number a command printed after `marker=`.
async fn number(session: &mut AttachedSession, marker: &str, command: &str) -> u32 {
    run(session, command, &format!("{marker}=")).await;
    let pattern = format!("{marker}=");
    until_screen(session, "the whole number", |text| {
        text.lines()
            .rev()
            .find_map(|line| line.strip_prefix(&pattern))
            .is_some_and(|rest| rest.trim().parse::<u32>().is_ok())
    })
    .await;
    screen(session)
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(&pattern))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

/// Polls `check` without blocking the runtime.
async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let waited = tokio::time::timeout(TIMEOUT, async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(waited.is_ok(), "timed out waiting for {what}");
}

/// Makes the Session's record name `release`, as if that Release had
/// started it.
fn pretend_release(sandbox: &Sandbox, session: &str, release: &str) {
    let path = sandbox.session_dir(session).unwrap().join("session.json");
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    record["release_id"] = release.into();
    std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
}

#[tokio::test]
async fn a_session_of_an_older_release_is_moved_with_its_screen_and_history_and_its_programs_end() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox).await;
    let own = bridge.server().release_id.clone();
    let id = create(&bridge, &sandbox).await;
    let mut session = bridge.attach(&id, sized()).await.unwrap();
    run(&mut session, "echo before-move-$((6*7))", "before-move-42").await;
    let shell = number(&mut session, "shell", "echo shell=$$").await;
    // A program that ignores the hang-up.
    let sleeper = number(
        &mut session,
        "sleeper",
        "nohup sleep 1000 >/dev/null 2>&1 & echo sleeper=$!",
    )
    .await;
    assert!(is_running(sleeper));
    pretend_release(&sandbox, &id, "0.0.1-0.older");

    let moved = bridge.move_session(&id).await.expect("Move");

    assert_eq!(moved.session_id, id);
    assert_eq!(moved.release_id, own);
    assert_eq!(moved.state, SessionState::Running);
    assert_eq!(sandbox.record(&id).unwrap()["release_id"], own.as_str());
    // Its programs ended; the Client attached to it lost its connection.
    until("the old shell and its programs to end", || {
        !is_running(shell) && !is_running(sleeper)
    })
    .await;
    let closed = tokio::time::timeout(TIMEOUT, async {
        loop {
            match session.next_event().await {
                Some(SessionEvent::Closed { .. }) | None => return,
                Some(SessionEvent::Ended { .. }) => panic!("a Move is not an end"),
                Some(_) => {}
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "the attached Client never heard");

    // The screen and history came back with a new shell, under a banner.
    let mut again = bridge.attach(&id, sized()).await.unwrap();
    until_screen(&mut again, "the banner", |text| {
        text.contains(&format!(
            "This Session was moved to neno-server {own}; its programs stopped."
        ))
    })
    .await;
    let text = screen(&again);
    assert!(text.contains("before-move-42"), "{text}");
    assert!(!text.contains("It now runs on"), "{text}");
    let new_shell = number(&mut again, "again", "echo again=$$").await;
    assert_ne!(new_shell, shell);
    again.input(b"\x1b[A\x1b[A".to_vec()).unwrap();
    until_screen(&mut again, "the command before the Move", |text| {
        text.lines()
            .last()
            .is_some_and(|line| line.contains("nohup sleep 1000"))
    })
    .await;
}

#[tokio::test]
async fn an_interrupted_session_of_an_older_release_is_just_recovered_here() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox).await;
    let own = bridge.server().release_id.clone();
    let id = create(&bridge, &sandbox).await;
    let mut session = bridge.attach(&id, sized()).await.unwrap();
    run(&mut session, "echo saved-$((3*3))", "saved-9").await;
    session.detach(TIMEOUT).await.unwrap();
    pretend_release(&sandbox, &id, "0.0.1-0.older");
    sandbox.reboot();
    let bridge = connect(&sandbox).await;

    let moved = bridge.move_session(&id).await.expect("Move");

    assert_eq!(moved.release_id, own);
    assert_eq!(moved.state, SessionState::Running);
    let mut again = bridge.attach(&id, sized()).await.unwrap();
    until_screen(&mut again, "the old screen", |text| {
        text.contains("saved-9") && text.contains("was moved to neno-server")
    })
    .await;
}

#[tokio::test]
async fn a_session_is_moved_only_onto_a_newer_release() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox).await;
    let id = create(&bridge, &sandbox).await;
    let shell = sandbox.shell_pid_of(&id).unwrap();

    let refused = |error: neno_client_core::bridge::BridgeError| error.code();
    let same = bridge.move_session(&id).await.unwrap_err();
    assert_eq!(refused(same), Some(ErrorCode::InvalidArgument));
    pretend_release(&sandbox, &id, "9.0.0");
    let newer = bridge.move_session(&id).await.unwrap_err();
    assert_eq!(refused(newer), Some(ErrorCode::InvalidArgument));
    let unknown = bridge.move_session("0123456789abcdef").await.unwrap_err();
    assert_eq!(refused(unknown), Some(ErrorCode::NoSuchSession));
    let invalid = bridge.move_session("../etc").await.unwrap_err();
    assert_eq!(refused(invalid), Some(ErrorCode::InvalidArgument));

    // Nothing was stopped.
    assert!(is_running(shell));
}
