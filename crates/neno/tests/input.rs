//! Keys, the mouse, focus and input methods in a Host's window (Seam 2):
//! what a program in the Session receives, for the modes it asked for.
//! The program is `cat -v` on a raw terminal, so every byte it receives
//! shows on screen (ESC as `^[`).

mod common;

use std::time::Duration;

use common::keys::{press, typing};
use common::window::{Window, renderer};
use neno_platform::{MouseButton, PointerAction, PointerEvent, ScrollDelta};
use neno_vt::{Key, KeyAction, KeyEvent, Mods};

use neno_platform::Event;

/// Starts `cat -v` in the Session after the program's own setup: `modes`
/// is written to the terminal first (printf's escapes, `\033` for ESC).
/// Returns once the window's terminal has taken the modes.
fn program(modes: &str) -> Window {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    // `RE""ADY` on the command line, `READY` once it has run.
    window.type_text(&format!(
        "clear; stty raw -echo; printf '{modes}%s\\r\\n' RE\"\"ADY; exec cat -v\r"
    ));
    window.wait_until("the program", |w| w.shown().starts_with("READY"));
    window
}

/// What the program received so far.
fn received(window: &Window) -> String {
    let shown = window.shown();
    let after = shown.strip_prefix("READY").unwrap_or(&shown);
    after.trim_start_matches('\n').replace('\n', "")
}

/// Waits until the program has received `expected`, and nothing else.
fn expect(window: &mut Window, expected: &str) {
    window.wait_until(&format!("{expected:?}"), |w| {
        received(w).len() >= expected.len()
    });
    // Anything sent after it would have arrived by now.
    window.pump(Duration::from_millis(100));
    assert_eq!(received(window), expected);
}

fn with_mods(mut event: KeyEvent, mods: Mods) -> KeyEvent {
    event.mods = mods;
    event
}

fn release(mut event: KeyEvent) -> KeyEvent {
    event.action = KeyAction::Release;
    event.text.clear();
    event
}

fn key(window: &mut Window, event: KeyEvent) {
    window.event(Event::Key(event));
}

#[test]
fn application_cursor_keys_send_ss3_sequences() {
    let mut window = program("\\033[?1h");
    key(&mut window, press(Key::ArrowUp, "", None));
    key(&mut window, press(Key::ArrowLeft, "", None));
    expect(&mut window, "^[OA^[OD");
}

#[test]
fn normal_cursor_keys_send_csi_sequences() {
    let mut window = program("");
    key(&mut window, press(Key::ArrowUp, "", None));
    key(&mut window, press(Key::Home, "", None));
    expect(&mut window, "^[[A^[[H");
}

#[test]
fn the_application_keypad_sends_ss3_sequences() {
    // DECKPAM, with Num Lock not overriding it (xterm's mode 1035 off).
    let mut window = program("\\033=\\033[?1035l");
    key(&mut window, press(Key::Numpad1, "1", Some('1')));
    key(&mut window, press(Key::NumpadAdd, "+", Some('+')));
    key(&mut window, press(Key::NumpadEnter, "", None));
    expect(&mut window, "^[Oq^[Ok^[OM");
}

#[test]
fn the_numeric_keypad_types_digits() {
    let mut window = program("\\033>");
    key(&mut window, press(Key::Numpad1, "1", Some('1')));
    key(&mut window, press(Key::NumpadAdd, "+", Some('+')));
    expect(&mut window, "1+");
}

#[test]
fn kitty_keyboard_protocol_reports_presses_and_releases() {
    // Disambiguate, report event types, report all keys as escape codes.
    let mut window = program("\\033[>11u");
    let a = typing("a").remove(0);
    key(&mut window, a.clone());
    key(&mut window, release(a));
    // Left Shift on its own, with its side.
    let mut shift = press(Key::ShiftLeft, "", None);
    shift.mods = Mods::SHIFT;
    key(&mut window, shift.clone());
    shift.mods = Mods::empty();
    key(&mut window, release(shift));
    expect(&mut window, "^[[97u^[[97;1:3u^[[57441;2u^[[57441;1:3u");
}

/// Ctrl+Shift+P opens the command palette, by default.
fn palette_key() -> KeyEvent {
    with_mods(press(Key::P, "P", Some('p')), Mods::CTRL | Mods::SHIFT)
}

#[test]
fn keys_bound_to_commands_never_reach_the_terminal() {
    let mut window = program("");
    key(&mut window, palette_key());
    // Ctrl+PageDown: the next Tab.
    key(
        &mut window,
        with_mods(press(Key::PageDown, "", None), Mods::CTRL),
    );
    // An unbound Ctrl+Shift combination reaches the program (as a CSI u
    // sequence: there is no control character for it).
    key(
        &mut window,
        with_mods(press(Key::X, "X", Some('x')), Mods::CTRL | Mods::SHIFT),
    );
    key(&mut window, typing("z").remove(0));
    expect(&mut window, "^[[120;6uz");
}

#[test]
fn repeats_and_releases_of_a_bound_key_never_reach_the_terminal() {
    let mut window = program("\\033[>11u");
    let bound = palette_key();
    key(&mut window, bound.clone());
    let mut repeat = bound.clone();
    repeat.action = KeyAction::Repeat;
    key(&mut window, repeat);
    key(&mut window, release(bound));
    let z = typing("z").remove(0);
    key(&mut window, z.clone());
    key(&mut window, release(z));
    expect(&mut window, "^[[122u^[[122;1:3u");
}

#[test]
fn focus_changes_are_reported_when_asked_for() {
    let mut window = program("\\033[?1004h");
    window.event(Event::Focused(false));
    window.event(Event::Focused(true));
    expect(&mut window, "^[[O^[[I");
}

#[test]
fn focus_changes_are_not_reported_unless_asked_for() {
    let mut window = program("");
    window.event(Event::Focused(false));
    window.event(Event::Focused(true));
    key(&mut window, typing("z").remove(0));
    expect(&mut window, "z");
}

#[test]
fn composed_text_reaches_the_terminal_and_composing_text_does_not() {
    let mut window = program("");
    window.pump(Duration::from_millis(100));
    let before = window.surface.screen.clone();
    window.event(Event::ImePreedit {
        text: "ni".to_owned(),
        cursor: Some((2, 2)),
    });
    // Composing text is drawn, not sent.
    assert_ne!(window.surface.screen, before, "the composing text is drawn");
    window.event(Event::ImeCommit("ñ".to_owned()));
    window.event(Event::ImePreedit {
        text: String::new(),
        cursor: None,
    });
    // ñ is C3 B1, which cat -v shows as M-C M-1.
    expect(&mut window, "M-CM-1");
}

/// Where the middle of cell `(col, row)` is, in physical pixels.
fn cell(col: u32, row: u32) -> (f64, f64) {
    let renderer = renderer();
    let size = renderer.cell_size();
    let pad = renderer.padding();
    (
        f64::from(pad + col * size.width + size.width / 2),
        f64::from(pad + row * size.height + size.height / 2),
    )
}

fn pointer(window: &mut Window, (x, y): (f64, f64), action: PointerAction, mods: Mods) {
    window.event(Event::Pointer(PointerEvent {
        x,
        y,
        action,
        mods,
        time: Duration::ZERO,
    }));
}

fn click(window: &mut Window, at: (f64, f64), button: MouseButton, mods: Mods) {
    pointer(window, at, PointerAction::Pressed(button), mods);
    pointer(window, at, PointerAction::Released(button), mods);
}

fn wheel(window: &mut Window, at: (f64, f64), notches: f64) {
    pointer(
        window,
        at,
        PointerAction::Scrolled(ScrollDelta::Lines { x: 0.0, y: notches }),
        Mods::empty(),
    );
}

#[test]
fn clicks_are_reported_in_the_sgr_format() {
    let mut window = program("\\033[?1000h\\033[?1006h");
    click(&mut window, cell(4, 2), MouseButton::Left, Mods::empty());
    click(&mut window, cell(0, 0), MouseButton::Right, Mods::CTRL);
    // Moving without a button isn't reported in this mode.
    pointer(&mut window, cell(7, 7), PointerAction::Moved, Mods::empty());
    expect(&mut window, "^[[<0;5;3M^[[<0;5;3m^[[<18;1;1M^[[<18;1;1m");
}

#[test]
fn clicks_are_reported_in_the_x10_format() {
    let mut window = program("\\033[?1000h");
    click(&mut window, cell(4, 2), MouseButton::Middle, Mods::empty());
    // Button 1 (middle) at column 5, row 3, each plus 32; the release is
    // button 3.
    expect(&mut window, "^[[M!%#^[[M#%#");
}

#[test]
fn drags_are_reported_in_button_event_mode() {
    let mut window = program("\\033[?1002h\\033[?1006h");
    pointer(&mut window, cell(1, 1), PointerAction::Moved, Mods::empty());
    pointer(
        &mut window,
        cell(1, 1),
        PointerAction::Pressed(MouseButton::Left),
        Mods::empty(),
    );
    pointer(&mut window, cell(2, 1), PointerAction::Moved, Mods::empty());
    pointer(
        &mut window,
        cell(2, 1),
        PointerAction::Released(MouseButton::Left),
        Mods::empty(),
    );
    pointer(&mut window, cell(3, 1), PointerAction::Moved, Mods::empty());
    expect(&mut window, "^[[<0;2;2M^[[<32;3;2M^[[<0;3;2m");
}

#[test]
fn every_motion_is_reported_in_any_event_mode() {
    let mut window = program("\\033[?1003h\\033[?1006h");
    pointer(&mut window, cell(5, 6), PointerAction::Moved, Mods::empty());
    expect(&mut window, "^[[<35;6;7M");
}

#[test]
fn the_wheel_is_reported_as_buttons_4_and_5() {
    let mut window = program("\\033[?1000h\\033[?1006h");
    // One notch scrolls three lines.
    wheel(&mut window, cell(0, 0), 1.0);
    wheel(&mut window, cell(0, 0), -1.0);
    expect(
        &mut window,
        "^[[<64;1;1M^[[<64;1;1M^[[<64;1;1M^[[<65;1;1M^[[<65;1;1M^[[<65;1;1M",
    );
}

#[test]
fn shift_bypasses_mouse_tracking_unless_the_program_captures_it() {
    let mut window = program("\\033[?1000h\\033[?1006h");
    click(&mut window, cell(0, 0), MouseButton::Left, Mods::SHIFT);
    key(&mut window, typing("z").remove(0));
    expect(&mut window, "z");

    let mut window = program("\\033[?1000h\\033[?1006h\\033[>1s");
    click(&mut window, cell(0, 0), MouseButton::Left, Mods::SHIFT);
    expect(&mut window, "^[[<4;1;1M^[[<4;1;1m");
}

#[test]
fn nothing_is_reported_without_mouse_tracking() {
    let mut window = program("");
    click(&mut window, cell(0, 0), MouseButton::Left, Mods::empty());
    pointer(&mut window, cell(3, 3), PointerAction::Moved, Mods::empty());
    key(&mut window, typing("z").remove(0));
    expect(&mut window, "z");
}

#[test]
fn the_wheel_sends_arrow_keys_to_full_screen_programs() {
    // The alternate screen, no mouse tracking: alternate scroll mode.
    let mut window = program("\\033[?1049h");
    wheel(&mut window, cell(0, 0), 1.0);
    wheel(&mut window, cell(0, 0), -1.0);
    expect(&mut window, "^[[A^[[A^[[A^[[B^[[B^[[B");

    let mut window = program("\\033[?1049h\\033[?1h");
    wheel(&mut window, cell(0, 0), -1.0);
    expect(&mut window, "^[OB^[OB^[OB");

    let mut window = program("\\033[?1049h\\033[?1007l");
    wheel(&mut window, cell(0, 0), -1.0);
    key(&mut window, typing("z").remove(0));
    expect(&mut window, "z");
}

#[test]
fn the_wheel_scrolls_back_through_the_scrollback() {
    let mut window = Window::open(640, 400);
    window.wait_for_prompt();
    window.type_text("seq 200\r");
    window.wait_for_text("\n200\n");
    assert!(!window.connection().scrolled_back());
    window.pump(Duration::from_millis(100));
    let live = window.surface.screen.clone();

    wheel(&mut window, cell(0, 0), 2.0);
    assert!(window.connection().scrolled_back());
    assert_ne!(window.surface.screen, live, "the scrollback is drawn");
    // Touchpads scroll by pixels.
    let size = renderer().cell_size();
    pointer(
        &mut window,
        cell(0, 0),
        PointerAction::Scrolled(ScrollDelta::Pixels {
            x: 0.0,
            y: -f64::from(size.height) * 100.0,
        }),
        Mods::empty(),
    );
    assert!(!window.connection().scrolled_back());

    // Typing goes back to the live screen.
    wheel(&mut window, cell(0, 0), 1.0);
    assert!(window.connection().scrolled_back());
    window.type_text("x");
    assert!(!window.connection().scrolled_back());
    window.wait_for_text("$ x");
}
