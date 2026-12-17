//! Selection and the text clipboard in a Host's window (ticket 24; Seam 2,
//! no display): selecting with the pointer, Ctrl+Shift+C and Ctrl+Shift+V,
//! the primary selection, and programs' OSC 52 clipboard writes, which the
//! window takes only while it holds Control and its Host allows them.
//! Programs never read the clipboard.

mod common;

use std::time::Duration;

use common::keys::{ctrl_shift, release, typing};
use common::window::{TIMEOUT, TITLE_BAR, Window, metrics};
use neno::app::Look;
use neno_client_core::bridge::{
    AttachOptions, Bridge, BridgeOptions, ClientIdentity, SessionEvent,
};
use neno_client_core::config::Host;
use neno_platform::{Clipboard, Event};
use neno_render::ui::{PointerButton, PointerEvent};
use neno_vt::Mods;

/// A selected cell's background: the text colour (colours swap).
fn selected_background() -> u32 {
    let text = Look::default().default_colors().foreground;
    u32::from(text.r) << 16 | u32::from(text.g) << 8 | u32::from(text.b)
}

/// Where the pointer is over the right half (`right`) or the left half of
/// cell (`col`, `row`), in the window's pixels.
fn cell(col: u32, row: u32, right: bool) -> (f64, f64) {
    let (size, pad) = metrics();
    let x = pad
        + col * size.width
        + if right {
            size.width * 3 / 4
        } else {
            size.width / 4
        };
    let y = TITLE_BAR + pad + row * size.height + size.height / 2;
    (f64::from(x), f64::from(y))
}

fn pointer(window: &mut Window, event: PointerEvent, mods: Mods) {
    window.event(Event::Pointer {
        event,
        mods,
        scroll: None,
    });
}

fn press(window: &mut Window, (x, y): (f64, f64), button: PointerButton, ms: u64, mods: Mods) {
    let time = Duration::from_millis(ms);
    pointer(window, PointerEvent::Pressed { x, y, button, time }, mods);
}

fn release_at(window: &mut Window, (x, y): (f64, f64), button: PointerButton, mods: Mods) {
    pointer(window, PointerEvent::Released { x, y, button }, mods);
}

fn drag(window: &mut Window, from: (f64, f64), to: (f64, f64), mods: Mods) {
    press(window, from, PointerButton::Left, 0, mods);
    pointer(window, PointerEvent::Moved { x: to.0, y: to.1 }, mods);
    release_at(window, to, PointerButton::Left, mods);
}

/// Clicks `count` times at `at`, 100 ms apart, starting at `start_ms`.
fn click(window: &mut Window, at: (f64, f64), count: u64, start_ms: u64) {
    for n in 0..count {
        press(
            window,
            at,
            PointerButton::Left,
            start_ms + 100 * n,
            Mods::empty(),
        );
        release_at(window, at, PointerButton::Left, Mods::empty());
    }
}

fn copy(window: &mut Window) {
    let key = ctrl_shift('c');
    window.event(Event::Key(key.clone()));
    window.event(Event::Key(release(&key)));
}

fn paste(window: &mut Window) {
    let key = ctrl_shift('v');
    window.event(Event::Key(key.clone()));
    window.event(Event::Key(release(&key)));
}

/// A window whose first screen row reads `alpha beta gamma`.
fn window_with_words() -> Window {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    window.type_text("clear; echo alpha beta gamma\r");
    window.wait_until("the words on a clear screen", |w| {
        w.shown().starts_with("alpha beta gamma\n$")
    });
    window
}

/// Runs `command`, then prints `mark`, written as `MA""RK` in the command
/// so that the echoed command line doesn't match.
fn run_marked(window: &mut Window, command: &str, mark: &str) {
    let (head, tail) = mark.split_at(2);
    window.run(
        &format!("{command}; echo {head}\"\"{tail}"),
        &format!("\n{mark}"),
    );
}

#[test]
fn dragging_selects_text_and_ctrl_shift_c_copies_it() {
    let mut window = window_with_words();

    drag(
        &mut window,
        cell(0, 0, false),
        cell(4, 0, true),
        Mods::empty(),
    );
    copy(&mut window);

    assert_eq!(window.clipboard(Clipboard::Standard), Some("alpha"));
    // A selection is also the primary selection, as in other terminals.
    assert_eq!(window.clipboard(Clipboard::Primary), Some("alpha"));
    // Selected cells swap their colours.
    let (size, pad) = metrics();
    let selected = selected_background();
    assert_eq!(
        window.pixel(pad + size.width + 1, TITLE_BAR + pad + 1),
        selected
    );
    assert_ne!(
        window.pixel(pad + size.width * 7 + 1, TITLE_BAR + pad + 1),
        selected,
        "beyond the selection"
    );
    // Ctrl+Shift+C never reaches the Session.
    window.run("echo after-$((2+3))", "after-5");
    assert!(!window.shown().contains("^C"), "{}", window.shown());
}

#[test]
fn a_double_click_selects_a_word_and_a_triple_click_a_line() {
    let mut window = window_with_words();

    click(&mut window, cell(7, 0, false), 2, 0);
    copy(&mut window);
    assert_eq!(window.clipboard(Clipboard::Standard), Some("beta"));

    click(&mut window, cell(7, 0, false), 3, 5_000);
    copy(&mut window);
    assert_eq!(
        window.clipboard(Clipboard::Standard),
        Some("alpha beta gamma")
    );
}

#[test]
fn a_drag_over_rows_copies_lines() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    window.type_text("clear; printf 'first line\\nsecond line\\n'\r");
    window.wait_until("the lines on a clear screen", |w| {
        w.shown().starts_with("first line\nsecond line\n$")
    });

    drag(
        &mut window,
        cell(6, 0, false),
        cell(5, 1, true),
        Mods::empty(),
    );
    copy(&mut window);

    assert_eq!(window.clipboard(Clipboard::Standard), Some("line\nsecond"));
}

#[test]
fn a_click_or_typing_clears_the_selection() {
    let mut window = window_with_words();
    click(&mut window, cell(7, 0, false), 2, 0);

    click(&mut window, cell(2, 0, false), 1, 5_000);
    window.surface.clipboards.clear();
    copy(&mut window);
    assert_eq!(window.clipboard(Clipboard::Standard), None);

    click(&mut window, cell(7, 0, false), 2, 10_000);
    window.type_text("x");
    copy(&mut window);
    assert_eq!(window.clipboard(Clipboard::Standard), None);
}

#[test]
fn ctrl_shift_v_pastes_as_typed_when_the_program_has_no_bracketed_paste() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    window
        .surface
        .clipboards
        .insert(Clipboard::Standard, "one\ntwo".to_owned());

    // The bytes as they come, without the terminal driver's line editing
    // and CR-to-LF translation.
    window.type_text(
        "stty -icanon -icrnl -echo; echo REA\"\"DY; head -c 7 | od -An -tx1; stty sane\r",
    );
    window.wait_for_text("\nREADY");
    paste(&mut window);

    // "one", a carriage return as Enter types it, "two".
    window.wait_for_text("6f 6e 65 0d 74 77 6f");
}

#[test]
fn ctrl_shift_v_pastes_a_bracketed_paste_when_the_program_asks_for_one() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    window
        .surface
        .clipboards
        .insert(Clipboard::Standard, "one\ntwo".to_owned());

    window.type_text(
        "printf '\\e[?2004h%s\\n' REA\"\"DY; read -r -s -N 19 x; printf '\\e[?2004lgot=%q\\n' \"$x\"\r",
    );
    window.wait_for_text("\nREADY");
    paste(&mut window);

    window.wait_for_text("got=$'\\E[200~one\\ntwo\\E[201~'");
}

#[test]
fn the_middle_button_pastes_the_primary_selection() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    window
        .surface
        .clipboards
        .insert(Clipboard::Primary, "echo from-primary-$((40+2))".to_owned());

    press(
        &mut window,
        cell(1, 1, false),
        PointerButton::Middle,
        0,
        Mods::empty(),
    );
    release_at(
        &mut window,
        cell(1, 1, false),
        PointerButton::Middle,
        Mods::empty(),
    );
    window.type_text("\r");

    window.wait_for_text("\nfrom-primary-42");
}

#[test]
fn a_clipboard_without_text_pastes_nothing() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();

    paste(&mut window);
    window.run("echo still-$((1+1))", "still-2");

    assert_eq!(window.surface.reads_asked, 1);
}

#[test]
fn osc_52_writes_reach_the_clipboard_while_the_window_holds_control() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();

    window.type_text("printf '\\e]52;c;%s\\a' $(printf 'yanked in vim' | base64)\r");
    window.wait_until("the clipboard write", |w| {
        w.clipboard(Clipboard::Standard) == Some("yanked in vim")
    });

    window.type_text("printf '\\e]52;p;%s\\a' $(printf 'primary too' | base64)\r");
    window.wait_until("the primary selection write", |w| {
        w.clipboard(Clipboard::Primary) == Some("primary too")
    });
}

#[test]
fn clipboard_writes_can_be_turned_off_for_a_host() {
    let host = Host {
        clipboard_write: false,
        ..Host::alias("lab")
    };
    let mut window = Window::open_on(host, 640, 400);
    window.wait_for_prompt();

    run_marked(
        &mut window,
        "printf '\\e]52;c;%s\\a' $(printf 'nope' | base64)",
        "WRITTEN",
    );
    window.pump_for(Duration::from_millis(300));

    assert_eq!(window.clipboard(Clipboard::Standard), None);
}

#[test]
fn a_read_only_window_ignores_osc_52_writes() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    let sessions = window.host.sessions();
    let session_id = sessions[0]["session_id"].as_str().unwrap().to_owned();

    // Another Client attaches, which takes Control, and runs a program
    // that writes the clipboard.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let launcher = window.launcher();
    let heard = runtime.block_on(async {
        let options = BridgeOptions {
            client: ClientIdentity::new("laptop"),
            request_timeout: TIMEOUT,
            ..BridgeOptions::default()
        };
        let bridge = Bridge::start(launcher, options).await.unwrap();
        let mut other = bridge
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
        let mut command = Vec::new();
        for key in typing("printf '\\e]52;c;%s\\a' $(printf 'for the laptop' | base64)\r") {
            if key.key == neno_vt::Key::Enter {
                command.push(b'\r');
            } else {
                command.extend(key.text.as_bytes());
            }
        }
        other.input(command).unwrap();
        let write = tokio::time::timeout(TIMEOUT, async {
            loop {
                match other.next_event().await {
                    Some(SessionEvent::Clipboard(write)) => break Some(write),
                    Some(_) => {}
                    None => break None,
                }
            }
        })
        .await
        .ok()
        .flatten();
        let _ = other.detach(Duration::from_secs(2)).await;
        bridge.close().await;
        write
    });
    let write = heard.expect("the Client in Control hears of the clipboard write");
    assert_eq!(write.contents[0].data, b"for the laptop");

    window.pump_for(Duration::from_millis(500));
    assert_eq!(window.clipboard(Clipboard::Standard), None);
}

#[test]
fn programs_never_read_the_clipboard() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    window
        .surface
        .clipboards
        .insert(Clipboard::Standard, "my secret".to_owned());

    window.type_text(
        "printf '\\e]52;c;?\\a'; read -r -s -t 2 -d $'\\a' reply; printf 'reply=[%s]\\n' \"$reply\"\r",
    );
    window.wait_for_text("\nreply=[");

    assert!(window.shown().contains("\nreply=[]"), "{}", window.shown());
    assert_eq!(window.surface.reads_asked, 0, "the clipboard was read");
}

#[test]
fn with_mouse_reporting_on_only_a_shift_drag_selects() {
    let mut window = window_with_words();
    run_marked(&mut window, "printf '\\e[?1000h'", "TRACKING");

    drag(
        &mut window,
        cell(0, 0, false),
        cell(4, 0, true),
        Mods::empty(),
    );
    copy(&mut window);
    assert_eq!(window.clipboard(Clipboard::Standard), None);

    drag(
        &mut window,
        cell(0, 0, false),
        cell(4, 0, true),
        Mods::SHIFT,
    );
    copy(&mut window);
    assert_eq!(window.clipboard(Clipboard::Standard), Some("alpha"));
}
