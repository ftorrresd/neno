//! Terminating a Session and finding the config file (MVP ticket 31), on a
//! headless window (Seam 2) against a Host on this computer: both are
//! commands, run here from the command palette.

mod common;

use common::keys::{ctrl_shift, press};
use common::window::Window;
use neno::app::AppConfig;
use neno_client_core::config::LiveConfig;
use neno_commands::{Registry, ids};
use neno_platform::Clipboard;
use neno_vt::Key;

fn enter() -> neno_vt::KeyEvent {
    press(Key::Enter, "", None)
}

fn escape() -> neno_vt::KeyEvent {
    press(Key::Escape, "\x1b", None)
}

/// Runs the command titled `title` from the palette.
fn run_from_palette(window: &mut Window, title: &str) {
    window.key(ctrl_shift('p'));
    window.type_text(title);
    let picker = window.connection().ui().picker().expect("the palette");
    let selected = picker.selected().expect("a highlighted row");
    assert_eq!(picker.items()[selected].title, title);
    window.key(enter());
}

/// The open dialog's title, body and detail.
fn dialog(window: &Window) -> Option<(String, String, Option<String>)> {
    let dialog = window.connection().ui().dialog()?;
    Some((
        dialog.title().to_owned(),
        dialog.body().to_owned(),
        dialog.detail().map(str::to_owned),
    ))
}

fn tab_count(window: &Window) -> usize {
    window.connection().ui().title_bar().tabs().len()
}

/// The IDs of the Host's Sessions.
fn sessions(window: &Window) -> Vec<String> {
    window
        .host
        .sessions()
        .iter()
        .map(|s| s["session_id"].as_str().unwrap().to_owned())
        .collect()
}

/// Opens a second Tab and waits for its prompt: the window then stays open
/// when one of its Sessions Ends.
fn two_tabs(window: &mut Window) {
    window.wait_for_prompt();
    window.key(ctrl_shift('t'));
    window.wait_until("a second Tab", |w| tab_count(w) == 2);
    window.wait_for_prompt();
    window.wait_until("both Sessions", |w| sessions(w).len() == 2);
}

#[test]
fn both_are_commands_without_a_default_key() {
    let registry = Registry::builtin();
    for (id, title) in [
        (ids::SESSION_TERMINATE, "Terminate session"),
        (ids::CONFIG_SHOW_PATH, "Show config file location"),
    ] {
        let command = registry.get(id).expect("a built-in command");
        assert_eq!(command.title(), title);
        assert!(command.default_keys().is_empty(), "{id} has a default key");
    }
}

#[test]
fn a_session_at_its_prompt_is_terminated_without_asking() {
    let mut window = Window::open(800, 500);
    two_tabs(&mut window);
    window.run("echo second-$((1+1))", "second-2");

    run_from_palette(&mut window, "Terminate session");
    assert_eq!(dialog(&window), None);
    // The second Tab's Session Ends, and its Tab goes with it.
    window.wait_until("the Tab to close", |w| tab_count(w) == 1);
    assert_eq!(sessions(&window).len(), 1);
    assert!(!window.shown().contains("second-2"), "{}", window.shown());
    window.run("echo first-$((1+2))", "first-3");
}

#[test]
fn a_running_program_asks_for_confirmation_first() {
    let mut window = Window::open(800, 500);
    two_tabs(&mut window);
    window.type_text("sleep 600\r");
    window.wait_until("sleep to run", |w| {
        w.host
            .sessions()
            .iter()
            .any(|s| s["prompt"]["at_prompt"] == false)
    });

    run_from_palette(&mut window, "Terminate session");
    window.wait_until("the confirmation", |w| dialog(w).is_some());
    let (title, body, _) = dialog(&window).unwrap();
    assert_eq!(title, "Terminate session?");
    assert!(body.contains("still running"), "{body}");

    // Cancelling leaves it running.
    window.key(escape());
    assert_eq!(dialog(&window), None);
    window.pump_for(std::time::Duration::from_millis(300));
    assert_eq!(tab_count(&window), 2);
    assert_eq!(sessions(&window).len(), 2);

    // Confirming ends it.
    run_from_palette(&mut window, "Terminate session");
    window.wait_until("the confirmation", |w| dialog(w).is_some());
    window.key(enter());
    assert_eq!(dialog(&window), None);
    window.wait_until("the Tab to close", |w| tab_count(w) == 1);
    assert_eq!(sessions(&window).len(), 1);
}

#[test]
fn terminating_the_last_tabs_session_closes_the_window() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();
    run_from_palette(&mut window, "Terminate session");
    window.wait_until("the window to close", |w| w.next == neno::app::Next::Close);
    assert!(sessions(&window).is_empty());
}

#[test]
fn the_config_files_location_is_shown_and_can_be_copied() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("neno").join("config.toml");
    let mut window = Window::open(800, 500);
    window.configure(&AppConfig::new(LiveConfig::load_with_ssh_config(
        &path, None,
    )));
    window.wait_for_prompt();

    run_from_palette(&mut window, "Show config file location");
    let (title, body, detail) = dialog(&window).expect("a dialog");
    assert_eq!(title, "Config file");
    assert_eq!(detail.as_deref(), path.to_str());
    // There is no file yet.
    assert!(body.contains("doesn't exist yet"), "{body}");

    // Enter copies the path.
    window.key(enter());
    assert_eq!(dialog(&window), None);
    assert_eq!(window.clipboard(Clipboard::Standard), path.to_str());

    // Once the file exists, the dialog doesn't say it is missing.
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "").unwrap();
    run_from_palette(&mut window, "Show config file location");
    let (_, body, _) = dialog(&window).expect("a dialog");
    assert!(!body.contains("doesn't exist yet"), "{body}");
    window.key(escape());
    assert_eq!(dialog(&window), None);
    // Typing reaches the shell again.
    window.run("echo shell-$((2+2))", "shell-4");
}
