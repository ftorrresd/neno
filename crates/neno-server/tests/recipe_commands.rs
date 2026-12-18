//! A Session created with a starting directory and commands, as a Recipe's
//! Tab creates one (ADR 0017), through the client core's Session API
//! (`neno_client_core::bridge`) against real `neno-server bridge`
//! processes started in a sandbox. The worker types the commands into the
//! shell one at a time, each at a prompt its shell's integration reported,
//! and stops at the first that fails, with an Alert.
//!
//! The programs the commands run record what they receive in `~/log`: a
//! command typed too early would be read by whatever was reading the
//! terminal at the time (a login file's `read`, or the command before it).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{Sandbox, TIMEOUT};
use neno_client_core::bridge::{
    Alert, AttachOptions, AttachedSession, Bridge, BridgeError, BridgeOptions, ClientIdentity,
    CommandFailed, Launcher, NewSession, RecipeLink, SessionEvent, SessionSummary,
};
use neno_proto::ErrorCode;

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

/// A Session of the `api` Recipe's `dev` Tab.
fn recipe_tab(directory: Option<&str>, commands: &[&str]) -> NewSession {
    NewSession {
        name: Some("dev".to_owned()),
        directory: directory.map(PathBuf::from),
        commands: commands.iter().map(|c| c.to_string()).collect(),
        recipe: Some(RecipeLink {
            recipe: "api".to_owned(),
            tab: "dev".to_owned(),
        }),
        ..NewSession::default()
    }
}

async fn create(bridge: &Bridge, sandbox: &Sandbox, new: &NewSession) -> SessionSummary {
    let created = bridge.create_session(new).await.expect("create a Session");
    sandbox.track(&created.session_id);
    created
}

async fn attach(bridge: &Bridge, id: &str) -> AttachedSession {
    let options = AttachOptions {
        cols: 100,
        rows: 30,
        ..AttachOptions::default()
    };
    bridge.attach(id, options).await.expect("attach")
}

fn write(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(path, text).unwrap();
}

/// The lines the Session's programs wrote to `~/log`.
fn log(sandbox: &Sandbox) -> Vec<String> {
    fs::read_to_string(sandbox.home.join("log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Polls `check` without blocking the runtime, whose tasks carry the
/// Sessions' traffic.
async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let waited = tokio::time::timeout(TIMEOUT, async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(waited.is_ok(), "timed out waiting for {what}");
}

fn screen(session: &AttachedSession) -> String {
    session
        .terminal()
        .map(|terminal| terminal.text_with_scrollback().unwrap())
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

/// Applies events until an Alert comes, and returns it.
async fn wait_for_alert(session: &mut AttachedSession) -> Alert {
    let mut seen = Vec::new();
    let found = tokio::time::timeout(TIMEOUT, async {
        while let Some(event) = session.next_event().await {
            match event {
                SessionEvent::Alert(alert) => return Some(alert),
                other => seen.push(other),
            }
        }
        None
    })
    .await;
    match found {
        Ok(Some(alert)) => alert,
        _ => panic!("no Alert; events {seen:?}"),
    }
}

/// The Alerts among the events that come within `wait`.
async fn alerts_within(session: &mut AttachedSession, wait: Duration) -> Vec<Alert> {
    let mut alerts = Vec::new();
    let _ = tokio::time::timeout(wait, async {
        while let Some(event) = session.next_event().await {
            if let SessionEvent::Alert(alert) = event {
                alerts.push(alert);
            }
        }
    })
    .await;
    alerts
}

/// The PIDs of the programs in a Session's shell's process session called
/// `name`.
fn programs_named(sandbox: &Sandbox, session: &str, name: &str) -> Vec<u32> {
    let Some(shell) = sandbox.shell_pid_of(session) else {
        return Vec::new();
    };
    common::session_members(shell)
        .into_iter()
        .filter(|&pid| {
            fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|comm| comm.trim() == name)
        })
        .collect()
}

/// The zsh to test with, if this machine has one.
fn zsh() -> Option<PathBuf> {
    let found = ["/bin/zsh", "/usr/bin/zsh"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.exists());
    if found.is_none() {
        eprintln!("skipped: no zsh on this machine");
    }
    found
}

/// Waits until `~/log` has `lines` lines, and returns them.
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

#[tokio::test]
async fn bash_gets_each_command_at_a_prompt_after_the_one_before_returned() {
    let sandbox = Sandbox::new();
    // A login file that reads the terminal, as a password prompt would:
    // a command typed before the first prompt would land here. And a
    // prompt command that reads it after neno's prompt hook reported: a
    // command typed at the report, before the line editor reads, would
    // land there.
    write(
        &sandbox.home.join(".bash_profile"),
        "PS1='$ '\nread -t 1 line\necho \"profile read [$line]\" >> ~/log\n\
         PROMPT_COMMAND='read -t 0.3 got && echo \"prompt command read [$got]\" >> ~/log'\n",
    );
    let work = sandbox.home.join("work dir");
    fs::create_dir_all(&work).unwrap();
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(
            Some("~/work dir"),
            &[
                // Reads the terminal for a second: the next command typed
                // too early would land here.
                "read -t 1 x; echo \"first read [$x] in $PWD\" >> ~/log",
                "echo second >> ~/log",
            ],
        ),
    )
    .await;

    let lines = wait_for_log(&sandbox, 3).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(log(&sandbox), lines, "nothing more");
    assert_eq!(
        lines,
        [
            "profile read []".to_owned(),
            format!("first read [] in {}", work.display()),
            "second".to_owned(),
        ]
    );
    // The Recipe and Tab are in the Session's metadata; the commands are
    // not.
    let listed = bridge.list_sessions().await.unwrap();
    assert_eq!(
        listed[0].recipe,
        Some(RecipeLink {
            recipe: "api".to_owned(),
            tab: "dev".to_owned()
        })
    );
    assert_eq!(listed[0].session_id, created.session_id);
    let record = sandbox.record(&created.session_id).unwrap();
    assert_eq!(record["recipe"]["name"], "api");
    assert_eq!(record["recipe"]["tab"], "dev");
    let metadata = fs::read_to_string(
        sandbox
            .session_dir(&created.session_id)
            .unwrap()
            .join("session.json"),
    )
    .unwrap();
    assert!(!metadata.contains("echo second"), "{metadata}");
    // Typed like anything else, they are in the shell's history.
    let history = fs::read_to_string(sandbox.home.join(".bash_history")).unwrap();
    assert!(history.contains("echo second >> ~/log"), "{history}");
}

#[tokio::test]
async fn zsh_gets_each_command_at_a_prompt_after_the_one_before_returned() {
    let Some(zsh) = zsh() else { return };
    let sandbox = Sandbox::new();
    sandbox.set_shell(&zsh);
    // As for bash; and a key macro, which only acts on typed keys: zle
    // asks for bracketed pastes, which the commands arrive in.
    write(
        &sandbox.home.join(".zshrc"),
        "PS1='$ '\nread -t 1 line\necho \"zshrc read [$line]\" >> ~/log\n\
         reader() { read -t 0.3 got && echo \"precmd read [$got]\" >> ~/log }\n\
         precmd_functions+=(reader)\n\
         bindkey -s qq BROKEN\n",
    );
    let bridge = start(&sandbox).await;
    create(
        &bridge,
        &sandbox,
        &recipe_tab(
            Some("/tmp"),
            &[
                "read -t 1 x; echo \"first read [$x] in $PWD\" >> ~/log",
                "echo second qq >> ~/log",
            ],
        ),
    )
    .await;
    assert_eq!(
        wait_for_log(&sandbox, 3).await,
        ["zshrc read []", "first read [] in /tmp", "second qq"]
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(log(&sandbox).len(), 3, "{:?}", log(&sandbox));
}

#[tokio::test]
async fn a_failing_command_stops_the_rest_and_raises_an_alert() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(
            None,
            &[
                "sleep 1; echo one >> ~/log",
                "(exit 3)",
                "echo never >> ~/log",
            ],
        ),
    )
    .await;
    // Attached while the first command runs.
    let mut session = attach(&bridge, &created.session_id).await;
    let alert = wait_for_alert(&mut session).await;
    assert_eq!(
        alert.command_failed,
        Some(CommandFailed {
            command: "(exit 3)".to_owned(),
            exit_status: 3,
        })
    );
    assert!(alert.body.contains("(exit 3)"), "{alert:?}");
    assert!(alert.body.contains("status 3"), "{alert:?}");
    // The rest were not typed.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(log(&sandbox), ["one"]);
    assert!(
        !screen(&session).contains("echo never"),
        "{}",
        screen(&session)
    );
    // Something was attached, so nothing is remembered.
    assert!(bridge.list_sessions().await.unwrap()[0].alerts.is_empty());
}

#[tokio::test]
async fn a_run_completes_while_nothing_is_attached_and_its_alert_waits_for_an_attach() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(
            None,
            &[
                "echo one >> ~/log",
                "echo ran-$((6*7)) >> ~/log",
                "grep -q missing ~/log",
            ],
        ),
    )
    .await;
    let id = created.session_id;
    let mut listed = Vec::new();
    until("the failure to be remembered", || {
        listed = sandbox.list();
        listed[0]["alerts"]
            .as_array()
            .is_some_and(|alerts| !alerts.is_empty())
    })
    .await;
    assert_eq!(log(&sandbox), ["one", "ran-42"]);
    let remembered = &bridge.list_sessions().await.unwrap()[0].alerts;
    assert_eq!(remembered.len(), 1);
    assert_eq!(
        remembered[0].command_failed,
        Some(CommandFailed {
            command: "grep -q missing ~/log".to_owned(),
            exit_status: 1,
        })
    );

    // The next attach gets it, after the screen the run left.
    let mut session = attach(&bridge, &id).await;
    assert!(
        screen(&session).contains("echo ran-$((6*7))"),
        "{}",
        screen(&session)
    );
    let alert = wait_for_alert(&mut session).await;
    assert_eq!(&alert, &remembered[0]);
    // Only once.
    assert!(bridge.list_sessions().await.unwrap()[0].alerts.is_empty());
    session.detach(TIMEOUT).await.unwrap();
    let mut again = attach(&bridge, &id).await;
    assert!(
        alerts_within(&mut again, Duration::from_millis(500))
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_long_running_last_command_keeps_running() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(None, &["echo started >> ~/log", "sleep 600"]),
    )
    .await;
    let id = created.session_id;
    wait_for_log(&sandbox, 1).await;
    until("sleep to run", || {
        !programs_named(&sandbox, &id, "sleep").is_empty()
    })
    .await;
    let mut session = attach(&bridge, &id).await;
    assert!(
        alerts_within(&mut session, Duration::from_secs(1))
            .await
            .is_empty()
    );
    assert_eq!(programs_named(&sandbox, &id, "sleep").len(), 1);
    assert!(
        screen(&session).contains("$ sleep 600"),
        "{}",
        screen(&session)
    );
}

#[tokio::test]
async fn the_run_stops_when_the_session_ends() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(
            None,
            &["echo started >> ~/log", "sleep 2", "echo late >> ~/log"],
        ),
    )
    .await;
    let id = created.session_id;
    wait_for_log(&sandbox, 1).await;
    until("sleep to run", || {
        !programs_named(&sandbox, &id, "sleep").is_empty()
    })
    .await;
    let worker = sandbox.worker_pid(&id).unwrap();
    let mut session = attach(&bridge, &id).await;

    bridge.terminate_session(&id).await.expect("terminate");
    until("the worker to exit", || !common::is_running(worker)).await;
    let mut events = Vec::new();
    while let Some(event) = session.next_event().await {
        events.push(event);
    }
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, SessionEvent::Alert(_))),
        "an End is no failed command: {events:?}"
    );
    // Past when the last command would have been typed.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(log(&sandbox), ["started"], "nothing more was typed");
    assert!(bridge.list_sessions().await.unwrap().is_empty());
    assert!(
        sandbox.session_dir(&id).is_none(),
        "nothing more was logged"
    );
}

#[tokio::test]
async fn a_command_that_exits_the_shell_ends_the_run_with_the_session() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(
            None,
            &["echo started >> ~/log", "exit", "echo late >> ~/log"],
        ),
    )
    .await;
    let id = created.session_id;
    wait_for_log(&sandbox, 1).await;
    until("the Session to end", || sandbox.session_dir(&id).is_none()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(log(&sandbox), ["started"], "nothing more was typed");
    assert!(bridge.list_sessions().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_shell_without_integration_gets_its_commands_listed_not_typed() {
    let sandbox = Sandbox::new();
    sandbox.set_shell(Path::new("/bin/sh"));
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(None, &["echo typed >> ~/log", "echo again >> ~/log"]),
    )
    .await;
    let mut session = attach(&bridge, &created.session_id).await;
    wait_for_text(
        &mut session,
        "neno: neno can only type commands into bash or zsh, not sh, so it didn't type these:",
    )
    .await;
    wait_for_text(&mut session, "neno:   echo typed >> ~/log").await;
    wait_for_text(&mut session, "neno:   echo again >> ~/log").await;
    // The shell runs, and nothing was typed into it.
    session.input(b"echo shell-$((6*7))\n".to_vec()).unwrap();
    wait_for_text(&mut session, "shell-42").await;
    assert!(log(&sandbox).is_empty());
}

#[tokio::test]
async fn a_shell_that_never_reports_a_prompt_gets_its_commands_listed_after_the_timeout() {
    let sandbox = Sandbox::new();
    sandbox.set_prompt_timeout(1500);
    // The login file replaces the shell, and neno's prompt hook with it.
    write(
        &sandbox.home.join(".bash_profile"),
        "PS1='$ '\nexec /bin/bash --norc\n",
    );
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(None, &["echo typed >> ~/log"]),
    )
    .await;
    let mut session = attach(&bridge, &created.session_id).await;
    wait_for_text(
        &mut session,
        "The shell didn't report a prompt within 1.5 seconds, so neno didn't type these commands:",
    )
    .await;
    wait_for_text(&mut session, "neno:   echo typed >> ~/log").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(log(&sandbox).is_empty());
}

#[tokio::test]
async fn a_missing_starting_directory_starts_the_shell_at_home_and_types_nothing() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(Some("~/gone"), &["echo typed >> ~/log"]),
    )
    .await;
    let id = created.session_id;
    let mut session = attach(&bridge, &id).await;
    let gone = sandbox.home.join("gone");
    // The line wraps at 100 columns.
    wait_for_text(
        &mut session,
        &format!(
            "neno: Warning: {} doesn't exist, so the shell started in your home",
            gone.display()
        ),
    )
    .await;
    wait_for_text(
        &mut session,
        "neno: These commands were meant for it, so neno didn't type them:",
    )
    .await;
    wait_for_text(&mut session, "neno:   echo typed >> ~/log").await;
    session.input(b"echo \"in $PWD\"\n".to_vec()).unwrap();
    wait_for_text(&mut session, &format!("in {}", sandbox.home.display())).await;
    assert!(log(&sandbox).is_empty());
}

#[tokio::test]
async fn recovery_never_types_the_commands_again() {
    let sandbox = Sandbox::booted();
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(None, &["echo ran >> ~/log", "sleep 600"]),
    )
    .await;
    let id = created.session_id;
    wait_for_log(&sandbox, 1).await;
    until("sleep to run", || {
        !programs_named(&sandbox, &id, "sleep").is_empty()
    })
    .await;
    bridge.close().await;

    sandbox.reboot();
    let bridge = start(&sandbox).await;
    let mut session = attach(&bridge, &id).await;
    wait_for_text(&mut session, "Nothing was run again.").await;
    // The new shell is at its prompt, and stays there.
    let (prompts, _) = sandbox.next_prompt(&id, 0).0;
    assert!(prompts >= 1);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(log(&sandbox), ["ran"]);
    assert!(programs_named(&sandbox, &id, "sleep").is_empty());
    assert!(
        alerts_within(&mut session, Duration::from_millis(200))
            .await
            .is_empty()
    );
    // The Recipe link stays, so the Recipe still finds its Session.
    assert_eq!(
        bridge.list_sessions().await.unwrap()[0].recipe,
        Some(RecipeLink {
            recipe: "api".to_owned(),
            tab: "dev".to_owned()
        })
    );
}

#[tokio::test]
async fn commands_that_could_land_anywhere_but_a_prompt_are_refused() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let refused = |new: NewSession| {
        let bridge = &bridge;
        async move {
            match bridge.create_session(&new).await {
                Err(error @ BridgeError::Refused(_)) => error.code(),
                other => panic!("expected a refusal, got {other:?}"),
            }
        }
    };
    for commands in [&["echo a", "echo b\necho c"][..], &["printf x\t"], &["  "]] {
        assert_eq!(
            refused(recipe_tab(None, commands)).await,
            Some(ErrorCode::InvalidArgument),
            "{commands:?}"
        );
    }
    let mut new = recipe_tab(None, &["ls"]);
    new.recipe = Some(RecipeLink {
        recipe: "my api".to_owned(),
        tab: "dev".to_owned(),
    });
    assert_eq!(refused(new).await, Some(ErrorCode::InvalidArgument));
    assert!(bridge.list_sessions().await.unwrap().is_empty());
}

#[test]
fn session_create_takes_a_directory_commands_and_a_recipe_too() {
    let sandbox = Sandbox::new();
    fs::create_dir_all(sandbox.home.join("src")).unwrap();
    let id = sandbox.create_session_with(|command| {
        command.args([
            "--directory",
            "src",
            "--command",
            "echo \"from $PWD\" >> ~/log",
            "--recipe",
            "api",
            "--tab",
            "dev",
        ]);
    });
    common::wait_for("the command to run", || {
        (!log(&sandbox).is_empty()).then_some(())
    });
    assert_eq!(
        log(&sandbox),
        [format!("from {}", sandbox.home.join("src").display())]
    );
    let listed = sandbox.listed(&id).unwrap();
    assert_eq!(listed["recipe"]["name"], "api");
    assert_eq!(listed["recipe"]["tab"], "dev");
    // Both names or neither.
    let output = sandbox
        .server()
        .args(["session", "create", "--recipe", "api"])
        .output()
        .unwrap();
    assert!(!output.status.success());
}

/// Asks an attached Session to run `commands` again and waits for the
/// worker's answer: `Ok` once it took them, else the code it refused with.
async fn run_again(session: &mut AttachedSession, commands: &[&str]) -> Result<(), ErrorCode> {
    session
        .run_commands(commands.iter().map(|c| c.to_string()).collect())
        .expect("send the request");
    let mut seen = Vec::new();
    let answer = tokio::time::timeout(TIMEOUT, async {
        while let Some(event) = session.next_event().await {
            match event {
                SessionEvent::CommandsRunning => return Some(Ok(())),
                SessionEvent::Refused(error) => return Some(Err(error.code())),
                other => seen.push(other),
            }
        }
        None
    })
    .await;
    match answer {
        Ok(Some(answer)) => answer,
        _ => panic!("no answer to the request; events {seen:?}"),
    }
}

#[tokio::test]
async fn after_a_reboot_recovery_types_nothing_and_running_again_types_the_commands() {
    let sandbox = Sandbox::booted();
    // A prompt command that reads the terminal, as in the first run: a
    // command typed before the line editor reads would land here.
    write(
        &sandbox.home.join(".bash_profile"),
        "PS1='$ '\n\
         PROMPT_COMMAND='read -t 0.3 got && echo \"prompt command read [$got]\" >> ~/log'\n",
    );
    let commands = [
        "read -t 1 x; echo \"ran [$x] in $PWD\" >> ~/log",
        "echo second >> ~/log",
        "sleep 600",
    ];
    let work = sandbox.home.join("work");
    fs::create_dir_all(&work).unwrap();
    let bridge = start(&sandbox).await;
    let created = create(&bridge, &sandbox, &recipe_tab(Some("~/work"), &commands)).await;
    let id = created.session_id;
    let first_run = [format!("ran [] in {}", work.display()), "second".to_owned()];
    assert_eq!(wait_for_log(&sandbox, 2).await, first_run);
    until("sleep to run", || {
        !programs_named(&sandbox, &id, "sleep").is_empty()
    })
    .await;
    bridge.close().await;

    sandbox.reboot();
    let bridge = start(&sandbox).await;
    let mut session = attach(&bridge, &id).await;
    // The attach says which Recipe Tab created the Session, also after
    // Recovery: what the GUI runs again.
    assert_eq!(
        session.recipe(),
        Some(&RecipeLink {
            recipe: "api".to_owned(),
            tab: "dev".to_owned(),
        })
    );
    wait_for_text(&mut session, "Nothing was run again.").await;
    // Recovery types nothing: the new shell sits at its prompt.
    let (prompts, _) = sandbox.next_prompt(&id, 0).0;
    assert!(prompts >= 1);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(log(&sandbox), first_run);
    assert!(programs_named(&sandbox, &id, "sleep").is_empty());

    // Running again types them, under the same rules, in the directory the
    // Recovered shell is in.
    assert_eq!(run_again(&mut session, &commands).await, Ok(()));
    let lines = wait_for_log(&sandbox, 4).await;
    assert_eq!(lines[2..], first_run);
    until("sleep to run again", || {
        programs_named(&sandbox, &id, "sleep").len() == 1
    })
    .await;
    // The last command still runs: that run is in progress.
    assert_eq!(
        run_again(&mut session, &commands).await,
        Err(ErrorCode::RunInProgress)
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(log(&sandbox).len(), 4, "{:?}", log(&sandbox));
    // The Recipe link survived Recovery, and the commands are still not on
    // disk.
    let record = sandbox.record(&id).unwrap();
    assert_eq!(record["recipe"]["name"], "api");
    assert_eq!(record["recipe"]["tab"], "dev");
    let metadata =
        fs::read_to_string(sandbox.session_dir(&id).unwrap().join("session.json")).unwrap();
    assert!(!metadata.contains("echo second"), "{metadata}");
}

#[tokio::test]
async fn running_again_waits_for_the_next_prompt_while_a_program_runs() {
    let sandbox = Sandbox::new();
    write(&sandbox.home.join(".bash_profile"), "PS1='$ '\n");
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(None, &["echo first >> ~/log"]),
    )
    .await;
    let id = created.session_id;
    wait_for_log(&sandbox, 1).await;
    let mut session = attach(&bridge, &id).await;
    // The user runs a program that reads the terminal for two seconds, out
    // of canonical mode as a line editor would be: a command typed now
    // would land in it.
    session
        .input(
            b"x=$(stty raw -echo; timeout --foreground 2 head -c 5; stty sane); echo \"read [$x]\" >> ~/log\r"
                .to_vec(),
        )
        .unwrap();
    until("the program to run", || {
        !programs_named(&sandbox, &id, "head").is_empty()
    })
    .await;
    assert_eq!(
        run_again(&mut session, &["echo again >> ~/log"]).await,
        Ok(())
    );
    assert_eq!(
        wait_for_log(&sandbox, 3).await,
        ["first", "read []", "again"]
    );
}

#[tokio::test]
async fn running_again_needs_control_and_a_recipe_session() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox).await;
    let created = create(
        &bridge,
        &sandbox,
        &recipe_tab(None, &["echo first >> ~/log"]),
    )
    .await;
    let id = created.session_id;
    wait_for_log(&sandbox, 1).await;
    let mut desk = attach(&bridge, &id).await;
    // Another computer attaches, and takes Control.
    let laptop_bridge = Bridge::start(
        launcher(&sandbox),
        BridgeOptions {
            client: ClientIdentity::new("laptop"),
            request_timeout: TIMEOUT,
            ..BridgeOptions::default()
        },
    )
    .await
    .unwrap();
    let mut laptop = attach(&laptop_bridge, &id).await;
    assert_eq!(
        run_again(&mut desk, &["echo desk >> ~/log"]).await,
        Err(ErrorCode::NotInControl)
    );
    // Commands are checked as when a Session is created.
    assert_eq!(
        run_again(&mut laptop, &["echo a\necho b"]).await,
        Err(ErrorCode::InvalidArgument)
    );
    assert_eq!(
        run_again(&mut laptop, &[]).await,
        Err(ErrorCode::InvalidArgument)
    );
    assert_eq!(
        run_again(&mut laptop, &["echo laptop >> ~/log"]).await,
        Ok(())
    );
    assert_eq!(wait_for_log(&sandbox, 2).await, ["first", "laptop"]);

    // A Session no Recipe created has no commands to run again.
    let plain = create(&bridge, &sandbox, &NewSession::default()).await;
    let mut plain = attach(&bridge, &plain.session_id).await;
    assert_eq!(plain.recipe(), None);
    assert_eq!(
        run_again(&mut plain, &["echo plain >> ~/log"]).await,
        Err(ErrorCode::NoRecipe)
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(log(&sandbox), ["first", "laptop"]);
}
