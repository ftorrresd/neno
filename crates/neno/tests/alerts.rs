//! Alerts in the window (Seam 2, no display): a Session that rings the bell,
//! sends a notification sequence or has a Recipe command fail marks its Tab and sends a desktop
//! notification, unless the user is looking at that Tab; a detached
//! Session with an Alert is marked in the new-tab menu; viewing the
//! Session clears its marker.

mod common;

use std::process::Command;
use std::time::Duration;

use common::keys::{ctrl_shift, press, release};
use common::local::server_bin;
use common::window::{TIMEOUT, Window};
use neno_client_core::config::Host;
use neno_client_core::local;
use neno_platform::Event;
use neno_render::Rect;
use neno_render::ui::{PickerRow, PointerButton, PointerEvent, TitleBarHit};
use neno_vt::{Key, KeyEvent, Mods};

fn key(window: &mut Window, key: KeyEvent) {
    window.event(Event::Key(key.clone()));
    window.event(Event::Key(release(&key)));
}

fn ctrl_page(window: &mut Window, key_: Key) {
    let mut event = press(key_, "", None);
    event.mods = Mods::CTRL;
    key(window, event);
}

/// Whether each Tab, left to right, shows an Alert marker.
fn markers(window: &Window) -> Vec<bool> {
    window
        .host_window()
        .ui()
        .title_bar()
        .tabs()
        .iter()
        .map(|tab| tab.alert)
        .collect()
}

fn active(window: &Window) -> Option<usize> {
    let bar = window.host_window().ui().title_bar();
    let active = bar.active()?;
    bar.tabs().iter().position(|tab| tab.id == active)
}

/// A window whose first Tab's Session is at its prompt, focused.
fn window() -> Window {
    let mut window = Window::open(640, 400);
    window.event(Event::Focused(true));
    window.wait_for_prompt();
    window
}

/// Opens a second Tab on a new Session and waits for its prompt.
fn new_tab(window: &mut Window) {
    key(window, ctrl_shift('t'));
    window.wait_until("a second Tab", |w| {
        w.host_window().ui().title_bar().tabs().len() == 2
    });
    window.wait_for_prompt();
}

fn click(window: &mut Window, rect: Rect) {
    let (x, y) = (
        f64::from(rect.x) + f64::from(rect.width) / 2.0,
        f64::from(rect.y) + f64::from(rect.height) / 2.0,
    );
    // Far enough apart never to make a double-click.
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    for event in [
        PointerEvent::Moved { x, y },
        PointerEvent::Pressed {
            x,
            y,
            button: PointerButton::Left,
            time,
        },
        PointerEvent::Released {
            x,
            y,
            button: PointerButton::Left,
        },
    ] {
        window.event(Event::Pointer {
            event,
            mods: Mods::empty(),
            scroll: None,
        });
    }
}

/// Opens the new-tab menu and waits for the Host's Sessions in it; returns
/// its rows as (title, marked).
fn open_menu(window: &mut Window) -> Vec<(String, bool)> {
    let button = window
        .host_window_mut()
        .layout()
        .title_bar
        .part(TitleBarHit::NewTabMenu)
        .expect("the new-tab menu button");
    click(window, button);
    window.wait_until("the Host's Sessions", |w| {
        w.host_window()
            .ui()
            .picker()
            .is_some_and(|picker| !picker.items()[0].title.starts_with("Looking"))
    });
    menu(window)
}

fn menu(window: &Window) -> Vec<(String, bool)> {
    window
        .host_window()
        .ui()
        .picker()
        .map(|picker| {
            picker
                .items()
                .iter()
                .map(|item| (item.title.clone(), item.alert))
                .collect()
        })
        .unwrap_or_default()
}

fn click_menu_item(window: &mut Window, index: usize) {
    let layout = window.host_window_mut().layout();
    let rect = layout
        .overlay
        .as_ref()
        .and_then(|o| o.picker())
        .expect("a menu")
        .rows()
        .iter()
        .find(|(row, _)| *row == PickerRow::Item(index))
        .map(|(_, rect)| *rect)
        .expect("the item's row");
    click(window, rect);
}

#[test]
fn a_background_tab_gets_a_marker_and_a_desktop_notification() {
    let mut window = window();
    // The first Tab's program asks for attention once the test says so,
    // after the second Tab is shown (a sleep raced a slow new Tab).
    let signal = tempfile::tempdir().unwrap();
    let go = signal.path().join("go");
    window.type_text(&format!(
        "until [ -e '{}' ]; do sleep 0.05; done; \
         printf '\\e]777;notify;Agent;Needs your input\\a'\r",
        go.display()
    ));
    new_tab(&mut window);
    assert_eq!(markers(&window), [false, false]);
    std::fs::write(&go, "").unwrap();

    window.wait_until("the first Tab's marker", |w| markers(w) == [true, false]);
    let notified = window.notified();
    assert_eq!(notified.len(), 1, "{notified:?}");
    assert_eq!(notified[0].summary, "Session on lab");
    assert_eq!(notified[0].body, "Agent: Needs your input");

    // Viewing it clears the marker.
    ctrl_page(&mut window, Key::PageUp);
    assert_eq!(active(&window), Some(0));
    assert_eq!(markers(&window), [false, false]);
    assert_eq!(window.notified().len(), 1);
}

#[test]
fn an_alert_on_the_local_host_names_this_computer() {
    let mut window = Window::open_on(Host::local(), 640, 400);
    window.event(Event::Focused(false));
    window.wait_for_prompt();

    window.run("printf 'ring\\a\\n'", "ring");
    window.wait_until("a notification", |w| !w.notified().is_empty());
    assert_eq!(
        window.notified()[0].summary,
        format!("Session on {}", local::display_name())
    );
}

#[test]
fn the_tab_being_looked_at_raises_no_alert() {
    let mut window = window();

    window.run(
        "printf 'one\\a\\n'; printf '\\e]9;two\\a'; echo three",
        "three",
    );
    window.pump_for(Duration::from_millis(300));

    assert_eq!(markers(&window), [false]);
    assert!(window.notified().is_empty(), "{:?}", window.notified());

    // Without the window's focus nobody is looking: the desktop is told,
    // and the Tab is marked until the window has its focus again.
    window.event(Event::Focused(false));
    window.run("sleep 1.1; printf 'four\\a\\n'", "four");
    window.wait_until("a notification", |w| !w.notified().is_empty());
    assert_eq!(window.notified()[0].body, "A program rang the bell.");
    assert_eq!(markers(&window), [true]);
    window.event(Event::Focused(true));
    assert_eq!(markers(&window), [false]);
}

#[test]
fn a_detached_session_with_an_alert_is_marked_in_the_new_tab_menu() {
    let mut window = window();
    // Two detached Sessions; one rings the bell while nothing is attached.
    let quiet = window.host.create_session("quiet");
    let output = Command::new(server_bin())
        .args([
            "session",
            "create",
            "--name",
            "agent",
            "--command",
            "printf 'ding\\a\\n'",
        ])
        .env_clear()
        .envs(window.host.env())
        .output()
        .expect("run neno-server session create");
    assert!(output.status.success(), "{output:?}");
    let deadline = std::time::Instant::now() + TIMEOUT;
    while !window
        .host
        .sessions()
        .iter()
        .any(|s| s["name"] == "agent" && s["alerts"].as_array().is_some_and(|a| !a.is_empty()))
    {
        assert!(std::time::Instant::now() < deadline, "no Alert remembered");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!quiet.is_empty());

    let rows = open_menu(&mut window);
    assert!(rows.contains(&("agent".to_owned(), true)), "{rows:?}");
    assert!(rows.contains(&("quiet".to_owned(), false)), "{rows:?}");

    // Viewing it: attached in a Tab of its own, shown, so no marker and no
    // notification for the Alert it delivers; the Host forgets it.
    let index = rows.iter().position(|(title, _)| title == "agent").unwrap();
    click_menu_item(&mut window, index);
    window.wait_until("a Tab on agent", |w| {
        w.host_window().ui().title_bar().tabs().len() == 2
    });
    window.wait_for_text("ding");
    window.pump_for(Duration::from_millis(300));
    assert_eq!(markers(&window), [false, false]);
    assert!(window.notified().is_empty(), "{:?}", window.notified());
    assert!(
        window
            .host
            .sessions()
            .iter()
            .all(|s| s["alerts"].as_array().is_none_or(|a| a.is_empty()))
    );

    // Detached again, it is no longer marked.
    key(&mut window, ctrl_shift('w'));
    window.wait_until("one Tab", |w| {
        w.host_window().ui().title_bar().tabs().len() == 1
    });
    let deadline = std::time::Instant::now() + TIMEOUT;
    let rows = loop {
        let rows = open_menu(&mut window);
        if rows.iter().any(|(title, _)| title == "agent") {
            break rows;
        }
        key(&mut window, press(Key::Escape, "", None));
        assert!(std::time::Instant::now() < deadline, "agent never detached");
        window.pump_for(Duration::from_millis(100));
    };
    assert!(rows.contains(&("agent".to_owned(), false)), "{rows:?}");
}

// Recipe failures (recipes 08). The Recipe GUI aside, a Session a Recipe
// created is one made with commands and a Recipe link; its worker types
// the commands and raises an Alert when one fails, and the window shows
// that Alert like any other.

/// Starts a detached Session named `name`, created by Recipe `dev`'s Tab
/// `name` with `commands`, as a Client opening that Recipe would.
fn create_recipe_session(window: &Window, name: &str, commands: &[&str]) {
    let mut command = Command::new(server_bin());
    command.args([
        "session", "create", "--name", name, "--recipe", "dev", "--tab", name,
    ]);
    for c in commands {
        command.args(["--command", c]);
    }
    let output = command
        .env_clear()
        .envs(window.host.env())
        .output()
        .expect("run neno-server session create");
    assert!(output.status.success(), "{output:?}");
}

/// Opens the new-tab menu and attaches Session `name` in a Tab of its own,
/// which becomes the active Tab.
fn attach_from_menu(window: &mut Window, name: &str) {
    let tabs = window.host_window().ui().title_bar().tabs().len();
    let rows = open_menu(window);
    let index = rows
        .iter()
        .position(|(title, _)| title == name)
        .unwrap_or_else(|| panic!("no {name} in {rows:?}"));
    click_menu_item(window, index);
    window.wait_until("a Tab on the Session", |w| {
        w.host_window().ui().title_bar().tabs().len() == tabs + 1
    });
}

/// A command that waits for `~/go`, then fails with status 3.
const WAIT_THEN_FAIL: &str = "until [ -e ~/go ]; do sleep 0.05; done; echo failing; (exit 3)";

fn go(window: &Window) {
    std::fs::write(window.host.home.join("go"), "").unwrap();
}

#[test]
fn a_failed_recipe_command_in_a_background_tab_marks_it_and_tells_the_desktop() {
    let mut window = window();
    create_recipe_session(&window, "web", &[WAIT_THEN_FAIL, "echo never"]);
    attach_from_menu(&mut window, "web");
    assert_eq!(active(&window), Some(1));
    // The worker typed the command; the user moves to the first Tab.
    window.wait_for_text("until [ -e");
    ctrl_page(&mut window, Key::PageUp);
    assert_eq!(active(&window), Some(0));

    go(&window);
    window.wait_until("the Recipe Tab's marker", |w| markers(w) == [false, true]);
    let notified = window.notified();
    assert_eq!(notified.len(), 1, "{notified:?}");
    assert_eq!(notified[0].summary, "web on lab");
    assert_eq!(
        notified[0].body,
        format!(
            "A command failed: `{WAIT_THEN_FAIL}` exited with status 3. \
             The command after it was not run."
        )
    );

    // Viewing it clears the marker, and the rest never ran.
    ctrl_page(&mut window, Key::PageDown);
    assert_eq!(active(&window), Some(1));
    assert_eq!(markers(&window), [false, false]);
    window.pump_for(Duration::from_millis(300));
    assert!(!window.shown().contains("never"), "{}", window.shown());
    assert_eq!(window.notified().len(), 1);
}

#[test]
fn a_failed_recipe_command_in_the_tab_being_looked_at_raises_no_alert() {
    let mut window = window();
    create_recipe_session(&window, "web", &[WAIT_THEN_FAIL]);
    attach_from_menu(&mut window, "web");
    window.wait_for_text("until [ -e");

    go(&window);
    window.wait_for_text("failing");
    window.pump_for(Duration::from_millis(500));
    assert_eq!(markers(&window), [false, false]);
    assert!(window.notified().is_empty(), "{:?}", window.notified());
}

#[test]
fn a_detached_session_whose_recipe_command_failed_is_marked_in_the_new_tab_menu() {
    let mut window = window();
    create_recipe_session(&window, "setup", &["true", "(exit 4)", "echo never"]);
    window.host.create_session("quiet");
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let sessions = window.host.sessions();
        let setup = sessions.iter().find(|s| s["name"] == "setup").unwrap();
        if let Some(alert) = setup["alerts"].as_array().and_then(|a| a.first()) {
            assert_eq!(alert["command_failed"]["command"], "(exit 4)");
            assert_eq!(alert["command_failed"]["exit_status"], 4);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "no Alert remembered");
        std::thread::sleep(Duration::from_millis(50));
    }

    let rows = open_menu(&mut window);
    assert!(rows.contains(&("setup".to_owned(), true)), "{rows:?}");
    assert!(rows.contains(&("quiet".to_owned(), false)), "{rows:?}");

    // Viewing it: the Alert it delivers is for the Tab being looked at, so
    // no marker and no notification, and the Host forgets it.
    key(&mut window, press(Key::Escape, "", None));
    attach_from_menu(&mut window, "setup");
    window.wait_for_text("(exit 4)");
    window.pump_for(Duration::from_millis(300));
    assert_eq!(markers(&window), [false, false]);
    assert!(window.notified().is_empty(), "{:?}", window.notified());
    assert!(
        window
            .host
            .sessions()
            .iter()
            .all(|s| s["alerts"].as_array().is_none_or(|a| a.is_empty()))
    );
}
