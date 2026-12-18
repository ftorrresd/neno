//! Alerts: a Session asking for the user's attention with the bell or a
//! desktop-notification sequence (OSC 9, OSC 777), through the client
//! core's Session API against real `neno-server bridge` processes started
//! in a sandbox. Attached connections get each Alert as an event; one
//! raised while nothing is attached is remembered, listed, and delivered to
//! the next attach.

mod common;

use std::time::Duration;

use common::{Sandbox, TIMEOUT};
use neno_client_core::bridge::{
    Alert, AttachOptions, AttachedSession, Bridge, BridgeOptions, ClientIdentity, Launcher,
    NewSession, SessionEvent,
};
use neno_proto::{AlertBell, AlertNotification, MAX_ALERT_BODY_LEN, MAX_ALERT_TITLE_LEN};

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

async fn new_session(bridge: &Bridge, sandbox: &Sandbox) -> String {
    let created = bridge
        .create_session(&NewSession::default())
        .await
        .expect("create a Session");
    sandbox.track(&created.session_id);
    created.session_id
}

async fn attach(bridge: &Bridge, id: &str) -> AttachedSession {
    let options = AttachOptions {
        cols: 100,
        rows: 30,
        ..AttachOptions::default()
    };
    let mut session = bridge.attach(id, options).await.expect("attach");
    wait_for_text(&mut session, "$").await;
    session
}

fn screen(session: &AttachedSession) -> String {
    session
        .terminal()
        .map(|terminal| terminal.text_with_scrollback().unwrap())
        .unwrap_or_default()
}

async fn wait_for_text(session: &mut AttachedSession, text: &str) {
    let found = tokio::time::timeout(TIMEOUT, async {
        while !screen(session).contains(text) {
            if session.next_event().await.is_none() {
                return;
            }
        }
    })
    .await;
    assert!(
        found.is_ok() && screen(session).contains(text),
        "{text:?} never showed up:\n{}",
        screen(session)
    );
}

/// The events (and among them the Alerts) that come within `wait`.
async fn events_within(session: &mut AttachedSession, wait: Duration) -> Vec<SessionEvent> {
    let mut events = Vec::new();
    let _ = tokio::time::timeout(wait, async {
        while let Some(event) = session.next_event().await {
            events.push(event);
        }
    })
    .await;
    events
}

fn alerts(events: &[SessionEvent]) -> Vec<Alert> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::Alert(alert) => Some(alert.clone()),
            _ => None,
        })
        .collect()
}

/// Waits for the first Alert, and returns it.
async fn next_alert(session: &mut AttachedSession) -> Alert {
    let found = tokio::time::timeout(TIMEOUT, async {
        while let Some(event) = session.next_event().await {
            if let SessionEvent::Alert(alert) = event {
                return Some(alert);
            }
        }
        None
    })
    .await;
    found.ok().flatten().expect("an Alert")
}

fn bell() -> Alert {
    Alert {
        title: "Bell".to_owned(),
        body: "A program rang the bell.".to_owned(),
        bell: Some(AlertBell {}),
        ..Alert::default()
    }
}

fn notification(title: &str, body: &str, shown_title: &str) -> Alert {
    Alert {
        title: shown_title.to_owned(),
        body: body.to_owned(),
        notification: Some(AlertNotification {
            title: title.to_owned(),
            body: body.to_owned(),
        }),
        ..Alert::default()
    }
}

#[tokio::test]
async fn the_bell_raises_an_alert() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let id = new_session(&bridge, &sandbox).await;
    let mut session = attach(&bridge, &id).await;

    session.input(b"printf 'ding\\a\\n'\n".to_vec()).unwrap();

    assert_eq!(next_alert(&mut session).await, bell());
}

#[tokio::test]
async fn osc_9_and_osc_777_raise_alerts_with_their_text() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let id = new_session(&bridge, &sandbox).await;
    let mut session = attach(&bridge, &id).await;

    session
        .input(b"printf '\\e]9;Build finished\\e\\\\'\n".to_vec())
        .unwrap();
    assert_eq!(
        next_alert(&mut session).await,
        notification("", "Build finished", "Notification")
    );

    session
        .input(b"printf '\\e]777;notify;Claude Code;Needs your input\\a'\n".to_vec())
        .unwrap();
    assert_eq!(
        next_alert(&mut session).await,
        notification("Claude Code", "Needs your input", "Claude Code")
    );
}

#[tokio::test]
async fn a_notifications_text_is_bounded_and_free_of_control_characters() {
    // libghostty-vt drops an OSC string of about 2 KiB or more, so this
    // one stays under that.
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let id = new_session(&bridge, &sandbox).await;
    let mut session = attach(&bridge, &id).await;

    session
        .input(
            b"printf '\\e]777;notify;%s;line one\\tline\\001two %s\\a' \
              \"$(printf 't%.0s' $(seq 300))\" \"$(printf 'b%.0s' $(seq 1500))\"\n"
                .to_vec(),
        )
        .unwrap();

    let alert = next_alert(&mut session).await;
    assert_eq!(alert.title, "t".repeat(MAX_ALERT_TITLE_LEN));
    assert!(
        alert.body.len() <= MAX_ALERT_BODY_LEN,
        "{}",
        alert.body.len()
    );
    // (libghostty-vt itself leaves C0 controls out of an OSC string.)
    assert!(alert.body.starts_with("line one"), "{}", alert.body);
    assert!(alert.body.ends_with("bbb"), "{}", alert.body);
    assert!(!alert.body.chars().any(char::is_control), "{}", alert.body);
    let shown = alert.notification.unwrap();
    assert_eq!(shown.title, alert.title);
    assert_eq!(shown.body, alert.body);
}

#[tokio::test]
async fn a_burst_of_bells_raises_one_alert() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let id = new_session(&bridge, &sandbox).await;
    let mut session = attach(&bridge, &id).await;

    session
        .input(b"for i in $(seq 50); do printf '\\a'; done; echo rung\n".to_vec())
        .unwrap();

    let events = events_within(&mut session, Duration::from_millis(700)).await;
    assert_eq!(alerts(&events), [bell()]);
}

#[tokio::test]
async fn alerts_raised_while_detached_wait_for_the_next_attach() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let id = new_session(&bridge, &sandbox).await;
    let mut session = attach(&bridge, &id).await;
    session
        .input(
            b"sleep 1; printf '\\a'; printf '\\e]777;notify;Agent;Waiting for you\\a'; \
              printf '\\a'; echo rang\n"
                .to_vec(),
        )
        .unwrap();
    session.detach(TIMEOUT).await.unwrap();
    drop(session);

    let waited = tokio::time::timeout(TIMEOUT, async {
        loop {
            let listed = bridge.list_sessions().await.unwrap();
            if listed[0].alerts.len() >= 2 {
                return listed;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the Alerts to be remembered");
    // The second bell, within a second of the first, adds nothing.
    let remembered = waited[0].alerts.clone();
    assert_eq!(
        remembered,
        [bell(), notification("Agent", "Waiting for you", "Agent")]
    );
    let json = sandbox.list();
    assert_eq!(json[0]["alerts"][0]["bell"], true, "{json:?}");
    assert_eq!(json[0]["alerts"][1]["title"], "Agent");

    // The next attach gets them after its catch-up, and they are forgotten.
    let options = AttachOptions {
        cols: 100,
        rows: 30,
        ..AttachOptions::default()
    };
    let mut again = bridge.attach(&id, options).await.unwrap();
    let events = events_within(&mut again, Duration::from_millis(700)).await;
    assert_eq!(alerts(&events), remembered);
    let caught_up = events
        .iter()
        .position(|event| matches!(event, SessionEvent::CaughtUp { .. }));
    let first_alert = events
        .iter()
        .position(|event| matches!(event, SessionEvent::Alert(_)));
    assert!(caught_up.is_none() || caught_up < first_alert, "{events:?}");
    assert!(bridge.list_sessions().await.unwrap()[0].alerts.is_empty());
}
