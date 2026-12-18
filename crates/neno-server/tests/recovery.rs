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
        .map(|terminal| terminal.text_with_scrollback().unwrap())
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

#[tokio::test]
async fn the_new_shell_starts_where_the_old_one_was_as_the_user_named_it() {
    let sandbox = Sandbox::booted();
    let real = sandbox.root.join("real dir");
    std::fs::create_dir_all(real.join("inner")).unwrap();
    std::os::unix::fs::symlink(&real, sandbox.home.join("link")).unwrap();
    let bridge = connect(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox, None).await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    run(
        &mut session,
        "cd ~/link/inner && echo moved-$((3+3))",
        "moved-6",
    )
    .await;
    settle(&mut session).await;
    bridge.close().await;

    sandbox.reboot();
    let bridge = connect(&sandbox, "desk").await;
    let mut recovered = bridge.attach(&id, sized(100, 30)).await.unwrap();
    let named = sandbox.home.join("link/inner");
    wait_for_text(
        &mut recovered,
        &format!("Recovered with a new shell in {}.", named.display()),
    )
    .await;
    assert_eq!(
        ask(&mut recovered, "pwd", "$PWD").await,
        named.display().to_string()
    );
    assert_eq!(
        ask(&mut recovered, "real", "$(pwd -P)").await,
        real.join("inner").display().to_string()
    );
}

#[tokio::test]
async fn a_working_directory_that_is_gone_falls_back_to_home_with_a_warning() {
    let sandbox = Sandbox::booted();
    let project = sandbox.home.join("project");
    std::fs::create_dir_all(project.join("build")).unwrap();
    let bridge = connect(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox, None).await;
    let mut session = bridge.attach(&id, sized(200, 30)).await.unwrap();
    run(
        &mut session,
        "cd ~/project/build && echo in-$((1+1))",
        "in-2",
    )
    .await;
    settle(&mut session).await;
    bridge.close().await;

    sandbox.reboot();
    std::fs::remove_dir_all(&project).unwrap();
    let bridge = connect(&sandbox, "desk").await;
    let mut recovered = bridge.attach(&id, sized(200, 30)).await.unwrap();
    wait_for_text(
        &mut recovered,
        &format!(
            "Warning: {} is gone, so the shell started in your home directory.",
            project.join("build").display()
        ),
    )
    .await;
    assert_eq!(
        ask(&mut recovered, "pwd", "$PWD").await,
        sandbox.home.display().to_string()
    );
    let listed = bridge.list_sessions().await.unwrap();
    assert_eq!(listed[0].cwd.as_deref(), Some(sandbox.home.as_path()));
}

/// The names of a Session's snapshots.
fn snapshot_names(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("snapshot."))
        .collect()
}

#[tokio::test]
async fn a_session_recovered_twice_keeps_its_limits_and_every_screen() {
    let sandbox = Sandbox::booted();
    let id = sandbox.create_session_with(|command| {
        command.args([
            "--snapshot-interval-ms=50",
            "--storage-quota=2000000",
            "--replay-buffer=300000",
        ]);
    });
    let limits = sandbox.record(&id).unwrap()["limits"].clone();
    assert_eq!(limits["snapshot_interval_ms"], 50, "{limits}");
    let bridge = connect(&sandbox, "desk").await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    run(&mut session, "echo first-$((1+1))", "first-2").await;
    bridge.close().await;

    sandbox.reboot();
    let bridge = connect(&sandbox, "desk").await;
    let mut recovered = bridge.attach(&id, sized(80, 24)).await.expect("Recover");
    assert_eq!(recovered.generation(), 2);
    assert_eq!(sandbox.record(&id).unwrap()["limits"], limits);
    run(&mut recovered, "echo second-$((2+2))", "second-4").await;
    settle(&mut recovered).await;
    // Snapshotted within the Session's own interval, not the default 30 s.
    let dir = sandbox.session_dir(&id).unwrap();
    common::wait_for("a snapshot of the second generation", || {
        snapshot_names(&dir)
            .iter()
            .any(|name| name.starts_with("snapshot.2.") && name != "snapshot.2.0")
            .then_some(())
    });
    bridge.close().await;

    sandbox.reboot();
    let bridge = connect(&sandbox, "desk").await;
    let mut again = bridge.attach(&id, sized(80, 24)).await.expect("Recover");
    assert_eq!(again.generation(), 3);
    wait_for_text(&mut again, "second-4").await;
    until_screen(&mut again, "the second banner", |text| {
        text.matches("This machine restarted").count() == 2
    })
    .await;
    let text = screen(&again);
    assert!(
        line_of(&text, "first-2") < line_of(&text, "second-4"),
        "{text}"
    );
    assert_eq!(sandbox.record(&id).unwrap()["limits"], limits);
    assert_eq!(sandbox.record(&id).unwrap()["generation"], 3);
    assert_eq!(digest_agrees(&mut again).await, Some(true));
}

#[tokio::test]
async fn a_damaged_snapshot_falls_back_to_the_metadata_and_history_that_survived() {
    let sandbox = Sandbox::booted();
    let work = sandbox.home.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let id = sandbox.create_session_with(|command| {
        command.args(["--name=notes", "--snapshot-interval-ms=50"]);
    });
    let bridge = connect(&sandbox, "desk").await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    run(&mut session, "cd ~/work && echo saved-$((4+5))", "saved-9").await;
    settle(&mut session).await;
    bridge.close().await;
    let dir = sandbox.session_dir(&id).unwrap();
    let snapshots = common::wait_for("a snapshot of the screen", || {
        let snapshots: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("snapshot."))
            })
            .collect();
        (!snapshots.is_empty()).then_some(snapshots)
    });

    sandbox.reboot();
    for snapshot in &snapshots {
        let mut bytes = std::fs::read(snapshot).unwrap();
        let middle = bytes.len() / 2;
        for byte in &mut bytes[middle..middle + 16] {
            *byte ^= 0xff;
        }
        std::fs::write(snapshot, bytes).unwrap();
    }
    let bridge = connect(&sandbox, "desk").await;
    let mut recovered = bridge.attach(&id, sized(80, 24)).await.expect("Recover");
    wait_for_text(
        &mut recovered,
        "Warning: the saved screen could not be read",
    )
    .await;
    assert!(
        !screen(&recovered).contains("saved-9"),
        "{}",
        screen(&recovered)
    );
    assert_eq!(recovered.name(), Some("notes"));
    // The history survived.
    until_screen(&mut recovered, "the new prompt", |text| {
        text.lines()
            .last()
            .is_some_and(|line| line.starts_with('$'))
    })
    .await;
    recovered.input(b"\x1b[A".to_vec()).unwrap();
    until_screen(&mut recovered, "the last command", |text| {
        text.lines()
            .last()
            .is_some_and(|line| line.contains("echo saved-$((4+5))"))
    })
    .await;
    recovered.input(b"\x15".to_vec()).unwrap();
    // So did the working directory.
    assert_eq!(
        ask(&mut recovered, "pwd", "$PWD").await,
        work.display().to_string()
    );
    assert_eq!(digest_agrees(&mut recovered).await, Some(true));
}

#[tokio::test]
async fn no_environment_variable_comes_back() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox, None).await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    run(
        &mut session,
        "export NENO_SECRET=hunter2 PATH=/opt/custom/bin:$PATH; echo exported-$((1+1))",
        "exported-2",
    )
    .await;
    bridge.close().await;

    sandbox.reboot();
    let bridge = connect(&sandbox, "desk").await;
    let mut recovered = bridge.attach(&id, sized(80, 24)).await.unwrap();
    wait_for_text(&mut recovered, "This machine restarted").await;
    run(
        &mut recovered,
        "env | sort > ~/recovered.env; echo done-$((2+2))",
        "done-4",
    )
    .await;
    let fresh = create(&bridge, &sandbox, None).await;
    let mut fresh = bridge.attach(&fresh, sized(80, 24)).await.unwrap();
    run(
        &mut fresh,
        "env | sort > ~/fresh.env; echo done-$((3+3))",
        "done-6",
    )
    .await;

    let read = |name: &str| -> std::collections::BTreeMap<String, String> {
        std::fs::read_to_string(sandbox.home.join(name))
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .filter(|(name, _)| !matches!(*name, "NENO_SESSION_ID" | "_" | "OLDPWD"))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    };
    let (recovered, fresh) = (read("recovered.env"), read("fresh.env"));
    assert!(!recovered.contains_key("NENO_SECRET"), "{recovered:#?}");
    assert!(!recovered["PATH"].contains("/opt/custom"), "{recovered:#?}");
    assert!(
        !recovered.keys().any(|name| name.starts_with("NENO_TEST_")),
        "the test-only overrides stay in neno-server: {recovered:#?}"
    );
    assert_eq!(recovered, fresh, "the same environment as a new Session");
}

#[tokio::test]
async fn nothing_is_run_again() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox, None).await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    run(
        &mut session,
        "echo ran >> ~/ran.log; echo logged-$((1+1))",
        "logged-2",
    )
    .await;
    // A program still running at the reboot.
    run(
        &mut session,
        "sh -c 'echo started >> ~/started.log; echo program-$((5*5)); exec sleep 600'",
        "program-25",
    )
    .await;
    bridge.close().await;

    sandbox.reboot();
    let bridge = connect(&sandbox, "desk").await;
    let mut recovered = bridge.attach(&id, sized(80, 24)).await.unwrap();
    wait_for_text(&mut recovered, "Nothing was run again.").await;
    let shell: u32 = ask(&mut recovered, "shell", "$$").await.parse().unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    let lines = |name: &str| std::fs::read_to_string(sandbox.home.join(name)).unwrap();
    assert_eq!(lines("ran.log"), "ran\n", "the command ran once");
    assert_eq!(
        lines("started.log"),
        "started\n",
        "the program started once"
    );
    assert_eq!(
        common::session_members(shell),
        vec![shell],
        "nothing runs in the new shell's Session but the shell"
    );
}

/// Queries, a clipboard write, a bell and a desktop notification a program
/// printed before the reboot are in the journal that Recovery replays: the
/// replay must not answer them into the new shell, nor hand the write or an
/// Alert to the attacher.
#[tokio::test]
async fn the_journal_is_replayed_without_side_effects() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox, None).await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    // DA1, a cursor position report, a status report, XTVERSION, an
    // OSC 52 clipboard write, a bell and an OSC 9 notification; then the
    // live worker's replies are read away. Echo is off before the queries
    // go out: a reply that arrived before `read -s` turned it off would be
    // echoed onto the screen the Recovery restores.
    run(
        &mut session,
        "stty -echo; printf '\\033[c\\033[6n\\033[5n\\033[>q\\033]52;c;bmVubw==\\a\\a\\033]9;replayed\\a'; \
         read -rs -t 1 -d '' junk; stty echo; echo emitted-$((1+1))",
        "emitted-2",
    )
    .await;
    bridge.close().await;

    sandbox.reboot();
    let dir = sandbox.session_dir(&id).unwrap();
    let journaled = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("journal."))
        .any(|entry| {
            let bytes = std::fs::read(entry.path()).unwrap();
            bytes.windows(7).any(|window| window == b"\x1b]52;c;")
        });
    assert!(journaled, "the clipboard write is in a journal to replay");

    // The new login shell reads what is waiting on its terminal, for up to
    // 2 s, before its first prompt.
    let profile = sandbox.home.join(".bash_profile");
    let mut script = std::fs::read_to_string(&profile).unwrap();
    script.push_str(
        "if [ -e \"$HOME/probe\" ]; then\n\
         rm -f \"$HOME/probe\"; saved=$(stty -g)\n\
         stty raw -echo min 0 time 20\n\
         dd bs=4096 count=1 2>/dev/null > \"$HOME/stdin.part\"\n\
         stty \"$saved\"; mv \"$HOME/stdin.part\" \"$HOME/stdin\"\n\
         fi\n",
    );
    std::fs::write(&profile, script).unwrap();
    std::fs::write(sandbox.home.join("probe"), "").unwrap();

    let bridge = connect(&sandbox, "desk").await;
    let mut recovered = bridge.attach(&id, sized(80, 24)).await.unwrap();
    let mut events = Vec::new();
    let read = tokio::time::timeout(TIMEOUT, async {
        loop {
            if let Ok(bytes) = std::fs::read(sandbox.home.join("stdin")) {
                return bytes;
            }
            tokio::select! {
                Some(event) = recovered.next_event() => events.push(event),
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
    })
    .await
    .expect("the new shell read its terminal");
    assert_eq!(
        String::from_utf8_lossy(&read),
        "",
        "no reply reached the new shell"
    );
    wait_for_text(&mut recovered, "Nothing was run again.").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    while let Some(event) = recovered.try_next_event() {
        events.push(event);
    }
    let effects: Vec<_> = events
        .iter()
        .filter(|event| matches!(event, SessionEvent::Clipboard(_) | SessionEvent::Alert(_)))
        .collect();
    assert!(
        effects.is_empty(),
        "no clipboard write or Alert comes from the replay: {effects:?}"
    );
    // Nothing was typed at the new shell's prompt either: a command typed
    // now runs as typed.
    let shell: u32 = ask(&mut recovered, "shell", "$$").await.parse().unwrap();
    assert!(shell > 0);
    let text = screen(&recovered);
    assert!(
        !text.contains("62;"),
        "no reply was echoed; the screen:\n{text}"
    );
}

#[tokio::test]
async fn programs_get_the_last_presentation_facts_after_recovery() {
    let sandbox = Sandbox::booted();
    std::fs::write(
        sandbox.home.join("query-probe.sh"),
        include_str!("programs/query-probe.sh"),
    )
    .unwrap();
    let bridge = connect(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox, None).await;
    let facts = neno_proto::PresentationFacts {
        background: 0xf0f1f2,
        foreground: 0x101112,
        cursor: 0xff8800,
        palette: (0..256u32)
            .map(|i| (i << 16) | 0x4000 | (255 - i))
            .collect(),
        cell_width: 9,
        cell_height: 18,
        appearance: neno_proto::Appearance::Light as i32,
    };
    let mut session = bridge
        .attach(
            &id,
            AttachOptions {
                presentation: Some(facts),
                ..sized(80, 24)
            },
        )
        .await
        .unwrap();
    run(&mut session, "echo facts-$((1+1))", "facts-2").await;
    settle(&mut session).await;
    bridge.close().await;

    sandbox.reboot();
    // An attacher that sends no facts of its own.
    let bridge = connect(&sandbox, "laptop").await;
    let mut recovered = bridge.attach(&id, sized(80, 24)).await.unwrap();
    wait_for_text(&mut recovered, "This machine restarted").await;
    run(
        &mut recovered,
        "bash query-probe.sh replies; echo probed-$((2+2))",
        "probed-4",
    )
    .await;
    let replies = std::fs::read_to_string(sandbox.home.join("replies")).unwrap();
    let reply = |name: &str| {
        replies
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{name}\t")))
            .unwrap_or_else(|| panic!("no {name} in {replies:?}"))
            .to_owned()
    };
    assert_eq!(reply("background"), "\x1b]11;rgb:f0f0/f1f1/f2f2\x07");
    assert_eq!(reply("light-or-dark"), "\x1b[?997;2n");
    assert_eq!(reply("cell-size"), "\x1b[6;18;9t");
}

#[test]
fn attaching_at_once_from_several_places_recovers_one_shell() {
    let sandbox = Sandbox::booted();
    let id = sandbox.create_session();
    sandbox.reboot();

    let attachers: Vec<common::Attacher> = (0..4).map(|_| sandbox.attach(&id)).collect();
    for attacher in &attachers {
        attacher.wait_for_line("the banner", |line| line.contains("This machine restarted"));
    }
    let worker = sandbox.worker_pid(&id).expect("a worker");
    let log =
        std::fs::read_to_string(sandbox.session_dir(&id).unwrap().join("worker.log")).unwrap();
    assert_eq!(log.matches("Recovered with").count(), 1, "{log}");
    let shell = sandbox.shell_pid_of(&id).unwrap();
    assert_eq!(
        common::stat_field(shell, 4),
        worker.to_string(),
        "the one shell is the one worker's"
    );
    let workers = std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|cmdline| {
                cmdline.split(|&b| b == 0).any(|arg| arg == id.as_bytes())
                    && cmdline.starts_with(common::server_bin().as_bytes())
                    && cmdline.windows(7).any(|w| w == b"worker\0")
            })
        })
        .count();
    assert_eq!(workers, 1);
    for attacher in attachers {
        assert!(attacher.detach().success());
    }
}

// ---- Terminating ----

#[test]
fn terminating_an_interrupted_session_waits_for_a_recovery_in_progress() {
    let sandbox = Sandbox::booted();
    let id = sandbox.create_session();
    sandbox.reboot();
    let dir = sandbox.session_dir(&id).unwrap();
    // Someone is Recovering it: they hold its recovery lock.
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("recovery.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();

    let mut terminate = sandbox
        .server()
        .args(["session", "terminate", &id])
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(terminate.try_wait().unwrap().is_none(), "it waits");
    assert!(dir.exists(), "nothing deleted under a Recovery");

    drop(lock);
    assert!(common::wait_for("terminate to finish", || terminate.try_wait().unwrap()).success());
    assert!(!dir.exists());
    assert!(sandbox.listed(&id).is_none());
}

#[test]
fn terminating_a_session_recovered_meanwhile_ends_it_through_its_worker() {
    let sandbox = Sandbox::booted();
    let id = sandbox.create_session();
    sandbox.reboot();
    let dir = sandbox.session_dir(&id).unwrap();
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("recovery.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    let mut terminate = sandbox
        .server()
        .args(["session", "terminate", &id])
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));

    // The Recovery that held the lock finishes: a worker runs now.
    let mut child = std::process::Command::new(common::server_bin())
        .env_clear()
        .envs(sandbox.env())
        .args([
            "worker",
            "--session",
            &id,
            "--recover",
            "--cols",
            "0",
            "--rows",
            "0",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(child.stdout.take().unwrap()),
        &mut ready,
    )
    .unwrap();
    assert_eq!(ready, "ready\n");
    let worker = sandbox.worker_pid(&id).unwrap();
    drop(lock);

    assert!(common::wait_for("terminate to finish", || terminate.try_wait().unwrap()).success());
    common::wait_for("the worker to end", || (!is_running(worker)).then_some(()));
    assert!(child.wait().unwrap().success());
    assert!(!dir.exists());
}

// ---- Shutting down ----

/// A shell with something on its screen, typed through the debug attach.
fn session_showing(sandbox: &Sandbox, text: &str) -> (String, u32, u32) {
    let id = sandbox.create_session();
    let mut attacher = sandbox.attach(&id);
    attacher.type_bytes(format!("echo {text}-$((1+1))\n").as_bytes());
    attacher.wait_for_line("the output", |line| line == format!("{text}-2"));
    assert!(attacher.detach().success());
    let worker = sandbox.worker_pid(&id).unwrap();
    let shell = sandbox.shell_pid_of(&id).unwrap();
    (id, worker, shell)
}

#[test]
fn a_worker_told_to_stop_keeps_its_session_interrupted() {
    let sandbox = Sandbox::booted();
    let (id, worker, _) = session_showing(&sandbox, "stopped");
    let socket = std::path::PathBuf::from(sandbox.record(&id).unwrap()["socket"].as_str().unwrap());
    assert!(socket.exists());

    kill(worker, "TERM");
    common::wait_for("the worker to stop", || (!is_running(worker)).then_some(()));

    assert!(!socket.exists(), "the worker removed its socket");
    assert_eq!(sandbox.listed(&id).unwrap()["state"], "interrupted");
    let export = sandbox.run(&["session", "export", &id]);
    assert!(export.status.success(), "{export:?}");
    assert!(String::from_utf8_lossy(&export.stdout).contains("stopped-2"));
}

#[test]
fn a_shell_killed_by_a_shutdown_just_before_its_worker_leaves_the_session_interrupted() {
    let sandbox = Sandbox::booted();
    let (id, worker, shell) = session_showing(&sandbox, "shutdown");

    // systemd stops a login's processes in no order the worker can count
    // on: here the shell goes first.
    kill(shell, "HUP");
    std::thread::sleep(Duration::from_millis(100));
    kill(worker, "TERM");
    common::wait_for("the worker to stop", || (!is_running(worker)).then_some(()));

    let listed = sandbox.listed(&id).expect("the Session is still there");
    assert_eq!(listed["state"], "interrupted");
    sandbox.reboot();
    let attacher = sandbox.attach(&id);
    attacher.wait_for_line("the banner", |line| line.contains("This machine restarted"));
    assert!(
        attacher.screen().contains("shutdown-2"),
        "{}",
        attacher.screen()
    );
}

#[test]
fn a_shell_killed_on_its_own_still_ends_its_session() {
    let sandbox = Sandbox::booted();
    let (id, worker, shell) = session_showing(&sandbox, "killed");

    kill(shell, "KILL");

    common::wait_for("the worker to end the Session", || {
        (!is_running(worker)).then_some(())
    });
    assert!(sandbox.listed(&id).is_none(), "Ended: its state is gone");
}
