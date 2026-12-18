//! The Workspace state file (ADR 0013): which Host windows were open and
//! which Sessions their Tabs showed, rewritten atomically.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use neno_client_core::workspace::{SavedConnection, SavedTab, Workspace, WorkspaceError};
use neno_commands::ItemKey;

fn state_file(dir: &Path) -> PathBuf {
    dir.join("neno/workspace.json")
}

fn workspace(hosts: &[(&str, &[&str])]) -> Workspace {
    Workspace {
        connections: hosts
            .iter()
            .map(|(host, sessions)| SavedConnection {
                host: (*host).into(),
                tabs: sessions
                    .iter()
                    .map(|session| SavedTab {
                        session: (*session).into(),
                    })
                    .collect(),
                active_tab: sessions.len().saturating_sub(1),
            })
            .collect(),
        ..Workspace::default()
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[test]
fn a_saved_workspace_loads_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = state_file(dir.path());
    let saved = workspace(&[
        ("dev", &["8f3a5c0d1e2b4a69", "0b1c2d3e4f5a6b7c"]),
        ("my server", &["aaaaaaaaaaaaaaaa"]),
    ]);

    saved.save(&path).unwrap();

    assert_eq!(Workspace::load(&path).unwrap(), saved);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
}

#[test]
fn without_a_state_file_the_workspace_is_empty() {
    let dir = tempfile::tempdir().unwrap();

    let loaded = Workspace::load(&state_file(dir.path())).unwrap();

    assert_eq!(loaded, Workspace::default());
    assert!(loaded.connections.is_empty());
}

#[test]
fn the_state_file_is_replaced_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = state_file(dir.path());
    let one = workspace(&[("dev", &["1111111111111111"])]);
    let two = workspace(&[
        ("web", &["2222222222222222", "3333333333333333"]),
        ("db", &[]),
    ]);
    one.save(&path).unwrap();

    let done = Arc::new(AtomicBool::new(false));
    let reader = {
        let (path, done, one, two) = (path.clone(), done.clone(), one.clone(), two.clone());
        std::thread::spawn(move || {
            let mut reads = 0;
            while !done.load(Ordering::Relaxed) {
                let loaded = Workspace::load(&path).expect("always a whole file");
                assert!(loaded == one || loaded == two, "{loaded:?}");
                reads += 1;
            }
            reads
        })
    };
    for round in 0..100 {
        if round % 2 == 0 { &two } else { &one }
            .save(&path)
            .unwrap();
    }
    done.store(true, Ordering::Relaxed);
    assert!(reader.join().unwrap() > 0);

    let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["workspace.json"], "no temporary files are left");
}

#[test]
fn a_damaged_state_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = state_file(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{\"format\": 1, \"connections\": [{\"host\": ").unwrap();

    assert!(matches!(
        Workspace::load(&path),
        Err(WorkspaceError::Invalid { .. })
    ));
}

#[test]
fn fields_from_newer_versions_are_ignored_but_a_newer_format_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = state_file(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();

    std::fs::write(
        &path,
        r#"{"format": 1, "later": true, "connections": [{"host": "dev", "size": [80, 24],
            "tabs": [{"session": "abc", "pinned": true}], "active_tab": 0}]}"#,
    )
    .unwrap();
    assert_eq!(
        Workspace::load(&path).unwrap(),
        workspace(&[("dev", &["abc"])])
    );

    std::fs::write(&path, r#"{"format": 2, "connections": []}"#).unwrap();
    let error = Workspace::load(&path).unwrap_err();
    assert!(
        matches!(error, WorkspaceError::Newer { format: 2, .. }),
        "{error:?}"
    );
}

/// Prints `Workspace::default_path()`; run by the next test with its own
/// environment.
#[test]
#[ignore = "run by default_path_is_in_the_xdg_state_home"]
fn print_default_path() {
    println!("PATH={}", Workspace::default_path().unwrap().display());
}

#[test]
fn default_path_is_in_the_xdg_state_home() {
    let default_path = |variables: &[(&str, &str)]| {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "print_default_path", "--ignored", "--nocapture"])
            .env_clear()
            .envs(variables.iter().copied())
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        stdout
            .lines()
            .find_map(|line| line.strip_prefix("PATH="))
            .unwrap_or_else(|| panic!("no path in {stdout}"))
            .to_owned()
    };

    assert_eq!(
        default_path(&[("HOME", "/home/u"), ("XDG_STATE_HOME", "/xdg/state")]),
        "/xdg/state/neno/workspace.json"
    );
    assert_eq!(
        default_path(&[("HOME", "/home/u")]),
        "/home/u/.local/state/neno/workspace.json"
    );
}

#[test]
fn the_palettes_recent_items_are_kept_in_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let path = state_file(dir.path());
    let mut saved = workspace(&[("web", &["s1"])]);
    saved.recent.record(ItemKey::command("tab.new"));
    saved.recent.record(ItemKey::command("session.rename"));
    saved.save(&path).unwrap();

    let loaded = Workspace::load(&path).unwrap();
    let recent: Vec<&str> = loaded.recent.iter().map(|key| key.id.as_str()).collect();
    assert_eq!(recent, ["session.rename", "tab.new"]);
    assert_eq!(loaded, saved);
}

#[test]
fn a_workspace_without_recent_items_loads_with_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = state_file(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{"format": 1, "connections": []}"#).unwrap();

    assert!(Workspace::load(&path).unwrap().recent.is_empty());
}

#[test]
fn recipe_approvals_are_kept_by_name_and_hash() {
    let dir = tempfile::tempdir().unwrap();
    let path = state_file(dir.path());
    let mut saved = workspace(&[("web", &["s1"])]);
    assert!(!saved.is_approved("work", "aaaa"));
    saved.approve("work", "aaaa");
    saved.approve("solo", "bbbb");
    assert!(saved.is_approved("work", "aaaa"));
    assert!(!saved.is_approved("work", "bbbb"), "another hash");
    assert!(!saved.is_approved("other", "aaaa"), "another Recipe");
    saved.save(&path).unwrap();

    let mut loaded = Workspace::load(&path).unwrap();
    assert_eq!(loaded, saved);
    assert!(loaded.is_approved("solo", "bbbb"));
    // A Recipe's latest approval replaces its earlier one.
    loaded.approve("work", "cccc");
    assert!(loaded.is_approved("work", "cccc"));
    assert!(!loaded.is_approved("work", "aaaa"));
    assert_eq!(loaded.recipe_approvals.len(), 2);

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"recipe_approvals\""), "{text}");
}

#[test]
fn a_workspace_file_too_large_to_be_ours_is_refused_unread() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.json");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    let error = neno_client_core::workspace::Workspace::load(&path).unwrap_err();
    assert!(error.to_string().contains("larger than"), "{error}");
}
