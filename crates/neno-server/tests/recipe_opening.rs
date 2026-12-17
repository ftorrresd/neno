//! Opening a Recipe (ADR 0017) through the client core
//! (`neno_client_core::recipes`) against real `neno-server bridge`
//! processes started in a sandbox: each Tab's Session is found by the
//! Recipe and Tab it records, or created with the Tab's name, directory
//! and commands; opening again reuses (or Recovers) what is there and runs
//! nothing in it; two Clients opening at once create one Session per Tab;
//! and one Host's part waits for its Host without holding up the others.
//!
//! The Tabs' commands append to `~/log`, so the log says what ran, and
//! how often.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::time::Duration;

use common::{Sandbox, TIMEOUT};
use neno_client_core::bridge::{
    AttachOptions, BridgeOptions, ClientIdentity, Launcher, NewSession, RecipeLink, SessionState,
};
use neno_client_core::config::{Recipe, RecipeTab};
use neno_client_core::connection::{Connection, ReconnectPolicy};
use neno_client_core::recipes::{
    HostOpened, HostPart, OpenOptions, Opened, RecipeError, RecipeOpening, RecipePlan,
    open_host_tabs,
};

/// A sandbox with the `api` Recipe's project directory.
fn sandbox() -> Sandbox {
    let sandbox = Sandbox::new();
    fs::create_dir(sandbox.home.join("project")).expect("~/project");
    sandbox
}

fn launcher_at(sandbox: &Sandbox, program: PathBuf) -> Launcher {
    Launcher::Local {
        program,
        env: sandbox
            .env()
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    }
}

fn quick() -> ReconnectPolicy {
    ReconnectPolicy {
        first_delay: Duration::from_millis(100),
        max_delay: Duration::from_millis(400),
        heartbeat_interval: Duration::from_millis(500),
        heartbeat_timeout: Duration::from_secs(2),
    }
}

fn options(client: &str) -> BridgeOptions {
    BridgeOptions {
        client: ClientIdentity::new(client),
        request_timeout: TIMEOUT,
        ..BridgeOptions::default()
    }
}

/// A Connection of the Client `client` to the sandbox's machine, through
/// bridges run from `program`.
fn connection_through(sandbox: &Sandbox, client: &str, program: PathBuf) -> Connection {
    Connection::over(launcher_at(sandbox, program), options(client), quick())
}

/// A connected Connection of the Client `client`.
async fn connect(sandbox: &Sandbox, client: &str) -> Connection {
    let connection = connection_through(sandbox, client, common::server_bin().into());
    connection.connected().await.expect("connected");
    connection
}

/// A Tab on `host` whose commands log that they ran (and where).
fn tab(name: &str, host: &str, directory: Option<&str>) -> RecipeTab {
    RecipeTab {
        name: name.to_owned(),
        host: host.to_owned(),
        directory: directory.map(str::to_owned),
        commands: vec![format!("echo {name} ran in $PWD >> ~/log")],
        focus: false,
    }
}

/// The `api` Recipe: `dev` in `~/project`, and `logs`, both on `box`.
fn api() -> Recipe {
    Recipe {
        name: "api".to_owned(),
        tabs: vec![tab("dev", "box", Some("project")), tab("logs", "box", None)],
    }
}

fn run() -> OpenOptions {
    OpenOptions {
        run_commands: true,
        attach: AttachOptions {
            cols: 100,
            rows: 30,
            ..AttachOptions::default()
        },
        open_sessions: Vec::new(),
    }
}

/// Opens `recipe`'s part on `host`, and checks it all opened.
async fn open(
    sandbox: &Sandbox,
    connection: &Connection,
    recipe: &Recipe,
    host: &str,
    options: &OpenOptions,
) -> HostOpened {
    let plan = RecipePlan::new(recipe);
    let opened = open_host_tabs(connection, &recipe.name, plan.host(host).unwrap(), options).await;
    assert!(opened.error.is_none(), "{:?}", opened.error);
    for tab in &opened.tabs {
        sandbox.track(&tab.session.session_id);
    }
    opened
}

fn log(sandbox: &Sandbox) -> Vec<String> {
    let mut lines: Vec<String> = fs::read_to_string(sandbox.home.join("log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    lines.sort();
    lines
}

/// Waits until `~/log` has `lines` lines, and returns them, sorted.
async fn wait_for_log(sandbox: &Sandbox, lines: usize) -> Vec<String> {
    let waited = tokio::time::timeout(TIMEOUT, async {
        loop {
            let log = log(sandbox);
            if log.len() >= lines {
                return log;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    waited.unwrap_or_else(|_| panic!("~/log never had {lines} lines: {:?}", log(sandbox)))
}

/// Gives commands that shouldn't run the time to run anyway.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(1500)).await;
}

fn ids(opened: &HostOpened) -> Vec<String> {
    opened
        .tabs
        .iter()
        .map(|tab| tab.session.session_id.clone())
        .collect()
}

fn how(opened: &HostOpened) -> Vec<(&str, Opened)> {
    opened
        .tabs
        .iter()
        .map(|tab| (tab.tab.as_str(), tab.opened))
        .collect()
}

fn link(recipe: &str, tab: &str) -> Option<RecipeLink> {
    Some(RecipeLink {
        recipe: recipe.to_owned(),
        tab: tab.to_owned(),
    })
}

#[tokio::test]
async fn opening_a_recipe_creates_each_tab_with_its_name_directory_commands_and_link() {
    let sandbox = sandbox();
    let connection = connect(&sandbox, "desk").await;

    let opened = open(&sandbox, &connection, &api(), "box", &run()).await;

    assert_eq!(
        how(&opened),
        [("dev", Opened::Created), ("logs", Opened::Created)]
    );
    for tab in &opened.tabs {
        assert_eq!(tab.session.name.as_deref(), Some(tab.tab.as_str()));
        assert_eq!(tab.session.recipe, link("api", &tab.tab));
        let attached = tab.attached.as_ref().expect("attached");
        assert_eq!(attached.session_id(), tab.session.session_id);
    }
    let home = sandbox.home.display();
    assert_eq!(
        wait_for_log(&sandbox, 2).await,
        [
            format!("dev ran in {home}/project"),
            format!("logs ran in {home}"),
        ]
    );
}

#[tokio::test]
async fn reopening_reuses_the_sessions_and_runs_nothing_in_them() {
    let sandbox = sandbox();
    let connection = connect(&sandbox, "desk").await;
    let first = open(&sandbox, &connection, &api(), "box", &run()).await;
    wait_for_log(&sandbox, 2).await;
    let first_ids = ids(&first);
    drop(first);

    let again = open(&sandbox, &connection, &api(), "box", &run()).await;

    assert_eq!(
        how(&again),
        [("dev", Opened::Reused), ("logs", Opened::Reused)]
    );
    assert_eq!(ids(&again), first_ids);
    assert!(again.tabs.iter().all(|tab| tab.attached.is_some()));
    settle().await;
    assert_eq!(log(&sandbox).len(), 2, "{:?}", log(&sandbox));
    let listed = connection.list_sessions().await.unwrap();
    assert_eq!(listed.len(), 2, "{listed:?}");
}

#[tokio::test]
async fn reopening_creates_only_the_missing_tabs() {
    let sandbox = sandbox();
    let connection = connect(&sandbox, "desk").await;
    let first = open(&sandbox, &connection, &api(), "box", &run()).await;
    wait_for_log(&sandbox, 2).await;
    let logs = first.tabs[1].session.session_id.clone();
    drop(first);
    connection.terminate_session(&logs).await.unwrap();

    let again = open(&sandbox, &connection, &api(), "box", &run()).await;

    assert_eq!(
        how(&again),
        [("dev", Opened::Reused), ("logs", Opened::Created)]
    );
    assert_ne!(again.tabs[1].session.session_id, logs);
    let log = wait_for_log(&sandbox, 3).await;
    settle().await;
    let log_now = self::log(&sandbox);
    assert_eq!(log_now, log);
    assert_eq!(
        log.iter()
            .filter(|line| line.starts_with("logs ran"))
            .count(),
        2
    );
    assert_eq!(
        log.iter()
            .filter(|line| line.starts_with("dev ran"))
            .count(),
        1
    );
}

#[tokio::test]
async fn a_renamed_session_is_still_reused() {
    let sandbox = sandbox();
    let connection = connect(&sandbox, "desk").await;
    let first = open(&sandbox, &connection, &api(), "box", &run()).await;
    let dev = first.tabs[0].session.session_id.clone();
    drop(first);
    connection.rename_session(&dev, "my server").await.unwrap();
    // A Session merely named like a Tab isn't the Tab's.
    let impostor = connection
        .create_session(&NewSession {
            name: Some("dev".to_owned()),
            ..NewSession::default()
        })
        .await
        .unwrap();
    sandbox.track(&impostor.session_id);

    let again = open(&sandbox, &connection, &api(), "box", &run()).await;

    assert_eq!(again.tabs[0].opened, Opened::Reused);
    assert_eq!(again.tabs[0].session.session_id, dev);
    assert_eq!(again.tabs[0].session.name.as_deref(), Some("my server"));
}

#[tokio::test]
async fn an_interrupted_session_is_recovered_and_its_commands_are_not_run_again() {
    let sandbox = sandbox();
    let connection = connect(&sandbox, "desk").await;
    let first = open(&sandbox, &connection, &api(), "box", &run()).await;
    wait_for_log(&sandbox, 2).await;
    let dev = first.tabs[0].session.session_id.clone();
    drop(first);
    let worker = sandbox.worker_pid(&dev).expect("a worker");
    common::kill(worker, "KILL");
    tokio::time::timeout(TIMEOUT, async {
        while common::is_running(worker) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the worker died");

    let again = open(&sandbox, &connection, &api(), "box", &run()).await;

    assert_eq!(
        how(&again),
        [("dev", Opened::Recovered), ("logs", Opened::Reused)]
    );
    assert_eq!(again.tabs[0].session.session_id, dev);
    let listed = connection.list_sessions().await.unwrap();
    assert!(
        listed
            .iter()
            .all(|session| session.state == SessionState::Running),
        "{listed:?}"
    );
    settle().await;
    assert_eq!(log(&sandbox).len(), 2, "{:?}", log(&sandbox));
}

#[tokio::test]
async fn opening_without_running_creates_the_sessions_without_their_commands() {
    let sandbox = sandbox();
    let connection = connect(&sandbox, "desk").await;
    let options = OpenOptions {
        run_commands: false,
        ..run()
    };

    let opened = open(&sandbox, &connection, &api(), "box", &options).await;

    assert_eq!(
        how(&opened),
        [("dev", Opened::Created), ("logs", Opened::Created)]
    );
    settle().await;
    assert!(log(&sandbox).is_empty(), "{:?}", log(&sandbox));
}

#[tokio::test]
async fn a_session_open_in_the_window_is_not_attached_again() {
    let sandbox = sandbox();
    let connection = connect(&sandbox, "desk").await;
    let first = open(&sandbox, &connection, &api(), "box", &run()).await;
    let options = OpenOptions {
        open_sessions: vec![first.tabs[0].session.session_id.clone()],
        ..run()
    };

    let again = open(&sandbox, &connection, &api(), "box", &options).await;

    assert_eq!(again.tabs[0].opened, Opened::Reused);
    assert!(again.tabs[0].attached.is_none());
    assert!(again.tabs[1].attached.is_some());
}

#[tokio::test]
async fn two_clients_opening_at_once_create_one_session_per_tab() {
    let sandbox = sandbox();
    let desk = connect(&sandbox, "desk").await;
    let laptop = connect(&sandbox, "laptop").await;

    let (recipe, options) = (api(), run());
    let (on_desk, on_laptop) = tokio::join!(
        open(&sandbox, &desk, &recipe, "box", &options),
        open(&sandbox, &laptop, &recipe, "box", &options),
    );

    assert_eq!(ids(&on_desk), ids(&on_laptop));
    for (desk_tab, laptop_tab) in on_desk.tabs.iter().zip(&on_laptop.tabs) {
        let created = [desk_tab.opened, laptop_tab.opened]
            .iter()
            .filter(|opened| **opened == Opened::Created)
            .count();
        assert_eq!(created, 1, "{on_desk:?} {on_laptop:?}");
    }
    let listed = desk.list_sessions().await.unwrap();
    assert_eq!(listed.len(), 2, "{listed:?}");
    assert_eq!(wait_for_log(&sandbox, 2).await.len(), 2);
    settle().await;
    assert_eq!(log(&sandbox).len(), 2, "{:?}", log(&sandbox));
}

#[tokio::test]
async fn of_several_sessions_of_a_tab_the_most_recently_attached_is_used() {
    let sandbox = sandbox();
    let connection = connect(&sandbox, "desk").await;
    // Two Sessions of `dev`, as a race without the lock could leave.
    let mut created = Vec::new();
    for _ in 0..2 {
        let session = connection
            .create_session(&NewSession {
                name: Some("dev".to_owned()),
                recipe: link("api", "dev"),
                ..NewSession::default()
            })
            .await
            .unwrap();
        sandbox.track(&session.session_id);
        created.push(session.session_id);
    }
    // Times are in seconds: attach the older one a second later.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let newer = connection
        .attach(&created[1], AttachOptions::default())
        .await;
    drop(newer);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let older = connection
        .attach(&created[0], AttachOptions::default())
        .await;
    drop(older);

    let opened = open(&sandbox, &connection, &api(), "box", &run()).await;

    assert_eq!(opened.tabs[0].opened, Opened::Reused);
    assert_eq!(opened.tabs[0].session.session_id, created[0]);
    let listed = connection.list_sessions().await.unwrap();
    assert_eq!(listed.len(), 3, "the other one is left alone: {listed:?}");
}

#[tokio::test]
async fn an_unreachable_hosts_part_waits_for_it_while_the_other_hosts_open() {
    let sandbox = sandbox();
    // `far` becomes reachable later; `gone` never does.
    let far_bin = sandbox.root.join("far-neno-server");
    let gone_bin = sandbox.root.join("gone-neno-server");
    let recipe = Recipe {
        name: "spread".to_owned(),
        tabs: vec![
            tab("near", "box", None),
            tab("away", "far", None),
            tab("lost", "gone", None),
        ],
    };
    let plan = RecipePlan::new(&recipe);
    let part = |host: &str, connection: Connection| HostPart {
        tabs: plan.host(host).unwrap().clone(),
        connection,
        options: run(),
    };
    let far = connection_through(&sandbox, "desk", far_bin.clone());
    let gone = connection_through(&sandbox, "desk", gone_bin);
    let mut opening = RecipeOpening::start(
        &recipe.name,
        vec![
            part("box", connect(&sandbox, "desk").await),
            part("far", far.clone()),
            part("gone", gone.clone()),
        ],
        None,
    );

    let near = tokio::time::timeout(TIMEOUT, opening.next())
        .await
        .expect("the reachable Host's part")
        .unwrap();
    assert_eq!(near.host, "box");
    assert!(near.error.is_none(), "{:?}", near.error);
    sandbox.track(&near.tabs[0].session.session_id);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(opening.waiting(), ["far", "gone"]);

    // A first connect that fails waits for the user to retry.
    symlink(common::server_bin(), &far_bin).unwrap();
    far.retry();
    let away = tokio::time::timeout(TIMEOUT, opening.next())
        .await
        .expect("the Host's part once it is reachable")
        .unwrap();
    assert_eq!(away.host, "far");
    assert!(away.error.is_none(), "{:?}", away.error);
    sandbox.track(&away.tabs[0].session.session_id);
    assert_eq!(away.tabs[0].opened, Opened::Created);

    assert!(opening.cancel("gone"));
    assert_eq!(
        tokio::time::timeout(TIMEOUT, opening.next())
            .await
            .expect("no more parts")
            .map(|opened| opened.host),
        None
    );
    assert_eq!(wait_for_log(&sandbox, 2).await.len(), 2);
    drop(gone);
}

#[tokio::test]
async fn a_hosts_part_ends_when_its_connection_is_disconnected() {
    let sandbox = sandbox();
    let unreachable = connection_through(&sandbox, "desk", sandbox.root.join("nowhere"));
    let plan = RecipePlan::new(&api());
    let part = plan.host("box").unwrap().clone();
    let waiting = {
        let unreachable = unreachable.clone();
        tokio::spawn(async move { open_host_tabs(&unreachable, "api", &part, &run()).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!waiting.is_finished());

    unreachable.disconnect().await;

    let opened = tokio::time::timeout(TIMEOUT, waiting)
        .await
        .expect("the part ended")
        .unwrap();
    assert!(opened.tabs.is_empty());
    assert!(matches!(opened.error, Some(RecipeError::Disconnected)));
}
