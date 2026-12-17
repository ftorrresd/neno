//! Reboot recovery: after a (simulated) reboot a Session is Interrupted, and
//! attaching it Recovers it with its old screen, scrollback, working
//! directory and history, a fresh login shell and a banner. Nothing is run
//! again and no environment variable comes back (ADR 0011).
//!
//! Reboots and shared home directories are simulated with neno-server's
//! test-only boot ID and machine ID overrides ([`Sandbox::reboot`],
//! [`Sandbox::set_machine_id`]): restarting a process doesn't change the
//! kernel's boot ID.

mod common;

use std::time::Duration;

use common::{Sandbox, TIMEOUT, is_running, kill};
use neno_client_core::bridge::{
    AttachOptions, AttachedSession, Bridge, BridgeOptions, ClientIdentity, Launcher, NewSession,
    SessionEvent, SessionState,
};

// ---- The client core's Session API over local bridges (Seam 1) ----

/// A bridge started the way a Client starts one over SSH, with the
/// sandbox's environment as it is now (after a reboot, a Client connects
/// again and gets a new bridge).
async fn connect(sandbox: &Sandbox, client: &str) -> Bridge {
    let launcher = Launcher::Local {
        program: common::server_bin().into(),
        env: sandbox
            .env()
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    };
    let options = BridgeOptions {
        client: ClientIdentity::new(client),
        request_timeout: TIMEOUT,
        ..BridgeOptions::default()
    };
    Bridge::start(launcher, options)
        .await
        .expect("start the bridge")
}

async fn create(bridge: &Bridge, sandbox: &Sandbox, name: Option<&str>) -> String {
    let session = bridge
        .create_session(&NewSession {
            name: name.map(str::to_owned),
            ..NewSession::default()
        })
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

/// The replica's screen, scrollback included.
fn screen(session: &AttachedSession) -> String {
    session
        .terminal()
        .map(|terminal| terminal.screen_text().unwrap())
        .unwrap_or_default()
}

/// Applies events until the replica's screen (with scrollback) holds
/// `text`.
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

/// Types a command and waits for its output.
async fn run(session: &mut AttachedSession, command: &str, output: &str) {
    session
        .input(format!("{command}\n").into_bytes())
        .expect("type");
    wait_for_text(session, output).await;
}

/// Lets output that is still arriving reach the replica.
async fn settle(session: &mut AttachedSession) {
    tokio::time::sleep(Duration::from_millis(300)).await;
    while session.try_next_event().is_some() {}
}

/// The digest of the worker's terminal, compared with the replica's.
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

/// The value a command printed after `marker=`, on a line of its own.
async fn ask(session: &mut AttachedSession, marker: &str, expression: &str) -> String {
    run(
        session,
        &format!("echo {marker}=\"{expression}\""),
        &format!("{marker}="),
    )
    .await;
    settle(session).await;
    let text = screen(session);
    text.lines()
        .rev()
        .find_map(|line| line.strip_prefix(&format!("{marker}=")))
        .unwrap()
        .trim_end()
        .to_owned()
}

/// The first line holding `needle`, counted from the top of the
/// scrollback.
fn line_of(text: &str, needle: &str) -> usize {
    text.lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no {needle:?} in:\n{text}"))
}

// ---- Interrupted ----

#[test]
fn a_worker_from_an_earlier_boot_is_interrupted() {
    let sandbox = Sandbox::booted();
    let id = sandbox.create_session();
    let worker = sandbox.worker_pid(&id).unwrap();
    assert_eq!(sandbox.listed(&id).unwrap()["state"], "running");

    // The same process, seen from another boot: its PID means nothing now.
    sandbox.set_boot_id("boot-2");
    assert_eq!(sandbox.listed(&id).unwrap()["state"], "interrupted");
    assert!(is_running(worker), "listing never kills anything");
    kill(worker, "KILL");
}

#[test]
fn after_a_reboot_sessions_with_saved_state_are_interrupted() {
    let sandbox = Sandbox::booted();
    let named = sandbox.create_session_with(|command| {
        command.arg("--name=build");
    });
    let plain = sandbox.create_session();
    let shell = sandbox.shell_pid_of(&named).unwrap();

    sandbox.reboot();

    assert!(!is_running(shell));
    let listed = sandbox.list();
    assert_eq!(listed.len(), 2, "{listed:?}");
    for entry in &listed {
        assert_eq!(entry["state"], "interrupted", "{entry}");
        assert_eq!(entry["attachers"], serde_json::Value::Null);
    }
    let named = sandbox.listed(&named).unwrap();
    assert_eq!(named["name"], "build");
    assert!(sandbox.listed(&plain).is_some());
}

#[test]
fn machines_sharing_a_home_never_see_each_others_sessions() {
    let sandbox = Sandbox::booted();
    sandbox.set_machine_id("machine-a");
    let on_a = sandbox.create_session();
    sandbox.set_machine_id("machine-b");
    let on_b = sandbox.create_session();

    // Both machines reboot.
    sandbox.reboot();

    let listed = sandbox.list();
    assert_eq!(listed.len(), 1, "machine b lists only its own: {listed:?}");
    assert_eq!(listed[0]["session_id"], on_b.as_str());
    // Machine b can't attach, export or terminate machine a's Session.
    for args in [
        ["session", "attach", on_a.as_str()],
        ["session", "export", on_a.as_str()],
        ["session", "terminate", on_a.as_str()],
    ] {
        let output = sandbox.run(&args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("no Session"),
            "{args:?}: {output:?}"
        );
    }
    assert!(
        common::worker_pid(&on_a).is_none(),
        "machine b never Recovers machine a's Session"
    );

    sandbox.set_machine_id("machine-a");
    let listed = sandbox.list();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["session_id"], on_a.as_str());
    assert_eq!(listed[0]["state"], "interrupted");
}

// ---- Recovering ----

#[tokio::test]
async fn attaching_brings_back_the_screen_and_scrollback_under_a_banner() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox, Some("build")).await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    run(&mut session, "seq -f 'old-line-%g' 1 200", "old-line-200").await;
    run(&mut session, "echo before-$((40+2))", "before-42").await;
    let old_shell: u32 = ask(&mut session, "shell", "$$").await.parse().unwrap();
    bridge.close().await;

    sandbox.reboot();
    let bridge = connect(&sandbox, "desk").await;
    let listed = bridge.list_sessions().await.unwrap();
    assert_eq!(listed[0].state, SessionState::Interrupted);

    let mut recovered = bridge.attach(&id, sized(80, 24)).await.expect("Recover");
    assert_eq!(recovered.generation(), 2);
    assert_eq!(recovered.name(), Some("build"));
    wait_for_text(&mut recovered, "This machine restarted").await;
    let text = screen(&recovered);
    assert!(
        text.lines().any(|line| line.trim_end() == "old-line-1"),
        "the scrollback is back:\n{text:?}"
    );
    let old = line_of(&text, "before-42");
    let banner = line_of(&text, "This machine restarted");
    assert!(
        old < banner,
        "the banner comes after the old screen:\n{text}"
    );
    assert!(
        text.contains("the programs running in this Session stopped."),
        "{text}"
    );
    assert!(text.contains("Nothing was run again."), "{text}");

    // A fresh login shell, below the banner.
    let new_shell: u32 = ask(&mut recovered, "shell", "$$").await.parse().unwrap();
    assert_ne!(new_shell, old_shell);
    let text = screen(&recovered);
    assert!(
        banner < line_of(&text, &format!("shell={new_shell}")),
        "{text}"
    );
    assert_eq!(digest_agrees(&mut recovered).await, Some(true));
    let listed = bridge.list_sessions().await.unwrap();
    assert_eq!(listed[0].state, SessionState::Running);
}

#[tokio::test]
async fn what_a_program_left_on_is_reset() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox, None).await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    run(&mut session, "echo main-screen-$((1+1))", "main-screen-2").await;
    // A full-screen program: the alternate screen, application cursor
    // keys and keypad, Kitty keyboard flags, mouse reporting, a title and
    // a background colour of its own. It is still running at the reboot.
    run(
        &mut session,
        "printf '\\033[?1049h\\033[?1h\\033=\\033[>1u\\033[?1000h\\033[?1006h\\033]2;editor\\a\\033]11;#ff0000\\aFULL-SCREEN-%s' PROGRAM; sleep 600",
        "FULL-SCREEN-PROGRAM",
    )
    .await;
    settle(&mut session).await;
    let terminal = session.terminal().unwrap();
    assert_eq!(terminal.active_screen(), neno_vt::Screen::Alternate);
    for mode in [1, 1000, 1006] {
        assert!(terminal.dec_mode(mode), "mode {mode} is on");
    }
    assert_eq!(encode(terminal, neno_vt::Key::Escape), b"\x1b[27u");
    bridge.close().await;

    sandbox.reboot();
    let bridge = connect(&sandbox, "desk").await;
    let mut recovered = bridge.attach(&id, sized(80, 24)).await.unwrap();
    wait_for_text(&mut recovered, "This machine restarted").await;

    let text = screen(&recovered);
    assert!(
        text.contains("main-screen-2"),
        "the main screen shows:\n{text}"
    );
    assert!(!text.contains("FULL-SCREEN-PROGRAM"), "{text}");
    let terminal = recovered.terminal_mut().unwrap();
    assert_eq!(terminal.active_screen(), neno_vt::Screen::Primary);
    for mode in [1, 1000, 1006] {
        assert!(!terminal.dec_mode(mode), "mode {mode} is off");
    }
    assert_eq!(encode(terminal, neno_vt::Key::ArrowUp), b"\x1b[A");
    assert_eq!(
        encode(terminal, neno_vt::Key::Escape),
        b"\x1b",
        "no Kitty flags"
    );
    let mut state = neno_vt::RenderState::new().unwrap();
    state.update(terminal).unwrap();
    assert_ne!(
        state.colors().background,
        neno_vt::Rgb::new(0xff, 0, 0),
        "the program's background colour is gone"
    );
    assert_eq!(digest_agrees(&mut recovered).await, Some(true));
}

/// The bytes the Client would send for a key press, given the terminal's
/// modes.
fn encode(terminal: &neno_vt::Terminal, key: neno_vt::Key) -> Vec<u8> {
    let mut encoder = neno_vt::KeyEncoder::new().unwrap();
    encoder.sync(terminal);
    let mut out = Vec::new();
    encoder
        .encode(
            &neno_vt::KeyEvent {
                action: neno_vt::KeyAction::Press,
                key,
                mods: neno_vt::Mods::default(),
                consumed_mods: neno_vt::Mods::default(),
                composing: false,
                text: String::new(),
                unshifted: None,
            },
            &mut out,
        )
        .unwrap();
    out
}

#[tokio::test]
async fn the_session_gets_its_own_command_history_back() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox, None).await;
    let other = create(&bridge, &sandbox, None).await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    run(&mut session, "echo own-first", "own-first").await;
    run(&mut session, "echo own-$((2*3))", "own-6").await;
    // Another Session's command is the last in the user's history file.
    let mut elsewhere = bridge.attach(&other, sized(80, 24)).await.unwrap();
    run(&mut elsewhere, "echo elsewhere", "elsewhere").await;
    settle(&mut session).await;
    settle(&mut elsewhere).await;
    bridge.close().await;

    sandbox.reboot();
    let bridge = connect(&sandbox, "desk").await;
    let mut recovered = bridge.attach(&id, sized(80, 24)).await.unwrap();
    wait_for_text(&mut recovered, "Its command history is back.").await;
    let new_prompt = |text: &str| {
        let banner = line_of(text, "Its command history is back.");
        text.lines().skip(banner + 1).collect::<Vec<_>>().join("\n")
    };
    until_screen(&mut recovered, "the new prompt", |text| {
        new_prompt(text).starts_with('$')
    })
    .await;

    // Up shows the Session's own last command.
    recovered.input(b"\x1b[A".to_vec()).unwrap();
    until_screen(&mut recovered, "the last command", |text| {
        new_prompt(text).contains("$ echo own-$((2*3))")
    })
    .await;
    recovered.input(b"\n".to_vec()).unwrap();
    until_screen(&mut recovered, "it to run again", |text| {
        new_prompt(text).contains("\nown-6")
    })
    .await;
    run(&mut recovered, "echo own-third", "own-third").await;
    settle(&mut recovered).await;

    // Nothing is written twice: not to the Session's history, nor to the
    // user's history file.
    let own = std::fs::read_to_string(sandbox.session_dir(&id).unwrap().join("shell/bash_history"))
        .unwrap();
    let users = std::fs::read_to_string(sandbox.home.join(".bash_history")).unwrap();
    for history in [&own, &users] {
        assert_eq!(count_lines(history, "echo own-first"), 1, "{history}");
        assert_eq!(count_lines(history, "echo own-third"), 1, "{history}");
    }
    assert_eq!(count_lines(&own, "echo elsewhere"), 0, "{own}");
}

fn count_lines(text: &str, line: &str) -> usize {
    text.lines().filter(|l| *l == line).count()
}

/// Applies events until the replica's screen passes `check`.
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
