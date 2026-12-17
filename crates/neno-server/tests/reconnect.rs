//! A Connection (`neno_client_core::connection`) reconnecting by itself,
//! with its bridges started locally in a sandbox instead of over SSH: a
//! dropped link is played by killing the Connection's bridge processes.
//! The container tests in neno-client-core cut real networks; these run in
//! every `cargo test`.

mod common;

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Sandbox, TIMEOUT, kill};
use neno_client_core::bridge::{
    AttachOptions, AttachedSession, Bridge, BridgeError, BridgeOptions, ClientIdentity, InputError,
    Launcher, NewSession, SessionEvent,
};
use neno_client_core::connection::{Connection, ConnectionState, ReconnectPolicy};
use neno_client_core::releases::ReleaseError;
use neno_proto::{ErrorCode, SyncMethod};

/// The environment variable that marks one Connection's bridge processes.
const TAG: &str = "NENO_TEST_CONNECTION";

/// Bridges started with this sandbox's environment, marked with `tag`.
fn launcher(sandbox: &Sandbox, tag: &str) -> Launcher {
    let mut env: Vec<_> = sandbox
        .env()
        .into_iter()
        .map(|(name, value)| (name.into(), value))
        .collect();
    env.push((TAG.into(), tag.into()));
    Launcher::Local {
        program: common::server_bin().into(),
        env,
    }
}

fn options(name: &str) -> BridgeOptions {
    BridgeOptions {
        client: ClientIdentity::new(name),
        request_timeout: TIMEOUT,
        ..BridgeOptions::default()
    }
}

/// Retries quickly, and checks the link often.
fn quick() -> ReconnectPolicy {
    ReconnectPolicy {
        first_delay: Duration::from_millis(100),
        max_delay: Duration::from_millis(400),
        heartbeat_interval: Duration::from_millis(500),
        heartbeat_timeout: Duration::from_secs(2),
    }
}

/// A tag no other test in this process uses.
fn unique_tag(name: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!("{name}-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// A Connection of the Client `name`, connected, and the tag that marks
/// its bridges.
async fn open(sandbox: &Sandbox, name: &str) -> (Connection, String) {
    let tag = unique_tag(name);
    let connection = Connection::over(launcher(sandbox, &tag), options(name), quick());
    connection.connected().await.expect("connected");
    (connection, tag)
}

/// The link of the Connection tagged `tag` drops: every bridge process it
/// started dies at once.
fn drop_link(tag: &str) {
    let marker = format!("{TAG}={tag}");
    let mut killed = 0;
    for entry in fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(environ) = fs::read(entry.path().join("environ")) else {
            continue;
        };
        if environ
            .split(|&byte| byte == 0)
            .any(|var| var == marker.as_bytes())
        {
            kill(pid, "KILL");
            killed += 1;
        }
    }
    assert!(killed > 0, "no bridge of {tag} to kill");
}

async fn create(connection: &Connection, sandbox: &Sandbox) -> String {
    let session = connection
        .create_session(&NewSession::default())
        .await
        .expect("create a Session");
    sandbox.track(&session.session_id);
    session.session_id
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
        .map(|terminal| terminal.screen_text().unwrap())
        .unwrap_or_default()
}

/// Applies events until the replica's screen holds `text`; returns the
/// events seen on the way.
async fn wait_for_text(session: &mut AttachedSession, text: &str) -> Vec<SessionEvent> {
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
    seen
}

/// Applies events until one matches, and returns it.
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

/// Waits until the Connection's state matches.
async fn wait_for_state(
    connection: &Connection,
    what: &str,
    matches: impl Fn(&ConnectionState) -> bool,
) -> ConnectionState {
    let mut states = connection.states();
    let waited = tokio::time::timeout(TIMEOUT, states.wait_for(|state| matches(state))).await;
    match waited {
        Ok(Ok(state)) => state.clone(),
        _ => panic!("never {what}; the state is {:?}", connection.state()),
    }
}

/// Every state the Connection goes through from now on.
fn record_states(connection: &Connection) -> Arc<Mutex<Vec<ConnectionState>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut states = connection.states();
    let sink = seen.clone();
    tokio::spawn(async move {
        while states.changed().await.is_ok() {
            let state = states.borrow_and_update().clone();
            sink.lock().unwrap().push(state);
        }
    });
    seen
}

/// The link drops: the Connection reconnects by itself, the attached
/// Session catches up with what it missed, and nothing typed while the link
/// was going down is sent again.
#[tokio::test]
async fn reconnects_after_the_link_drops_and_the_session_catches_up() {
    let sandbox = Sandbox::new();
    let (connection, tag) = open(&sandbox, "desk").await;
    assert_eq!(connection.state(), ConnectionState::Connected);
    assert!(connection.server().is_some());
    let id = create(&connection, &sandbox).await;
    let mut session = connection.attach(&id, sized(80, 24)).await.expect("attach");
    run(&mut session, "echo before-$((1+1))", "before-2").await;
    let generation = session.generation();
    let states = record_states(&connection);

    // The link drops. The Session hasn't heard yet, so this input goes out
    // into a link that is already gone: whether it arrived is uncertain.
    drop_link(&tag);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _ = session.input(b"echo uncertain-$((3+3))\n".to_vec());

    wait_for_event(&mut session, "the link dropping", |e| {
        matches!(e, SessionEvent::Reconnecting { .. })
    })
    .await;
    assert!(!session.is_attached());
    assert_eq!(
        session.input(b"echo refused\n".to_vec()),
        Err(InputError::NotConnected)
    );

    // The Connection comes back by itself, and the Session catches up from
    // where it was.
    let caught_up = wait_for_event(&mut session, "the catch-up", |e| {
        matches!(e, SessionEvent::CaughtUp { .. })
    })
    .await;
    assert_eq!(
        caught_up,
        SessionEvent::CaughtUp {
            method: SyncMethod::Replay
        }
    );
    wait_for_state(&connection, "connected", |state| {
        *state == ConnectionState::Connected
    })
    .await;
    let states = states.lock().unwrap().clone();
    assert!(
        matches!(
            states.as_slice(),
            [
                ConnectionState::Reconnecting { .. },
                ..,
                ConnectionState::Connected
            ]
        ),
        "{states:?}"
    );
    assert!(session.in_control());
    assert_eq!(session.generation(), generation);
    run(&mut session, "echo after-$((2+2))", "after-4").await;
    assert!(
        !screen(&session).contains("uncertain"),
        "uncertain input was sent again:\n{}",
        screen(&session)
    );
    assert_eq!(digest_agrees(&mut session).await, Some(true));
    assert_eq!(connection.list_sessions().await.unwrap().len(), 1);
}

/// A Client that was read-only when its link dropped stays read-only when
/// it comes back: the Client in Control keeps it.
#[tokio::test]
async fn a_read_only_client_stays_read_only_after_reconnecting() {
    let sandbox = Sandbox::new();
    let (desk, desk_tag) = open(&sandbox, "desk").await;
    let (laptop, _) = open(&sandbox, "laptop").await;
    let id = create(&desk, &sandbox).await;
    let mut watching = desk.attach(&id, sized(80, 24)).await.unwrap();
    let mut typing = laptop.attach(&id, sized(100, 30)).await.unwrap();
    wait_for_event(
        &mut watching,
        "Control moving",
        |e| matches!(e, SessionEvent::Control { in_control: false, holder } if holder == "laptop"),
    )
    .await;

    drop_link(&desk_tag);
    wait_for_event(&mut watching, "the link dropping", |e| {
        matches!(e, SessionEvent::Reconnecting { .. })
    })
    .await;
    let control = wait_for_event(&mut watching, "the Control state", |e| {
        matches!(e, SessionEvent::Control { .. })
    })
    .await;
    assert_eq!(
        control,
        SessionEvent::Control {
            in_control: false,
            holder: "laptop".to_owned(),
        }
    );
    wait_for_event(&mut watching, "the catch-up", |e| {
        matches!(e, SessionEvent::CaughtUp { .. })
    })
    .await;
    assert!(watching.is_attached());
    assert!(!watching.in_control());
    assert_eq!(watching.size(), Some((100, 30)));
    assert!(matches!(
        watching.input(b"x".to_vec()),
        Err(InputError::ReadOnly { .. })
    ));

    // The laptop never lost Control.
    run(&mut typing, "echo still-$((4+5))", "still-9").await;
    assert!(typing.in_control());
    wait_for_text(&mut watching, "still-9").await;
}

/// A Session that Ended while the link was down: attaching again finds it
/// gone, and the Session says it Ended.
#[tokio::test]
async fn a_session_that_ended_while_the_link_was_down_ends() {
    let sandbox = Sandbox::new();
    let (connection, tag) = open(&sandbox, "desk").await;
    let id = create(&connection, &sandbox).await;
    let mut session = connection.attach(&id, sized(80, 24)).await.unwrap();
    run(&mut session, "echo up", "up").await;

    drop_link(&tag);
    let other = Bridge::start(launcher(&sandbox, &unique_tag("other")), options("other"))
        .await
        .unwrap();
    other.terminate_session(&id).await.unwrap();

    wait_for_event(&mut session, "the end", |e| {
        matches!(e, SessionEvent::Ended { .. })
    })
    .await;
    assert!(!session.is_attached());
    assert_eq!(session.next_event().await, None);
}

/// Disconnecting stops everything: attached Sessions close for good, and
/// nothing can be asked until the Connection is opened again.
#[tokio::test]
async fn disconnecting_closes_attached_sessions() {
    let sandbox = Sandbox::new();
    let (connection, _) = open(&sandbox, "desk").await;
    let id = create(&connection, &sandbox).await;
    let mut session = connection.attach(&id, sized(80, 24)).await.unwrap();
    run(&mut session, "echo up", "up").await;

    connection.disconnect().await;
    assert_eq!(connection.state(), ConnectionState::Disconnected);
    wait_for_event(&mut session, "the close", |e| {
        matches!(e, SessionEvent::Closed { .. })
    })
    .await;
    assert_eq!(session.next_event().await, None);
    assert!(matches!(
        connection.list_sessions().await,
        Err(ReleaseError::Bridge(BridgeError::NotConnected { .. }))
    ));
}

/// A first connect that fails settles as Failed, with the error; nothing
/// is retried until asked.
#[tokio::test]
async fn a_failed_first_connect_waits_for_a_retry() {
    let connection = Connection::over(
        Launcher::Local {
            program: "/nonexistent/neno-server".into(),
            env: Vec::new(),
        },
        options("desk"),
        quick(),
    );
    let state = connection.connected().await.expect_err("it can't connect");
    assert!(
        matches!(&state, ConnectionState::Failed { error } if error.to_string().contains("/nonexistent")),
        "{state:?}"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(matches!(connection.state(), ConnectionState::Failed { .. }));
    let refused = connection.list_sessions().await.unwrap_err();
    let ReleaseError::Bridge(refused) = refused else {
        panic!("{refused:?}");
    };
    assert!(matches!(refused, BridgeError::NotConnected { .. }));
    assert_eq!(refused.code(), None::<ErrorCode>);
}
