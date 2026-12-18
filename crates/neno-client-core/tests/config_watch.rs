//! Noticing that the config file was saved, however the editor saves it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use neno_client_core::config::ConfigWatcher;

/// How long a save may take to be noticed in these tests.
const NOTICED: Duration = Duration::from_secs(5);
/// How long to wait for something that shouldn't happen.
const QUIET: Duration = Duration::from_millis(400);

fn watch(path: &Path) -> (ConfigWatcher, Receiver<()>) {
    let (sender, receiver) = mpsc::channel();
    let watcher = ConfigWatcher::start(path, move || {
        let _ = sender.send(());
    })
    .expect("watching");
    (watcher, receiver)
}

/// Waits for a change, then for the burst of notifications to end.
fn assert_noticed(changes: &Receiver<()>, what: &str) {
    changes
        .recv_timeout(NOTICED)
        .unwrap_or_else(|_| panic!("{what} wasn't noticed"));
    while changes.recv_timeout(QUIET).is_ok() {}
}

fn config_in(dir: &Path) -> PathBuf {
    dir.join("neno/config.toml")
}

#[test]
fn saving_in_place_and_by_rename_are_noticed() {
    let dir = tempfile::tempdir().unwrap();
    let path = config_in(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "[hosts.a]\n").unwrap();
    let (_watcher, changes) = watch(&path);

    std::fs::write(&path, "[hosts.b]\n").unwrap();
    assert_noticed(&changes, "writing the file");

    // Like vim and most editors: a new file renamed over the old one.
    let temporary = path.with_file_name(".config.toml.swp");
    std::fs::write(&temporary, "[hosts.c]\n").unwrap();
    std::fs::rename(&temporary, &path).unwrap();
    assert_noticed(&changes, "renaming a new file over it");

    std::fs::remove_file(&path).unwrap();
    assert_noticed(&changes, "deleting it");

    std::fs::write(&path, "[hosts.d]\n").unwrap();
    assert_noticed(&changes, "creating it again");
}

#[test]
fn other_files_next_to_it_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let path = config_in(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let (_watcher, changes) = watch(&path);

    std::fs::write(path.with_file_name("known_hosts"), "x\n").unwrap();

    assert!(changes.recv_timeout(QUIET).is_err());
}

#[test]
fn the_config_folder_is_created_if_it_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let path = config_in(dir.path());
    let (_watcher, changes) = watch(&path);
    assert!(path.parent().unwrap().is_dir());

    std::fs::write(&path, "[hosts.a]\n").unwrap();
    assert_noticed(&changes, "creating the file");
}

#[test]
fn a_symlinked_config_file_is_followed() {
    let dir = tempfile::tempdir().unwrap();
    let dotfiles = dir.path().join("dotfiles");
    std::fs::create_dir_all(&dotfiles).unwrap();
    std::fs::write(dotfiles.join("neno.toml"), "[hosts.a]\n").unwrap();
    let path = config_in(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(dotfiles.join("neno.toml"), &path).unwrap();
    let (_watcher, changes) = watch(&path);

    std::fs::write(dotfiles.join("neno.toml"), "[hosts.b]\n").unwrap();
    assert_noticed(&changes, "editing the link's target");

    // The link now points elsewhere, and that file is watched instead.
    std::fs::write(dotfiles.join("other.toml"), "[hosts.c]\n").unwrap();
    std::fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(dotfiles.join("other.toml"), &path).unwrap();
    assert_noticed(&changes, "pointing the link elsewhere");
    std::fs::write(dotfiles.join("other.toml"), "[hosts.d]\n").unwrap();
    assert_noticed(&changes, "editing the new target");
}

#[test]
fn nothing_is_noticed_after_the_watcher_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = config_in(dir.path());
    let (watcher, changes) = watch(&path);

    drop(watcher);
    std::fs::write(&path, "[hosts.a]\n").unwrap();

    // The callback went away with the watcher's thread.
    assert_eq!(
        changes.recv_timeout(QUIET),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}

#[test]
fn a_config_folder_deleted_and_made_again_is_watched_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = config_in(dir.path());
    let (_watcher, changes) = watch(&path);

    std::fs::remove_dir(path.parent().unwrap()).unwrap();
    assert_noticed(&changes, "deleting the folder");
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "[hosts.a]\n").unwrap();
    assert_noticed(&changes, "the folder and file coming back");
    std::fs::write(&path, "[hosts.b]\n").unwrap();
    assert_noticed(&changes, "writing the file in the new folder");
}

#[test]
fn saving_a_theme_file_is_noticed() {
    let dir = tempfile::tempdir().unwrap();
    let path = config_in(dir.path());
    let themes = path.with_file_name("themes");
    std::fs::create_dir_all(&themes).unwrap();
    let (_watcher, changes) = watch(&path);

    std::fs::write(themes.join("Prod Red.toml"), "background = \"#300000\"\n").unwrap();
    assert_noticed(&changes, "writing a TOML Theme");

    let temporary = themes.join(".Night Owl.swp");
    std::fs::write(&temporary, "background = 011627\n").unwrap();
    std::fs::rename(&temporary, themes.join("Night Owl")).unwrap();
    assert_noticed(&changes, "renaming a Ghostty theme file into place");

    std::fs::remove_file(themes.join("Prod Red.toml")).unwrap();
    assert_noticed(&changes, "deleting a Theme file");
}

#[test]
fn a_themes_folder_made_later_is_watched() {
    let dir = tempfile::tempdir().unwrap();
    let path = config_in(dir.path());
    let themes = path.with_file_name("themes");
    let (_watcher, changes) = watch(&path);

    std::fs::create_dir(&themes).unwrap();
    assert_noticed(&changes, "making the themes folder");
    std::fs::write(themes.join("Prod Red.toml"), "background = \"#300000\"\n").unwrap();
    assert_noticed(&changes, "writing a Theme in the new folder");

    std::fs::remove_dir_all(&themes).unwrap();
    assert_noticed(&changes, "deleting the themes folder");
    std::fs::create_dir(&themes).unwrap();
    std::fs::write(themes.join("Dracula"), "background = 300000\n").unwrap();
    assert_noticed(&changes, "a Theme in the folder made again");
}
