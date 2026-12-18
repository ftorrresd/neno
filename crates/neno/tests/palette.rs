//! The command palette (command-palette ticket 02), on a headless window
//! (Seam 2: what the window shows and does, from its keys and text
//! events), against a Host on this computer.

mod common;

use std::time::Duration;

use common::keys::{ctrl, ctrl_shift, press, release, typing};
use common::window::{TIMEOUT, Window};
use neno::app::{AppConfig, RecentList};
use neno_client_core::bridge::{AttachOptions, Bridge, BridgeOptions, ClientIdentity};
use neno_client_core::config::LiveConfig;
use neno_client_core::workspace::Workspace;
use neno_commands::ItemKey;
use neno_platform::Event;
use neno_render::Frame;
use neno_vt::{Key, KeyEvent, Mods};

fn escape() -> neno_vt::KeyEvent {
    press(Key::Escape, "\x1b", None)
}

/// The palette's rows, as `title (detail)`, or `None` while it is closed.
fn palette(window: &Window) -> Option<Vec<String>> {
    let picker = window.connection().ui().picker()?;
    picker.search()?;
    let rows = picker.items().iter().map(|item| match &item.detail {
        Some(detail) => format!("{} ({detail})", item.title),
        None => item.title.clone(),
    });
    Some(rows.collect())
}

#[test]
fn ctrl_shift_p_opens_the_palette_and_esc_closes_it() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();

    window.key(ctrl_shift('p'));
    let rows = palette(&window).expect("the palette is open");
    assert!(
        rows.contains(&"New tab (Ctrl+Shift+T)".to_owned()),
        "{rows:?}"
    );

    window.key(escape());
    assert_eq!(palette(&window), None);
    // Focus is back on the Tab: typing reaches the shell.
    window.run("echo back-$((40+2))", "back-42");
}

/// The window's configuration from a config file that says `text`.
fn config(dir: &tempfile::TempDir, text: &str) -> AppConfig {
    let path = dir.path().join("config.toml");
    std::fs::write(&path, text).unwrap();
    AppConfig::new(LiveConfig::load_with_ssh_config(&path, None))
}

fn open_palette(window: &mut Window) {
    window.key(ctrl_shift('p'));
    assert!(palette(window).is_some(), "the palette is open");
}

/// The palette's rows' titles.
fn titles(window: &Window) -> Vec<String> {
    let picker = window.connection().ui().picker().expect("the palette");
    picker
        .items()
        .iter()
        .map(|item| item.title.clone())
        .collect()
}

/// The highlighted row's title.
fn highlighted(window: &Window) -> String {
    let picker = window.connection().ui().picker().expect("the palette");
    picker.items()[picker.selected().expect("a row is highlighted")]
        .title
        .clone()
}

fn named(key: Key, mods: Mods) -> KeyEvent {
    let mut event = press(key, "", None);
    event.mods = mods;
    event
}

fn tab_count(window: &Window) -> usize {
    window.connection().ui().title_bar().tabs().len()
}

/// Starts a program in the Session that records the bytes of the first
/// read from the terminal in raw mode, hands the window `events`, and
/// returns what the program got, in hex.
fn record(window: &mut Window, run: u32, events: Vec<Event>) -> String {
    let ready = format!("ready-{}", 1000 + run);
    window.type_text(&format!(
        "stty raw -echo; echo ready-$((1000+{run})); \
         x=$(dd bs=64 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'); \
         stty sane; echo \"got{run}-$x-end\"\r"
    ));
    window.wait_until(&ready, |w| w.shown().lines().any(|l| l.trim() == ready));
    for event in events {
        window.event(event);
    }
    let recorded = |w: &Window| {
        w.shown().lines().find_map(|line| {
            let hex = line.trim().strip_prefix(&format!("got{run}-"))?;
            let hex = hex.strip_suffix("-end")?;
            hex.chars()
                .all(|c| c.is_ascii_hexdigit())
                .then(|| hex.to_owned())
        })
    };
    window.wait_until("the recorded key", |w| recorded(w).is_some());
    let bytes = recorded(window).unwrap();
    window.wait_for_prompt();
    bytes
}

/// A key's press and release.
fn keys(key: KeyEvent) -> Vec<Event> {
    vec![Event::Key(key.clone()), Event::Key(release(&key))]
}

#[test]
fn with_ctrl_p_bound_to_the_palette_ctrl_p_opens_it() {
    let mut window = Window::open(800, 500);
    let dir = tempfile::tempdir().unwrap();
    window.configure(&config(&dir, "[keys]\n\"palette.open\" = \"Ctrl+P\"\n"));
    window.wait_for_prompt();

    window.key(ctrl('p'));
    assert!(palette(&window).is_some(), "Ctrl+P opens the palette");
    window.key(escape());
    assert_eq!(palette(&window), None);
    // Ctrl+Shift+P is free again: it reaches the program.
    let got = record(&mut window, 1, keys(ctrl_shift('p')));
    assert_ne!(got, "", "the program got Ctrl+Shift+P");
    assert_eq!(palette(&window), None);
}

#[test]
fn by_default_ctrl_p_reaches_the_program() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();

    let got = record(&mut window, 1, keys(ctrl('p')));
    assert_eq!(got, "10");
    assert_eq!(palette(&window), None);
}

#[test]
fn nothing_typed_into_the_palette_reaches_the_program() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();

    let mut events = keys(ctrl_shift('p'));
    for key in typing("tab") {
        events.extend(keys(key));
    }
    events.extend(keys(named(Key::Backspace, Mods::empty())));
    events.extend(keys(named(Key::ArrowDown, Mods::empty())));
    events.extend(keys(ctrl('n')));
    events.push(Event::ImePreedit {
        text: "ü".into(),
        cursor: Some((0, 2)),
    });
    events.push(Event::ImeCommit("ü".into()));
    events.extend(keys(escape()));
    // Only what is typed after Esc reaches the program.
    events.extend(keys(typing("Z").remove(0)));
    let got = record(&mut window, 1, events);
    assert_eq!(got, "5a");
}

#[test]
fn the_search_field_takes_the_input_methods_text() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();
    open_palette(&mut window);

    window.event(Event::ImePreedit {
        text: "ren".into(),
        cursor: Some((3, 3)),
    });
    assert_eq!(window.connection().ui().picker().unwrap().query(), "");
    window.event(Event::ImeCommit("ren".into()));

    assert_eq!(window.connection().ui().picker().unwrap().query(), "ren");
    assert_eq!(titles(&window)[0], "Rename session");
}

#[test]
fn matching_is_fuzzy_and_word_starts_win() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();
    open_palette(&mut window);

    window.type_text("trm");
    assert_eq!(titles(&window)[0], "Terminate session");
    assert_eq!(highlighted(&window), "Terminate session");
    // The matched letters are marked.
    let first = &window.connection().ui().picker().unwrap().items()[0];
    assert_eq!(first.marked, vec![0, 2, 3]);

    // "nt" is the start of both words of "New tab", and of nothing else.
    for _ in 0..3 {
        window.key(named(Key::Backspace, Mods::empty()));
    }
    window.type_text("nt");
    assert_eq!(titles(&window)[0], "New tab");
}

#[test]
fn recently_run_commands_come_first_also_after_a_restart() {
    let state = tempfile::tempdir().unwrap();
    let file = state.path().join("neno/workspace.json");
    let mut window = Window::open(800, 500);
    window
        .connection_mut()
        .use_recent_list(RecentList::load(file.clone()));
    window.wait_for_prompt();

    open_palette(&mut window);
    let first = titles(&window);
    assert_eq!(
        first[0], "New tab",
        "the registry's order with no recent items"
    );
    // Run "Copy", then "Next tab", from the palette.
    window.type_text("copy");
    window.key(press(Key::Enter, "", None));
    assert_eq!(palette(&window), None);
    open_palette(&mut window);
    window.type_text("next tab");
    window.key(press(Key::Enter, "", None));
    window.close();

    // A new Client, reading the same Workspace state file.
    let mut window = Window::open(800, 500);
    window
        .connection_mut()
        .use_recent_list(RecentList::load(file.clone()));
    window.wait_for_prompt();
    open_palette(&mut window);
    assert_eq!(titles(&window)[..2], ["Next tab", "Copy"]);
    // Among similar matches the recent one wins: "c" starts "Close tab"
    // first in the registry, but "Copy" was run.
    window.type_text("c");
    assert_eq!(titles(&window)[0], "Copy");

    let saved = Workspace::load(&file).unwrap();
    let recent: Vec<&str> = saved.recent.iter().map(|k| k.id.as_str()).collect();
    assert_eq!(recent, ["tab.next", "clipboard.copy"]);
}

#[test]
fn the_recent_list_keeps_the_50_latest_items() {
    let state = tempfile::tempdir().unwrap();
    let file = state.path().join("neno/workspace.json");
    let recent = RecentList::load(file.clone());
    for i in 0..60 {
        recent.record(ItemKey::command(&format!("recipe.open.r{i}")));
    }

    let saved = Workspace::load(&file).unwrap().recent;
    assert_eq!(saved.len(), 50);
    assert_eq!(saved.iter().next().unwrap().id, "recipe.open.r59");
    assert_eq!(RecentList::load(file).items(), saved);
}

#[test]
fn each_command_shows_its_first_bound_key() {
    let mut window = Window::open(800, 500);
    let dir = tempfile::tempdir().unwrap();
    window.configure(&config(
        &dir,
        "[keys]\n\"tab.new\" = [\"Ctrl+Alt+N\", \"Ctrl+Shift+T\"]\n\"clipboard.copy\" = []\n\
         \"session.rename\" = \"F2\"\n",
    ));
    window.wait_for_prompt();
    open_palette(&mut window);

    let rows = palette(&window).unwrap();
    assert!(
        rows.contains(&"New tab (Ctrl+Alt+N)".to_owned()),
        "{rows:?}"
    );
    assert!(rows.contains(&"Copy".to_owned()), "{rows:?}");
    assert!(rows.contains(&"Rename session (F2)".to_owned()), "{rows:?}");
    assert!(
        rows.contains(&"Close tab (Detach) (Ctrl+Shift+W)".to_owned()),
        "{rows:?}"
    );
    assert!(
        !rows.iter().any(|r| r.starts_with("Show command palette")),
        "{rows:?}"
    );
}

#[test]
fn the_palettes_keys_move_through_the_results_before_any_binding() {
    let mut window = Window::open(800, 500);
    let dir = tempfile::tempdir().unwrap();
    // Ctrl+N and Tab are bound to commands, but the palette's keys win
    // while it is open.
    window.configure(&config(
        &dir,
        "[keys]\n\"tab.new\" = \"Ctrl+N\"\n\"tab.next\" = \"Tab\"\n",
    ));
    window.wait_for_prompt();
    open_palette(&mut window);
    let rows = titles(&window);
    let at = |w: &Window| rows.iter().position(|t| *t == highlighted(w)).unwrap();
    assert_eq!(at(&window), 0);

    window.key(named(Key::ArrowDown, Mods::empty()));
    assert_eq!(at(&window), 1);
    window.key(ctrl('n'));
    assert_eq!(at(&window), 2);
    window.key(press(Key::Tab, "\t", None));
    assert_eq!(at(&window), 3);
    window.key(named(Key::Tab, Mods::SHIFT));
    assert_eq!(at(&window), 2);
    window.key(ctrl('p'));
    assert_eq!(at(&window), 1);
    window.key(named(Key::ArrowUp, Mods::empty()));
    assert_eq!(at(&window), 0);
    assert_eq!(tab_count(&window), 1, "no binding ran");

    // Enter runs the highlighted command: "New tab".
    assert_eq!(highlighted(&window), "New tab");
    window.key(press(Key::Enter, "", None));
    assert_eq!(palette(&window), None);
    assert_eq!(tab_count(&window), 2);
    window.wait_for_prompt();
}

#[test]
fn commands_that_need_the_host_are_disabled_while_it_is_not_connected() {
    // The window is still connecting: the test doesn't hand it what the
    // client core sent.
    let mut window = Window::open(800, 500);
    open_palette(&mut window);

    let rows = palette(&window).unwrap();
    assert!(
        rows.contains(&"New tab (Host not connected)".to_owned()),
        "{rows:?}"
    );
    assert!(
        rows.contains(&"Open host picker (Ctrl+Shift+N)".to_owned()),
        "{rows:?}"
    );
    assert!(rows.contains(&"Theme…".to_owned()), "{rows:?}");
    // Tab commands don't apply without a Tab.
    assert!(!rows.iter().any(|r| r.starts_with("Close tab")), "{rows:?}");
    let picker = window.connection().ui().picker().unwrap();
    let new_tab = picker
        .items()
        .iter()
        .find(|i| i.title == "New tab")
        .unwrap();
    assert!(new_tab.disabled);
    // A command that can run is highlighted, not the disabled first row.
    assert_eq!(highlighted(&window), "Open host picker");

    // A disabled command doesn't run.
    window.type_text("new tab");
    window.key(press(Key::Enter, "", None));
    assert!(palette(&window).is_some(), "the palette stays open");
    // A local command does.
    for _ in 0.."new tab".len() {
        window.key(named(Key::Backspace, Mods::empty()));
    }
    window.type_text("config");
    assert_eq!(highlighted(&window), "Show config file location");
    window.key(press(Key::Enter, "", None));
    assert_eq!(palette(&window), None);
    let shown = window
        .connection()
        .ui()
        .dialog()
        .map(|d| d.title().to_owned());
    assert_eq!(shown.as_deref(), Some("Config file"));
    window.key(escape());

    // Once the Host is connected, its commands are enabled in an open
    // palette.
    open_palette(&mut window);
    window.wait_for_prompt();
    let rows = palette(&window).unwrap();
    assert!(
        rows.contains(&"New tab (Ctrl+Shift+T)".to_owned()),
        "{rows:?}"
    );
}

#[test]
fn the_palette_works_in_a_read_only_tab() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();
    let session_id = window.host.sessions()[0]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Another Client attaches, which takes Control: the Tab is read-only.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let launcher = window.launcher();
    let (bridge, other) = runtime.block_on(async {
        let options = BridgeOptions {
            client: ClientIdentity::new("laptop"),
            request_timeout: TIMEOUT,
            ..BridgeOptions::default()
        };
        let bridge = Bridge::start(launcher, options).await.unwrap();
        let other = bridge
            .attach(
                &session_id,
                AttachOptions {
                    cols: 80,
                    rows: 24,
                    ..AttachOptions::default()
                },
            )
            .await
            .unwrap();
        (bridge, other)
    });
    window.pump_for(Duration::from_millis(300));
    // The Tab is read-only: what is typed doesn't reach the Session.
    window.type_text("echo ro-$((1+1))\r");
    window.pump_for(Duration::from_millis(300));
    assert!(!window.shown().contains("ro-2"), "{}", window.shown());

    open_palette(&mut window);
    window.type_text("new tab");
    window.key(press(Key::Enter, "", None));
    assert_eq!(palette(&window), None);
    window.wait_until("a second Tab", |w| tab_count(w) == 2);
    window.wait_for_prompt();

    runtime.block_on(async {
        let mut other = other;
        let _ = other.detach(Duration::from_secs(2)).await;
        bridge.close().await;
    });
}

/// Compares the window's screen with `tests/golden/<name>.png` (`cargo
/// xtask golden --update` rewrites it).
fn check_golden(window: &Window, name: &str) {
    let (width, height) = window.surface.size;
    let frame = Frame::from_pixels(width, height, window.surface.screen.clone());
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    if let Err(error) = neno_render::golden::check(&dir, name, &frame) {
        panic!("{error}");
    }
}

#[test]
fn the_palettes_results_golden() {
    let mut window = Window::open(720, 420);
    window.wait_for_prompt();
    open_palette(&mut window);
    window.type_text("se");
    window.key(named(Key::ArrowDown, Mods::empty()));
    check_golden(&window, "palette_results");
}

#[test]
fn the_palette_while_the_host_is_not_connected_golden() {
    let mut window = Window::open(720, 420);
    open_palette(&mut window);
    check_golden(&window, "palette_host_not_connected");
}

// Value steps (command-palette ticket 04) --------------------------------

fn enter() -> KeyEvent {
    press(Key::Enter, "\r", None)
}

/// The box's prompt line and its field's text while it asks for a value,
/// or `None` while it shows results or is closed.
fn step(window: &Window) -> Option<(String, String)> {
    let picker = window.connection().ui().picker()?;
    Some((picker.prompt()?.to_owned(), picker.query().to_owned()))
}

/// The query of the box's search field.
fn query(window: &Window) -> String {
    let picker = window.connection().ui().picker().expect("the palette");
    picker.query().to_owned()
}

/// The Tabs' labels.
fn tab_labels(window: &Window) -> Vec<String> {
    let bar = window.connection().ui().title_bar();
    bar.tabs().iter().map(|tab| tab.title.clone()).collect()
}

/// The names of the Host's Sessions, as any Client lists them.
fn names_on_host(window: &Window) -> Vec<String> {
    window
        .host
        .sessions()
        .iter()
        .map(|s| s["name"].as_str().unwrap_or("").to_owned())
        .collect()
}

#[test]
fn rename_session_asks_in_the_same_box_from_the_current_name_and_renames_it_on_the_host() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();

    open_palette(&mut window);
    window.type_text("rename sess");
    window.key(enter());
    // The step replaces the results in the same box: no dialog.
    assert_eq!(step(&window), Some(("Session name".into(), String::new())));
    assert!(titles(&window).is_empty());
    assert!(window.connection().ui().dialog().is_none());

    window.type_text("build");
    window.key(enter());
    assert_eq!(palette(&window), None, "Enter confirms and closes the box");
    window.wait_until("the new name", |w| tab_labels(w) == ["build"]);
    // The name is kept on the Host, so other Clients list it.
    assert_eq!(names_on_host(&window), ["build"]);

    // Again: the current name is filled in, to edit.
    open_palette(&mut window);
    window.type_text("rename sess");
    window.key(enter());
    assert_eq!(step(&window), Some(("Session name".into(), "build".into())));
    window.type_text("-2");
    window.key(enter());
    window.wait_until("the edited name", |w| tab_labels(w) == ["build-2"]);
    assert_eq!(names_on_host(&window), ["build-2"]);

    // Nothing typed into the box reached the shell.
    window.run("echo typed-$((2+3))", "typed-5");
    assert!(!window.shown().contains("build"), "{}", window.shown());
}

#[test]
fn a_name_the_host_cannot_keep_leaves_the_step_open_saying_why() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();

    open_palette(&mut window);
    window.type_text("rename sess");
    window.key(enter());
    window.type_text(&"n".repeat(300));
    window.key(enter());
    let (prompt, text) = step(&window).expect("the step stays open");
    assert_eq!(prompt, "Session name — A name is at most 256 bytes long.");
    assert_eq!(text.len(), 300, "the field keeps what was typed");
    window.key(escape());
    window.key(escape());
    assert_eq!(palette(&window), None);
    assert_eq!(names_on_host(&window), [""]);
}

#[test]
fn esc_in_a_value_step_goes_back_to_the_results() {
    let mut window = Window::open(800, 500);
    window.wait_for_prompt();

    open_palette(&mut window);
    window.type_text("renam");
    window.key(enter());
    assert!(step(&window).is_some(), "the rename step");
    window.type_text("never");

    window.key(escape());
    assert_eq!(step(&window), None, "back at the results");
    assert_eq!(query(&window), "renam", "with the query as it was");
    assert_eq!(highlighted(&window), "Rename session");
    // And from the results, Esc closes the box.
    window.key(escape());
    assert_eq!(palette(&window), None);

    window.pump(Duration::from_millis(200));
    assert_eq!(names_on_host(&window), [""]);
    window.run("echo typed-$((2+3))", "typed-5");
    assert!(!window.shown().contains("never"), "{}", window.shown());
}

#[test]
fn the_rename_key_opens_the_box_at_its_step() {
    let mut window = Window::open(800, 500);
    let dir = tempfile::tempdir().unwrap();
    window.configure(&config(&dir, "[keys]\n\"session.rename\" = \"F2\"\n"));
    window.wait_for_prompt();
    let f2 = || press(Key::F2, "", None);

    window.key(f2());
    assert_eq!(step(&window), Some(("Session name".into(), String::new())));
    // No results to go back to: Esc closes the box.
    window.key(escape());
    assert_eq!(palette(&window), None);

    window.key(f2());
    window.type_text("deploy");
    window.key(enter());
    window.wait_until("the new name", |w| tab_labels(w) == ["deploy"]);
    assert_eq!(names_on_host(&window), ["deploy"]);
}

#[test]
fn the_rename_step_golden() {
    let mut window = Window::open(720, 420);
    window.wait_for_prompt();
    open_palette(&mut window);
    window.type_text("rename");
    window.key(enter());
    window.type_text("build");
    check_golden(&window, "palette_rename_step");
}
