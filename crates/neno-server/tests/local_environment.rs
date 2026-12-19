//! A Local Host Session's environment (ADR 0019): a bridge the Local Host's
//! Client started (with `NENO_LOCAL_HOST`) gives a new Session's shell the
//! Client's environment, and a Recovered or Moved one the environment of
//! the Client that Recovers or Moves it. The worker's own variables win,
//! nothing of it is stored, and any other bridge ignores it.

mod common;

use std::ffi::OsString;
use std::path::Path;

use common::{Sandbox, TIMEOUT, wait_for};
use neno_client_core::bridge::{
    AttachOptions, Bridge, BridgeOptions, ClientIdentity, Launcher, NewSession,
};
use neno_proto::ErrorCode;
use neno_proto::environment::{EnvVar, LOCAL_HOST_MARKER};

/// A value that must never reach the disk.
const SECRET: &str = "desktop-value-7f3a";

fn var(name: &str, value: &str) -> EnvVar {
    EnvVar {
        name: name.as_bytes().to_vec(),
        value: value.as_bytes().to_vec(),
    }
}

/// A bridge started with the sandbox's environment as it is now, sending
/// `environment` for its Sessions; the Local Host's if `local`.
async fn connect(sandbox: &Sandbox, local: bool, environment: Vec<EnvVar>) -> Bridge {
    let mut env: Vec<(OsString, OsString)> = sandbox
        .env()
        .into_iter()
        .map(|(name, value)| (name.into(), value))
        .collect();
    if local {
        env.push((LOCAL_HOST_MARKER.into(), "1".into()));
    }
    let launcher = Launcher::Local {
        program: common::server_bin().into(),
        env,
    };
    let options = BridgeOptions {
        client: ClientIdentity::new("desk"),
        request_timeout: TIMEOUT,
        environment,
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

/// The environment the Session's shell started with.
fn shell_env(sandbox: &Sandbox, session: &str) -> Vec<(String, String)> {
    let pid = wait_for("the Session's shell", || sandbox.shell_pid_of(session));
    common::proc_list(pid, "environ")
        .into_iter()
        .filter_map(|entry| {
            entry
                .split_once('=')
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
        })
        .collect()
}

fn value<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter()
        .rev()
        .find(|(n, _)| n == name)
        .map(|(_, value)| value.as_str())
}

/// Every file under `dir` that holds `needle`.
fn files_holding(dir: &Path, needle: &str) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            found.extend(files_holding(&path, needle));
        } else if kind.is_file()
            && std::fs::read(&path)
                .is_ok_and(|bytes| bytes.windows(needle.len()).any(|w| w == needle.as_bytes()))
        {
            found.push(path.display().to_string());
        }
    }
    found
}

#[tokio::test]
async fn a_local_session_starts_from_the_clients_environment_under_nenos_own_variables() {
    let sandbox = Sandbox::booted();
    let bridge = connect(
        &sandbox,
        true,
        vec![
            var("DESKTOP_VAR", SECRET),
            var("PATH", "/client/bin:/usr/bin:/bin"),
            var("LANG", "de_DE.UTF-8"),
            var("TERM", "dumb"),
            var("COLORTERM", "no"),
            var("NENO_SESSION_ID", "not-this-one"),
            var("NENO_LEAKED", "1"),
            var("HOME", "/elsewhere"),
            var("SHELL", "/bin/false"),
            var("ENV", "/client/env.sh"),
        ],
    )
    .await;
    let id = create(&bridge, &sandbox).await;
    let env = shell_env(&sandbox, &id);

    // The Client's variables, its PATH and locale included.
    assert_eq!(value(&env, "DESKTOP_VAR"), Some(SECRET), "{env:#?}");
    assert_eq!(value(&env, "PATH"), Some("/client/bin:/usr/bin:/bin"));
    assert_eq!(value(&env, "LANG"), Some("de_DE.UTF-8"));
    // What the worker sets wins: the terminal, neno's variables, who the
    // user is and the shell integration's.
    assert_eq!(value(&env, "TERM"), Some("xterm-256color"));
    assert_eq!(value(&env, "COLORTERM"), Some("truecolor"));
    assert_eq!(value(&env, "NENO_SESSION_ID"), Some(id.as_str()));
    assert_eq!(value(&env, "NENO_LEAKED"), None);
    assert_eq!(value(&env, "HOME"), sandbox.home.to_str());
    assert_eq!(value(&env, "SHELL"), Some("/bin/bash"));
    assert!(
        value(&env, "ENV").is_some_and(|env| env.starts_with(sandbox.state_home.to_str().unwrap())),
        "bash's integration keeps its ENV: {env:#?}"
    );
    assert_eq!(
        env.iter().filter(|(name, _)| name == "PATH").count(),
        1,
        "{env:#?}"
    );

    // Nothing of it is stored.
    let stored = files_holding(&sandbox.root, SECRET);
    assert!(stored.is_empty(), "the environment was stored: {stored:?}");
    bridge.close().await;
}

#[tokio::test]
async fn a_bridge_that_is_not_the_local_hosts_ignores_a_clients_environment() {
    let sandbox = Sandbox::booted();
    let bridge = connect(
        &sandbox,
        false,
        vec![var("DESKTOP_VAR", SECRET), var("PATH", "/client/bin")],
    )
    .await;
    let id = create(&bridge, &sandbox).await;
    let env = shell_env(&sandbox, &id);

    assert_eq!(value(&env, "DESKTOP_VAR"), None, "{env:#?}");
    assert_ne!(value(&env, "PATH"), Some("/client/bin"));
    bridge.close().await;
}

#[tokio::test]
async fn an_environment_a_shell_could_not_be_given_is_refused() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox, true, vec![var("A=B", "x")]).await;
    let refused = bridge
        .create_session(&NewSession::default())
        .await
        .expect_err("refused");
    assert_eq!(
        refused.code(),
        Some(ErrorCode::InvalidArgument),
        "{refused}"
    );
    bridge.close().await;
}

#[tokio::test]
async fn a_session_recovered_after_a_reboot_gets_the_recovering_clients_environment() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox, true, vec![var("DISPLAY", ":old")]).await;
    let id = create(&bridge, &sandbox).await;
    assert_eq!(value(&shell_env(&sandbox, &id), "DISPLAY"), Some(":old"));
    bridge.close().await;

    sandbox.reboot();
    let bridge = connect(&sandbox, true, vec![var("DISPLAY", ":new")]).await;
    let _recovered = bridge.attach(&id, sized()).await.expect("Recovered");
    let env = shell_env(&sandbox, &id);
    assert_eq!(value(&env, "DISPLAY"), Some(":new"), "{env:#?}");
    bridge.close().await;
}

#[tokio::test]
async fn a_session_moved_here_gets_the_moving_clients_environment() {
    let sandbox = Sandbox::booted();
    let bridge = connect(&sandbox, true, vec![var("DISPLAY", ":old")]).await;
    let id = create(&bridge, &sandbox).await;
    let old_shell = wait_for("the Session's shell", || sandbox.shell_pid_of(&id));
    // As if an older Release had started it.
    let path = sandbox.session_dir(&id).unwrap().join("session.json");
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    record["release_id"] = "0.0.0-0.older".into();
    std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    bridge.close().await;

    let bridge = connect(&sandbox, true, vec![var("DISPLAY", ":moved")]).await;
    bridge.move_session(&id).await.expect("Moved");
    assert_ne!(sandbox.shell_pid_of(&id), Some(old_shell));
    let env = shell_env(&sandbox, &id);
    assert_eq!(value(&env, "DISPLAY"), Some(":moved"), "{env:#?}");
    bridge.close().await;
}

#[tokio::test]
async fn zsh_reads_the_users_files_from_the_clients_zdotdir() {
    let Some(zsh) = ["/bin/zsh", "/usr/bin/zsh"]
        .into_iter()
        .map(Path::new)
        .find(|path| path.exists())
    else {
        eprintln!("skipped: no zsh on this machine");
        return;
    };
    let sandbox = Sandbox::booted();
    sandbox.set_shell(zsh);
    let zdotdir = sandbox.home.join(".config/zsh");
    std::fs::create_dir_all(&zdotdir).unwrap();
    std::fs::write(zdotdir.join(".zshenv"), "ZSHENV_READ=yes\n").unwrap();
    std::fs::write(
        zdotdir.join(".zshrc"),
        "print -r -- \"$ZDOTDIR|${NENO_ZDOTDIR-unset}|$ZSHENV_READ\" > ~/zdot.out\n",
    )
    .unwrap();
    let bridge = connect(
        &sandbox,
        true,
        vec![var("ZDOTDIR", zdotdir.to_str().unwrap())],
    )
    .await;
    let _id = create(&bridge, &sandbox).await;

    let out = wait_for("the user's .zshrc to run", || {
        std::fs::read_to_string(sandbox.home.join("zdot.out"))
            .ok()
            .filter(|out| out.ends_with('\n'))
    });
    assert_eq!(out.trim_end(), format!("{}|unset|yes", zdotdir.display()));
    bridge.close().await;
}

#[tokio::test]
async fn bash_keeps_the_clients_path_and_env_through_the_system_profile() {
    let sandbox = Sandbox::booted();
    // What the shell has once the system profile ran and the user's own
    // file added to PATH.
    std::fs::write(
        sandbox.home.join(".bash_profile"),
        "PATH=$PATH:/user/added\n\
         printf '%s|%s|%s|%s\\n' \"$PATH\" \"${ENV-unset}\" \"${NENO_PATH-unset}\" \
         \"${NENO_ENV-unset}\" > ~/login.out\nPS1='$ '\n",
    )
    .unwrap();
    let bridge = connect(
        &sandbox,
        true,
        vec![
            var("PATH", "/client/bin:/usr/bin:/bin"),
            var("ENV", "/client/env.sh"),
        ],
    )
    .await;
    let _id = create(&bridge, &sandbox).await;

    let out = wait_for("the user's .bash_profile to run", || {
        std::fs::read_to_string(sandbox.home.join("login.out"))
            .ok()
            .filter(|out| out.ends_with('\n'))
    });
    assert_eq!(
        out.trim_end(),
        "/client/bin:/usr/bin:/bin:/user/added|/client/env.sh|unset|unset"
    );
    bridge.close().await;
}

#[tokio::test]
async fn a_remote_sessions_bash_gets_its_path_from_the_login_files_as_before() {
    let sandbox = Sandbox::booted();
    std::fs::write(
        sandbox.home.join(".bash_profile"),
        "printf '%s|%s\\n' \"${NENO_PATH-unset}\" \"${ENV-unset}\" > ~/login.out\nPS1='$ '\n",
    )
    .unwrap();
    let bridge = connect(&sandbox, false, vec![var("PATH", "/client/bin")]).await;
    let _id = create(&bridge, &sandbox).await;

    let out = wait_for("the user's .bash_profile to run", || {
        std::fs::read_to_string(sandbox.home.join("login.out"))
            .ok()
            .filter(|out| out.ends_with('\n'))
    });
    assert_eq!(out.trim_end(), "unset|unset");
    bridge.close().await;
}
