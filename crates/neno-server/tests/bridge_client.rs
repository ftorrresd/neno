//! The client core's Session API (`neno_client_core::bridge`) driving real
//! `neno-server bridge` processes, started locally in a sandbox instead of
//! over SSH. The container tests in neno-client-core run the same API over
//! SSH; these run in every `cargo test`.

mod common;

use std::time::Duration;

use common::{Sandbox, TIMEOUT, kill};
use neno_client_core::bridge::{
    AttachOptions, AttachedSession, Bridge, BridgeError, BridgeOptions, ClientIdentity, Launcher,
    NewSession, SessionEvent, SessionState,
};
use neno_proto::SyncMethod;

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

fn options(name: &str) -> BridgeOptions {
    BridgeOptions {
        client: ClientIdentity::new(name),
        request_timeout: TIMEOUT,
        ..BridgeOptions::default()
    }
}

async fn start(sandbox: &Sandbox) -> Bridge {
    Bridge::start(launcher(sandbox), options("desk"))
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

/// Applies events until the replica's screen (with scrollback) holds
/// `text`; returns the events seen on the way.
async fn wait_for_text(session: &mut AttachedSession, text: &str) -> Vec<SessionEvent> {
    let mut seen = Vec::new();
    let found = tokio::time::timeout(TIMEOUT, async {
        loop {
            if screen(session).contains(text) {
                return;
            }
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

/// Polls `check` without blocking the runtime, whose tasks carry the
/// Session's traffic.
async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let waited = tokio::time::timeout(TIMEOUT, async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(waited.is_ok(), "timed out waiting for {what}");
}

/// Types a command and waits for its output.
async fn run(session: &mut AttachedSession, command: &str, output: &str) {
    session
        .input(format!("{command}\n").into_bytes())
        .expect("type");
    wait_for_text(session, output).await;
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

/// The shell's PID, from `echo $$` with a fresh marker.
async fn shell_pid(session: &mut AttachedSession, marker: &str) -> u32 {
    session
        .input(format!("echo {marker}=$$\n").into_bytes())
        .expect("type");
    // The output line is whole once a line (the next prompt) follows it.
    let prefix = format!("{marker}=");
    let pid = |text: &str| -> Option<u32> {
        let lines: Vec<&str> = text.lines().collect();
        lines.iter().enumerate().rev().find_map(|(i, line)| {
            let pid = line.strip_prefix(&prefix)?.trim().parse().ok()?;
            (i + 1 < lines.len()).then_some(pid)
        })
    };
    let found = tokio::time::timeout(TIMEOUT, async {
        loop {
            if let Some(pid) = pid(&screen(session)) {
                return Some(pid);
            }
            session.next_event().await?;
        }
    })
    .await;
    match found {
        Ok(Some(pid)) => pid,
        _ => panic!("no {prefix} line; the screen:\n{}", screen(session)),
    }
}

#[tokio::test]
async fn attaches_a_new_session_and_types_into_it() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    assert!(bridge.server().has(neno_proto::capability::ATTACH));
    let storage = bridge.storage().expect("a storage report");
    assert_eq!(storage.quota, 2 * 1024 * 1024 * 1024);
    assert!(!storage.is_full());

    let id = create(&bridge, &sandbox).await;
    let mut session = bridge.attach(&id, sized(100, 30)).await.expect("attach");
    assert!(session.in_control());
    assert_eq!(session.size(), Some((100, 30)));
    assert!(session.replica().is_caught_up());
    run(&mut session, "echo hello-$((6*7))", "hello-42").await;
    assert_eq!(digest_agrees(&mut session).await, Some(true));

    let listed = bridge.list_sessions().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].session_id, id);
    assert_eq!(listed[0].state, SessionState::Running);
    assert_eq!(listed[0].attachers, Some(1));

    session.detach(TIMEOUT).await.expect("detach");
    assert!(!session.is_attached());
    assert_eq!(
        bridge.list_sessions().await.unwrap()[0].attachers,
        Some(0),
        "detached, still running"
    );
}

/// The `neno-server` processes running with this sandbox's state
/// directory.
fn server_processes(sandbox: &Sandbox) -> Vec<u32> {
    let server = std::fs::canonicalize(common::server_bin()).unwrap();
    let mut wanted = b"XDG_STATE_HOME=".to_vec();
    wanted.extend_from_slice(sandbox.state_home.as_os_str().as_encoded_bytes());
    let mut pids: Vec<u32> = std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .filter(|pid: &u32| {
            std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| exe == server)
                && common::is_running(*pid)
                && std::fs::read(format!("/proc/{pid}/environ"))
                    .is_ok_and(|env| env.split(|&b| b == 0).any(|var| var == wanted))
        })
        .collect();
    pids.sort();
    pids
}

/// No daemon (ADR 0001): bridges find each Session's worker by its socket,
/// and once they exit nothing of neno-server runs but the workers.
#[tokio::test]
async fn once_the_bridges_exit_only_the_session_workers_remain() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let attached = create(&bridge, &sandbox).await;
    let detached = create(&bridge, &sandbox).await;
    let mut session = bridge.attach(&detached, sized(80, 24)).await.unwrap();
    run(&mut session, "echo here-$((6*7))", "here-42").await;
    session.detach(TIMEOUT).await.unwrap();
    let mut session = bridge.attach(&attached, sized(80, 24)).await.unwrap();
    run(&mut session, "echo here-$((6*7))", "here-42").await;
    let other = start(&sandbox).await;
    assert_eq!(other.list_sessions().await.unwrap().len(), 2);
    other.close().await;
    // The Client goes away with a Session still attached.
    drop(session);
    bridge.close().await;

    let mut workers = vec![
        sandbox.worker_pid(&attached).unwrap(),
        sandbox.worker_pid(&detached).unwrap(),
    ];
    workers.sort();
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let running = server_processes(&sandbox);
        if running == workers {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "neno-server processes {:?}, workers {workers:?}",
            running
                .iter()
                .map(|pid| {
                    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
                    format!(
                        "{pid}: {}",
                        String::from_utf8_lossy(&cmdline).replace('\0', " ")
                    )
                })
                .collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // And it stays so.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server_processes(&sandbox), workers);
}

/// Closing a Bridge returns once its program has exited: until then the
/// program keeps its Release in use, and a clean-up right after the close
/// would keep a Release no Session uses (ADR 0009). The bridge here is a
/// wrapper that takes a moment to exit after `neno-server` does.
#[tokio::test]
async fn closing_a_bridge_waits_for_its_program_to_exit() {
    let sandbox = Sandbox::new();
    let exited = sandbox.root.join("exited");
    let wrapper = sandbox.root.join("slow-exit");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin\n{:?} \"$@\"\nsleep 0.5\ntouch {:?}\n",
            std::fs::canonicalize(common::server_bin()).unwrap(),
            exited
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        &wrapper,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let Launcher::Local { env, .. } = launcher(&sandbox) else {
        unreachable!()
    };
    let launcher = Launcher::Local {
        program: wrapper,
        env,
    };
    let bridge = Bridge::start(launcher, options("desk")).await.unwrap();
    assert!(bridge.list_sessions().await.unwrap().is_empty());
    bridge.close().await;
    assert!(exited.exists(), "the bridge was still running");
}

/// A bridge started with the test-only override that leaves
/// `capabilities` out of its Hello (and ignores their requests, as a
/// Release without them would).
async fn start_without(sandbox: &Sandbox, capabilities: &[&str]) -> Result<Bridge, BridgeError> {
    let Launcher::Local { program, mut env } = launcher(sandbox) else {
        unreachable!()
    };
    env.push((
        "NENO_TEST_HIDE_CAPABILITIES".into(),
        capabilities.join(",").into(),
    ));
    Bridge::start(Launcher::Local { program, env }, options("desk")).await
}

/// The Client goes by the capabilities the bridge announces: it never sends
/// a request a bridge left out, and says what is missing instead.
#[tokio::test]
async fn features_a_bridge_leaves_out_of_its_hello_are_skipped() {
    use neno_proto::capability;
    let sandbox = Sandbox::new();
    let quick = Duration::from_secs(3);
    let hidden = [
        capability::STORAGE,
        capability::RELEASES,
        capability::MOVE,
        capability::DOCTOR,
    ];
    // Starting asks for storage only if the bridge offers it.
    let bridge = tokio::time::timeout(quick, start_without(&sandbox, &hidden))
        .await
        .expect("no storage request")
        .expect("start the bridge");
    for capability in hidden {
        assert!(!bridge.server().has(capability), "{capability}");
    }
    assert!(bridge.storage().is_none());
    let removed = tokio::time::timeout(quick, bridge.remove_unused_releases())
        .await
        .expect("no clean-up request");
    assert_eq!(removed.unwrap(), Vec::<String>::new());
    fn unsupported<T>(result: Result<T, BridgeError>, wanted: &str) {
        match result {
            Err(BridgeError::Unsupported { missing, .. }) => assert_eq!(missing, [wanted]),
            other => panic!("{wanted}: {:?}", other.map(|_| ())),
        }
    }
    let id = create(&bridge, &sandbox).await;
    unsupported(
        tokio::time::timeout(quick, bridge.move_session(&id))
            .await
            .expect("no Move request"),
        capability::MOVE,
    );
    unsupported(
        tokio::time::timeout(quick, bridge.diagnose())
            .await
            .expect("no Diagnose request"),
        capability::DOCTOR,
    );
    // Everything else still works.
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    run(&mut session, "echo still-$((6*7))", "still-42").await;

    // Without Sessions or attaching there is nothing to use.
    let refused = start_without(&sandbox, &[capability::SESSIONS]).await;
    unsupported(refused, capability::SESSIONS);
}

#[tokio::test]
async fn the_replica_agrees_with_the_worker_during_live_output() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let id = create(&bridge, &sandbox).await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    session
        .input(b"seq 1 40000; echo done-$((1+1))\n".to_vec())
        .unwrap();
    // Ask for digests while the output streams in: each must match the
    // replica exactly at the event it covers.
    let mut compared = 0;
    let mut outputs = 0;
    let finished = tokio::time::timeout(TIMEOUT, async {
        session.request_digest().unwrap();
        while let Some(event) = session.next_event().await {
            match event {
                SessionEvent::Output => outputs += 1,
                SessionEvent::Digest {
                    agrees, sequence, ..
                } => {
                    assert_eq!(agrees, Some(true), "the replica disagrees at {sequence}");
                    compared += 1;
                    if screen(&session).contains("done-2") {
                        return;
                    }
                    session.request_digest().unwrap();
                }
                SessionEvent::Closed { reason } => panic!("closed: {reason}"),
                // The attach's own Control and catch-up events.
                _ => {}
            }
        }
    })
    .await;
    assert!(finished.is_ok(), "the output never finished");
    assert!(
        compared >= 2,
        "only {compared} digests over {outputs} outputs"
    );
}

#[tokio::test]
async fn attaching_again_catches_up_by_replay() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let id = create(&bridge, &sandbox).await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    run(&mut session, "echo before-$((2*3))", "before-6").await;
    // Output that arrives while detached.
    session
        .input(b"sleep 0.5; echo while-$((3*3))\n".to_vec())
        .unwrap();
    session.detach(TIMEOUT).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    bridge.reattach(&mut session).await.expect("attach again");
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
    wait_for_text(&mut session, "while-9").await;
    assert_eq!(digest_agrees(&mut session).await, Some(true));

    // A fresh replica has nothing to replay onto: a snapshot.
    let mut other = bridge.attach(&id, sized(80, 24)).await.unwrap();
    let caught_up = wait_for_event(&mut other, "the catch-up", |e| {
        matches!(e, SessionEvent::CaughtUp { .. })
    })
    .await;
    assert_eq!(
        caught_up,
        SessionEvent::CaughtUp {
            method: SyncMethod::Snapshot
        }
    );
    assert!(screen(&other).contains("while-9"));
    assert_eq!(digest_agrees(&mut other).await, Some(true));
}

#[tokio::test]
async fn resizes_and_presentation_facts_reach_the_session() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let id = create(&bridge, &sandbox).await;
    let mut facts = neno_proto::PresentationFacts {
        background: 0x102030,
        foreground: 0xe0e0e0,
        cursor: 0xffffff,
        palette: (0..256).map(|i| i * 0x010101 % 0x1000000).collect(),
        cell_width: 9,
        cell_height: 18,
        appearance: neno_proto::Appearance::Dark as i32,
    };
    let mut session = bridge
        .attach(
            &id,
            AttachOptions {
                presentation: Some(facts.clone()),
                ..sized(90, 30)
            },
        )
        .await
        .unwrap();
    run(&mut session, "stty size", "30 90").await;
    session.resize(120, 40).unwrap();
    wait_for_event(&mut session, "the resize", |e| {
        *e == SessionEvent::Resized {
            cols: 120,
            rows: 40,
        }
    })
    .await;
    run(&mut session, "stty size", "40 120").await;
    assert_eq!(session.size(), Some((120, 40)));
    assert_eq!(digest_agrees(&mut session).await, Some(true));

    // The worker keeps the facts in the Session's record, and answers
    // queries from them.
    let record = || {
        let path = sandbox
            .state_home
            .join("neno/machines")
            .read_dir()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("sessions")
            .join(&id)
            .join("session.json");
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        json["presentation"]["background"]
            .as_str()
            .map(str::to_owned)
    };
    until("the facts in the record", || {
        record().as_deref() == Some("#102030")
    })
    .await;
    facts.background = 0x405060;
    session.set_presentation(facts).unwrap();
    until("the new facts in the record", || {
        record().as_deref() == Some("#405060")
    })
    .await;
}

#[tokio::test]
async fn the_latest_attach_takes_control_and_others_are_read_only() {
    let sandbox = Sandbox::new();
    let desk = Bridge::start(launcher(&sandbox), options("desk"))
        .await
        .unwrap();
    let laptop = Bridge::start(launcher(&sandbox), options("laptop"))
        .await
        .unwrap();
    let id = create(&desk, &sandbox).await;
    let mut at_desk = desk.attach(&id, sized(100, 30)).await.unwrap();
    let mut on_laptop = laptop.attach(&id, sized(80, 24)).await.unwrap();
    assert!(on_laptop.in_control());
    assert_eq!(on_laptop.size(), Some((80, 24)), "the size follows Control");
    wait_for_event(&mut at_desk, "losing Control", |e| {
        *e == SessionEvent::Control {
            in_control: false,
            holder: "laptop".to_owned(),
        }
    })
    .await;
    assert!(!at_desk.in_control());
    assert_eq!(at_desk.holder(), "laptop");
    assert_eq!(
        at_desk.input(b"echo nope\n".to_vec()),
        Err(neno_client_core::bridge::InputError::ReadOnly {
            holder: "laptop".to_owned()
        })
    );
    run(&mut on_laptop, "echo from-$((10+1))", "from-11").await;
    wait_for_text(&mut at_desk, "from-11").await;

    // Taking Control back brings the desk's size along.
    at_desk.take_control().unwrap();
    wait_for_event(&mut at_desk, "Control", |e| {
        matches!(
            e,
            SessionEvent::Control {
                in_control: true,
                ..
            }
        )
    })
    .await;
    wait_for_event(&mut on_laptop, "losing Control", |e| {
        matches!(
            e,
            SessionEvent::Control {
                in_control: false,
                ..
            }
        )
    })
    .await;
    run(&mut at_desk, "stty size", "30 100").await;
    assert_eq!(digest_agrees(&mut at_desk).await, Some(true));
    assert_eq!(digest_agrees(&mut on_laptop).await, Some(true));

    // When the holder detaches, Control passes back, with its size.
    at_desk.detach(TIMEOUT).await.unwrap();
    wait_for_event(&mut on_laptop, "Control passed on", |e| {
        matches!(
            e,
            SessionEvent::Control {
                in_control: true,
                ..
            }
        )
    })
    .await;
    run(&mut on_laptop, "stty size", "24 80").await;
}

#[tokio::test]
async fn a_session_whose_shell_exits_ends() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let id = create(&bridge, &sandbox).await;
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    session.input(b"exit 7\n".to_vec()).unwrap();
    let ended = wait_for_event(&mut session, "the end", |e| {
        matches!(e, SessionEvent::Ended { .. })
    })
    .await;
    assert_eq!(
        ended,
        SessionEvent::Ended {
            exit_code: Some(7),
            signal: None,
            terminated: false
        }
    );
    assert!(!session.is_attached());
    assert_eq!(session.next_event().await, None);
    assert!(bridge.list_sessions().await.unwrap().is_empty());
}

#[tokio::test]
async fn attaching_an_interrupted_session_recovers_it() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let created = bridge
        .create_session(&NewSession {
            name: Some("build".to_owned()),
            ..NewSession::default()
        })
        .await
        .unwrap();
    let id = created.session_id.clone();
    sandbox.track(&id);
    let work = sandbox.home.join("work dir");
    std::fs::create_dir_all(&work).unwrap();
    let mut session = bridge.attach(&id, sized(80, 24)).await.unwrap();
    assert_eq!(session.generation(), 1);
    run(&mut session, "cd ~/'work dir' && echo in-$((4+4))", "in-8").await;
    let old_shell = shell_pid(&mut session, "old").await;
    // Listing records the shell's directory.
    bridge.list_sessions().await.unwrap();
    session.detach(TIMEOUT).await.unwrap();

    // The worker dies the way a reboot would kill it: no clean-up.
    kill(sandbox.worker_pid(&id).unwrap(), "KILL");
    until("the Session to be Interrupted", || {
        sandbox
            .listed(&id)
            .is_some_and(|listed| listed["state"] == "interrupted")
    })
    .await;
    let listed = bridge.list_sessions().await.unwrap();
    assert_eq!(listed[0].state, SessionState::Interrupted);

    let mut recovered = bridge.attach(&id, sized(80, 24)).await.expect("Recover");
    assert_eq!(recovered.session_id(), id);
    assert_eq!(recovered.generation(), 2);
    assert_eq!(recovered.name(), Some("build"));
    assert!(recovered.in_control());
    let new_shell = shell_pid(&mut recovered, "new").await;
    assert_ne!(new_shell, old_shell, "a fresh shell");
    run(&mut recovered, "pwd", &work.display().to_string()).await;
    assert_eq!(digest_agrees(&mut recovered).await, Some(true));
    let listed = bridge.list_sessions().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, SessionState::Running);
    assert_eq!(listed[0].created_at, created.created_at);
    // Its screen is saved as the new generation.
    let export = sandbox
        .server()
        .args(["session", "export", &id, "--output"])
        .arg(sandbox.root.join("export"))
        .output()
        .unwrap();
    assert!(export.status.success(), "{export:?}");
    let saved: serde_json::Value = serde_json::from_slice(&export.stdout).unwrap();
    assert_eq!(saved["generation"], 2, "{saved}");

    // The old replica can't type into the new generation: attaching again
    // catches it up with the Recovered Session.
    bridge.reattach(&mut session).await.unwrap();
    assert_eq!(session.generation(), 2);
    assert_eq!(digest_agrees(&mut session).await, Some(true));
}

#[tokio::test]
async fn two_clients_attaching_an_interrupted_session_recover_it_once() {
    let sandbox = Sandbox::new();
    let desk = Bridge::start(launcher(&sandbox), options("desk"))
        .await
        .unwrap();
    let laptop = Bridge::start(launcher(&sandbox), options("laptop"))
        .await
        .unwrap();
    let id = create(&desk, &sandbox).await;
    kill(sandbox.worker_pid(&id).unwrap(), "KILL");
    until("the Session to be Interrupted", || {
        sandbox
            .listed(&id)
            .is_some_and(|listed| listed["state"] == "interrupted")
    })
    .await;
    let (a, b) = tokio::join!(
        desk.attach(&id, sized(80, 24)),
        laptop.attach(&id, sized(80, 24))
    );
    let (mut a, mut b) = (a.expect("desk attaches"), b.expect("laptop attaches"));
    assert_eq!((a.generation(), b.generation()), (2, 2));
    // The later attach holds Control; the other hears it lost it.
    let lost = |e: &SessionEvent| {
        matches!(
            e,
            SessionEvent::Control {
                in_control: false,
                ..
            }
        )
    };
    let a_lost = tokio::select! {
        _ = wait_for_event(&mut a, "losing Control", lost) => true,
        _ = wait_for_event(&mut b, "losing Control", lost) => false,
    };
    let (holder, other) = if a_lost {
        (&mut b, &mut a)
    } else {
        (&mut a, &mut b)
    };
    let first = shell_pid(holder, "first").await;
    other.take_control().unwrap();
    wait_for_event(other, "Control", |e| {
        matches!(
            e,
            SessionEvent::Control {
                in_control: true,
                ..
            }
        )
    })
    .await;
    let second = shell_pid(other, "second").await;
    assert_eq!(first, second, "one fresh shell");
}

#[tokio::test]
async fn login_scripts_that_print_are_explained() {
    let sandbox = Sandbox::new();
    // A "login shell" that greets before neno-server starts.
    let script = sandbox.root.join("noisy-server");
    common::write_executable(
        &script,
        format!(
            "#!/bin/sh\necho 'Welcome to the build farm!'\nexec '{}' \"$@\"\n",
            common::server_bin()
        )
        .as_bytes(),
    );
    let launcher = Launcher::Local {
        program: script,
        env: sandbox
            .env()
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    };
    match Bridge::start(launcher, options("desk")).await {
        Err(BridgeError::Noise { output }) => {
            assert!(
                output.starts_with("Welcome to the build farm!"),
                "{output:?}"
            )
        }
        other => panic!("expected Noise, got {other:?}"),
    }
}

#[tokio::test]
async fn attaching_a_session_that_does_not_exist_is_refused() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    match bridge.attach("0123456789abcdef", sized(80, 24)).await {
        Err(error) => assert_eq!(error.code(), Some(neno_proto::ErrorCode::NoSuchSession)),
        Ok(_) => panic!("attached a Session that doesn't exist"),
    }
    // The control channel is unaffected.
    assert!(bridge.list_sessions().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_session_of_another_build_with_the_same_release_id_is_refused() {
    let sandbox = Sandbox::new();
    // A worker started from another binary that carries this Release ID.
    let session = sandbox.create_session_with(|command| {
        command.env("NENO_TEST_BUILD_SHA256", "another-build");
    });
    let bridge = start(&sandbox).await;
    match bridge.attach(&session, sized(80, 24)).await {
        Err(error) => {
            assert_eq!(error.code(), Some(neno_proto::ErrorCode::OtherBuild));
            let message = error.to_string();
            assert!(
                message.contains("different neno-server build with the same Release ID"),
                "{message}"
            );
        }
        Ok(_) => panic!("piped to a worker of another build"),
    }
    // A Session of this build still attaches.
    let ours = create(&bridge, &sandbox).await;
    bridge.attach(&ours, sized(80, 24)).await.expect("attach");
}
