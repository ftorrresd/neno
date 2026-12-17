//! Keystrokes from winit become the bytes a Session receives: translated
//! by `Keyboard` and encoded by libghostty-vt's key encoder, which follows
//! the terminal's modes (cursor keys, kitty keyboard protocol, ...).

use neno_platform::Keyboard;
use neno_vt::{Key, KeyEncoder, Mods, Terminal};
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{
    Key as Logical, KeyCode, KeyLocation, ModifiersState, NamedKey, PhysicalKey,
};

fn event(code: KeyCode, logical: Logical, text: Option<&str>, unmodified: Logical) -> KeyEvent {
    KeyEvent {
        physical_key: PhysicalKey::Code(code),
        logical_key: logical,
        text: text.map(Into::into),
        location: KeyLocation::Standard,
        state: ElementState::Pressed,
        repeat: false,
        text_with_all_modifiers: text.map(Into::into),
        key_without_modifiers: unmodified,
    }
}

fn ch(s: &str) -> Logical {
    Logical::Character(s.into())
}

fn letter(code: KeyCode, s: &str) -> KeyEvent {
    event(code, ch(s), Some(s), ch(&s.to_lowercase()))
}

fn named(code: KeyCode, key: NamedKey) -> KeyEvent {
    event(code, Logical::Named(key), None, Logical::Named(key))
}

fn released(mut e: KeyEvent) -> KeyEvent {
    e.state = ElementState::Released;
    e
}

struct Typist {
    keyboard: Keyboard,
    encoder: KeyEncoder,
    terminal: Terminal,
}

impl Typist {
    fn new() -> Typist {
        Typist {
            keyboard: Keyboard::new(),
            encoder: KeyEncoder::new().unwrap(),
            terminal: Terminal::new(80, 24).unwrap(),
        }
    }

    fn mods(&mut self, state: ModifiersState) {
        self.keyboard.modifiers_changed(state);
    }

    fn bytes(&mut self, e: &KeyEvent) -> Vec<u8> {
        let key = self.keyboard.key(e);
        self.encoder.sync(&self.terminal);
        let mut out = Vec::new();
        self.encoder.encode(&key, &mut out).unwrap();
        out
    }
}

#[test]
fn printable_keys_send_their_text() {
    let mut t = Typist::new();
    assert_eq!(t.bytes(&letter(KeyCode::KeyA, "a")), b"a");
    t.mods(ModifiersState::SHIFT);
    assert_eq!(t.bytes(&letter(KeyCode::KeyA, "A")), b"A");
    t.mods(ModifiersState::empty());
    assert_eq!(
        t.bytes(&event(KeyCode::KeyE, ch("é"), Some("é"), ch("e"))),
        "é".as_bytes()
    );
    assert_eq!(
        t.bytes(&event(KeyCode::Space, ch(" "), Some(" "), ch(" "))),
        b" "
    );
}

#[test]
fn control_and_alt_combinations() {
    let mut t = Typist::new();
    t.mods(ModifiersState::CONTROL);
    // winit gives the text without Ctrl applied; the encoder applies it.
    assert_eq!(t.bytes(&letter(KeyCode::KeyC, "c")), [0x03]);
    t.mods(ModifiersState::ALT);
    assert_eq!(t.bytes(&letter(KeyCode::KeyX, "x")), b"\x1bx");
}

#[test]
fn named_keys_send_their_sequences() {
    let mut t = Typist::new();
    // winit reports text "\r" for Enter: control characters are not text.
    let mut enter = named(KeyCode::Enter, NamedKey::Enter);
    enter.text = Some("\r".into());
    assert_eq!(t.bytes(&enter), b"\r");
    assert_eq!(t.bytes(&named(KeyCode::Escape, NamedKey::Escape)), b"\x1b");
    assert_eq!(
        t.bytes(&named(KeyCode::Backspace, NamedKey::Backspace)),
        [0x7f]
    );
    assert_eq!(
        t.bytes(&named(KeyCode::ArrowUp, NamedKey::ArrowUp)),
        b"\x1b[A"
    );
    assert_eq!(t.bytes(&named(KeyCode::F1, NamedKey::F1)), b"\x1bOP");
    t.mods(ModifiersState::CONTROL);
    assert_eq!(
        t.bytes(&named(KeyCode::ArrowLeft, NamedKey::ArrowLeft)),
        b"\x1b[1;5D"
    );
}

#[test]
fn cursor_keys_follow_the_terminal_mode() {
    let mut t = Typist::new();
    t.terminal.write(b"\x1b[?1h");
    assert_eq!(
        t.bytes(&named(KeyCode::ArrowUp, NamedKey::ArrowUp)),
        b"\x1bOA"
    );
}

#[test]
fn the_kitty_keyboard_protocol_is_followed() {
    let mut t = Typist::new();
    t.terminal.write(b"\x1b[>1u");
    assert_eq!(
        t.bytes(&named(KeyCode::Escape, NamedKey::Escape)),
        b"\x1b[27u"
    );
}

#[test]
fn numpad_navigation_keys_with_num_lock_off() {
    let mut t = Typist::new();
    let mut up = event(
        KeyCode::Numpad8,
        Logical::Named(NamedKey::ArrowUp),
        None,
        Logical::Named(NamedKey::ArrowUp),
    );
    up.location = KeyLocation::Numpad;
    assert_eq!(t.keyboard.key(&up).key, Key::NumpadUp);
    assert_eq!(t.bytes(&up), b"\x1b[A");
    // With Num Lock on the same key types a digit.
    let mut eight = event(KeyCode::Numpad8, ch("8"), Some("8"), ch("8"));
    eight.location = KeyLocation::Numpad;
    assert_eq!(t.keyboard.key(&eight).key, Key::Numpad8);
    assert_eq!(t.bytes(&eight), b"8");
}

#[test]
fn releases_and_dead_keys_send_nothing() {
    let mut t = Typist::new();
    assert_eq!(t.bytes(&released(letter(KeyCode::KeyA, "a"))), b"");
    let dead = event(
        KeyCode::Quote,
        Logical::Dead(Some('´')),
        None,
        Logical::Dead(Some('´')),
    );
    assert!(t.keyboard.key(&dead).composing);
    assert_eq!(t.bytes(&dead), b"");
    // The composed character arrives on the next key.
    assert_eq!(
        t.bytes(&event(KeyCode::KeyE, ch("é"), Some("é"), ch("e"))),
        "é".as_bytes()
    );
}

#[test]
fn repeats_are_reported_as_repeats() {
    let mut t = Typist::new();
    let mut e = letter(KeyCode::KeyA, "a");
    e.repeat = true;
    assert_eq!(t.keyboard.key(&e).action, neno_vt::KeyAction::Repeat);
    assert_eq!(t.bytes(&e), b"a");
}

#[test]
fn the_side_of_a_modifier_is_tracked_from_its_key() {
    let mut t = Typist::new();
    let shift_right = || {
        let mut e = named(KeyCode::ShiftRight, NamedKey::Shift);
        e.location = KeyLocation::Right;
        e
    };
    t.keyboard.key(&shift_right());
    t.mods(ModifiersState::SHIFT);
    let key = t.keyboard.key(&letter(KeyCode::KeyA, "A"));
    assert!(
        key.mods.contains(Mods::SHIFT | Mods::SHIFT_RIGHT),
        "{:?}",
        key.mods
    );
    // Shift made the text, so the encoder must not apply it again.
    assert!(key.consumed_mods.contains(Mods::SHIFT));
    assert_eq!(key.unshifted, Some('a'));

    t.keyboard.key(&released(shift_right()));
    t.mods(ModifiersState::empty());
    let key = t.keyboard.key(&letter(KeyCode::KeyA, "a"));
    assert!(key.mods.is_empty(), "{:?}", key.mods);

    // Losing focus forgets keys held down.
    t.keyboard.key(&shift_right());
    t.keyboard.focus_lost();
    t.mods(ModifiersState::SHIFT);
    let key = t.keyboard.key(&letter(KeyCode::KeyA, "A"));
    assert!(!key.mods.contains(Mods::SHIFT_RIGHT));
}

#[test]
fn caps_lock_toggles_on_each_press() {
    let mut t = Typist::new();
    let caps = named(KeyCode::CapsLock, NamedKey::CapsLock);
    t.keyboard.key(&caps);
    t.keyboard.key(&released(caps.clone()));
    assert!(
        t.keyboard
            .key(&letter(KeyCode::KeyA, "A"))
            .mods
            .contains(Mods::CAPS_LOCK)
    );
    t.keyboard.key(&caps);
    assert!(
        !t.keyboard
            .key(&letter(KeyCode::KeyA, "a"))
            .mods
            .contains(Mods::CAPS_LOCK)
    );
}
