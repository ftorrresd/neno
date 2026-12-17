//! Key events become the bytes a program expects, following the modes the
//! program set on the terminal (cursor key mode, keypad mode, the Kitty
//! keyboard protocol).

use neno_vt::{Key, KeyAction, KeyEncoder, KeyEvent, Mods, Terminal};

fn press(key: Key, mods: Mods, text: &str, unshifted: Option<char>) -> KeyEvent {
    KeyEvent {
        action: KeyAction::Press,
        key,
        mods,
        consumed_mods: Mods::empty(),
        composing: false,
        text: text.to_owned(),
        unshifted,
    }
}

fn encode(encoder: &mut KeyEncoder, event: &KeyEvent) -> Vec<u8> {
    let mut out = Vec::new();
    encoder.encode(event, &mut out).expect("encode");
    out
}

#[test]
fn printable_keys_send_their_text() {
    let mut encoder = KeyEncoder::new().unwrap();

    assert_eq!(
        encode(&mut encoder, &press(Key::A, Mods::empty(), "a", Some('a'))),
        b"a"
    );
    let mut shifted = press(Key::A, Mods::SHIFT, "A", Some('a'));
    shifted.consumed_mods = Mods::SHIFT;
    assert_eq!(encode(&mut encoder, &shifted), b"A");
    assert_eq!(
        encode(&mut encoder, &press(Key::E, Mods::empty(), "é", Some('e'))),
        "é".as_bytes()
    );
}

#[test]
fn control_keys_send_c0_bytes() {
    let mut encoder = KeyEncoder::new().unwrap();

    assert_eq!(
        encode(&mut encoder, &press(Key::C, Mods::CTRL, "c", Some('c'))),
        b"\x03"
    );
    assert_eq!(
        encode(&mut encoder, &press(Key::Enter, Mods::empty(), "", None)),
        b"\r"
    );
    assert_eq!(
        encode(
            &mut encoder,
            &press(Key::Backspace, Mods::empty(), "", None)
        ),
        b"\x7f"
    );
    assert_eq!(
        encode(&mut encoder, &press(Key::Escape, Mods::empty(), "", None)),
        b"\x1b"
    );
    assert_eq!(
        encode(&mut encoder, &press(Key::Tab, Mods::empty(), "", None)),
        b"\t"
    );
}

#[test]
fn function_and_cursor_keys_send_escape_sequences() {
    let mut encoder = KeyEncoder::new().unwrap();

    assert_eq!(
        encode(&mut encoder, &press(Key::ArrowUp, Mods::empty(), "", None)),
        b"\x1b[A"
    );
    assert_eq!(
        encode(&mut encoder, &press(Key::ArrowLeft, Mods::CTRL, "", None)),
        b"\x1b[1;5D"
    );
    assert_eq!(
        encode(&mut encoder, &press(Key::F1, Mods::empty(), "", None)),
        b"\x1bOP"
    );
    assert_eq!(
        encode(&mut encoder, &press(Key::Delete, Mods::empty(), "", None)),
        b"\x1b[3~"
    );
}

#[test]
fn the_encoder_follows_the_cursor_key_mode_a_program_sets() {
    let mut terminal = Terminal::new(80, 24).unwrap();
    let mut encoder = KeyEncoder::new().unwrap();
    let up = press(Key::ArrowUp, Mods::empty(), "", None);

    // DECCKM on (application cursor keys), as vim and less set it.
    terminal.write(b"\x1b[?1h");
    encoder.sync(&terminal);
    assert_eq!(encode(&mut encoder, &up), b"\x1bOA");

    terminal.write(b"\x1b[?1l");
    encoder.sync(&terminal);
    assert_eq!(encode(&mut encoder, &up), b"\x1b[A");
}

#[test]
fn the_encoder_follows_the_kitty_keyboard_protocol_a_program_enables() {
    let mut terminal = Terminal::new(80, 24).unwrap();
    let mut encoder = KeyEncoder::new().unwrap();
    let escape = press(Key::Escape, Mods::empty(), "", None);

    // Push "disambiguate escape codes" (flag 1).
    terminal.write(b"\x1b[>1u");
    encoder.sync(&terminal);
    assert_eq!(encode(&mut encoder, &escape), b"\x1b[27u");
}

#[test]
fn releases_and_lone_modifiers_send_nothing_in_the_legacy_encoding() {
    let mut encoder = KeyEncoder::new().unwrap();

    let mut release = press(Key::A, Mods::empty(), "a", Some('a'));
    release.action = KeyAction::Release;
    assert_eq!(encode(&mut encoder, &release), b"");
    assert_eq!(
        encode(&mut encoder, &press(Key::ShiftLeft, Mods::SHIFT, "", None)),
        b""
    );
}

#[test]
fn alt_sends_an_escape_prefix_once_synced_with_a_terminal() {
    // Mode 1036 (Alt sends ESC) is on in a fresh terminal; an encoder that
    // was never synced doesn't know that, so always sync first.
    let terminal = Terminal::new(80, 24).unwrap();
    let mut encoder = KeyEncoder::new().unwrap();
    encoder.sync(&terminal);

    assert_eq!(
        encode(&mut encoder, &press(Key::X, Mods::ALT, "x", Some('x'))),
        b"\x1bx"
    );
}
