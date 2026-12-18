//! Files to and from where the shell is (ticket 35), through the client
//! core's Session API against real `neno-server bridge` processes started
//! in a sandbox: the attached Client learns the directory the shell
//! reports at each prompt, and `neno get FILE` inside the Session asks the
//! Client in Control to download the file.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::{Sandbox, TIMEOUT};
use neno_client_core::bridge::{
    AttachOptions, AttachedSession, Bridge, BridgeOptions, ClientIdentity, Launcher, NewSession,
    SessionEvent,
};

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

async fn start(sandbox: &Sandbox, name: &str) -> Bridge {
    let options = BridgeOptions {
        client: ClientIdentity::new(name),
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
    bridge.attach(id, options).await.expect("attach")
}

fn screen(session: &AttachedSession) -> String {
    session
        .terminal()
        .map(|terminal| terminal.screen_text().unwrap())
        .unwrap_or_default()
}

/// Reads events until `check` finds what it wants in one.
async fn wait_for<T>(
    session: &mut AttachedSession,
    what: &str,
    mut check: impl FnMut(&AttachedSession, &SessionEvent) -> Option<T>,
) -> T {
    let found = tokio::time::timeout(TIMEOUT, async {
        while let Some(event) = session.next_event().await {
            if let Some(found) = check(session, &event) {
                return Some(found);
            }
        }
        None
    })
    .await;
    match found {
        Ok(Some(found)) => found,
        _ => panic!("{what} never came; the screen:\n{}", screen(session)),
    }
}

async fn wait_for_text(session: &mut AttachedSession, text: &str) {
    if screen(session).contains(text) {
        return;
    }
    wait_for(session, text, |session, _| {
        screen(session).contains(text).then_some(())
    })
    .await;
}

async fn download_request(session: &mut AttachedSession) -> Vec<PathBuf> {
    wait_for(session, "a download request", |_, event| match event {
        SessionEvent::DownloadRequested { paths } => Some(paths.clone()),
        _ => None,
    })
    .await
}

#[tokio::test]
async fn the_client_knows_the_directory_the_shell_reports_at_each_prompt() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox, "desk").await;
    let id = new_session(&bridge, &sandbox).await;
    let mut session = attach(&bridge, &id).await;
    let home = sandbox.home.canonicalize().unwrap();
    wait_for(&mut session, "the home directory", |session, _| {
        (session.cwd() == Some(home.as_path())).then_some(())
    })
    .await;

    let project = home.join("my project");
    std::fs::create_dir(&project).unwrap();
    session.input(b"cd 'my project'\n".to_vec()).unwrap();
    wait_for(&mut session, "the new directory", |session, event| {
        (matches!(event, SessionEvent::WorkingDirectory)
            && session.cwd() == Some(project.as_path()))
        .then_some(())
    })
    .await;

    // A Client attaching now hears it after its catch-up.
    let other = start(&sandbox, "laptop").await;
    let mut late = attach(&other, &id).await;
    wait_for(&mut late, "the directory", |session, _| {
        (session.cwd() == Some(project.as_path())).then_some(())
    })
    .await;
}

#[tokio::test]
async fn neno_get_asks_the_client_in_control_to_download_the_files() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox, "desk").await;
    let id = new_session(&bridge, &sandbox).await;
    let mut session = attach(&bridge, &id).await;
    wait_for_text(&mut session, "$").await;
    let home = sandbox.home.canonicalize().unwrap();
    std::fs::create_dir(home.join("out")).unwrap();
    std::fs::write(home.join("out/report.txt"), "results").unwrap();
    std::fs::write(home.join("notes.md"), "notes").unwrap();

    session
        .input(b"cd out && neno get report.txt ../notes.md; echo \"status=$?\"\n".to_vec())
        .unwrap();

    assert_eq!(
        download_request(&mut session).await,
        [home.join("out/report.txt"), home.join("out/../notes.md")]
    );
    wait_for_text(&mut session, "status=0").await;
    assert!(
        screen(&session).contains("report.txt, notes.md: downloading to desk"),
        "{}",
        screen(&session)
    );
}

#[tokio::test]
async fn neno_get_refuses_what_it_cannot_send() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox, "desk").await;
    let id = new_session(&bridge, &sandbox).await;
    let mut session = attach(&bridge, &id).await;
    wait_for_text(&mut session, "$").await;
    std::fs::create_dir(sandbox.home.join("dir")).unwrap();

    session
        .input(b"neno get missing.txt; echo \"one=$?\"\n".to_vec())
        .unwrap();
    wait_for_text(&mut session, "one=1").await;
    session
        .input(b"neno get dir; echo \"two=$?\"\n".to_vec())
        .unwrap();
    wait_for_text(&mut session, "two=1").await;
    session
        .input(b"neno get; echo \"three=$?\"\n".to_vec())
        .unwrap();
    wait_for_text(&mut session, "three=2").await;

    let shown = screen(&session);
    assert!(
        shown.contains("neno get: missing.txt: no such file"),
        "{shown}"
    );
    assert!(shown.contains("neno get: dir: not a file"), "{shown}");
    // Nothing was asked for.
    let events = tokio::time::timeout(Duration::from_millis(300), async {
        let mut asked = false;
        while let Some(event) = session.try_next_event() {
            asked |= matches!(event, SessionEvent::DownloadRequested { .. });
        }
        asked
    })
    .await;
    assert_eq!(events, Ok(false));
}

#[test]
fn neno_get_without_a_client_says_so() {
    // The debug attach command doesn't take download requests.
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut attacher = sandbox.attach(&session);
    std::fs::write(sandbox.home.join("file.txt"), "x").unwrap();

    attacher.type_bytes(b"neno get file.txt; echo \"status=$?\"\n");
    attacher.wait_for_line("the status", |line| line == "status=1");
    assert!(
        attacher
            .screen()
            .contains("neno get: no neno window shows this Session"),
        "{}",
        attacher.screen()
    );
}
