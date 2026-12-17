//! Key events as the platform layer reports them, for typing into a window
//! without a keyboard.

use neno_vt::{Key, KeyAction, KeyEvent, Mods};

const LETTERS: [Key; 26] = [
    Key::A,
    Key::B,
    Key::C,
    Key::D,
    Key::E,
    Key::F,
    Key::G,
    Key::H,
    Key::I,
    Key::J,
    Key::K,
    Key::L,
    Key::M,
    Key::N,
    Key::O,
    Key::P,
    Key::Q,
    Key::R,
    Key::S,
    Key::T,
    Key::U,
    Key::V,
    Key::W,
    Key::X,
    Key::Y,
    Key::Z,
];

const DIGITS: [Key; 10] = [
    Key::Digit0,
    Key::Digit1,
    Key::Digit2,
    Key::Digit3,
    Key::Digit4,
    Key::Digit5,
    Key::Digit6,
    Key::Digit7,
    Key::Digit8,
    Key::Digit9,
];

/// A key press with no modifiers.
pub fn press(key: Key, text: &str, unshifted: Option<char>) -> KeyEvent {
    KeyEvent {
        action: KeyAction::Press,
        key,
        mods: Mods::empty(),
        consumed_mods: Mods::empty(),
        composing: false,
        text: text.to_owned(),
        unshifted,
    }
}

/// Ctrl and a letter.
pub fn ctrl(letter: char) -> KeyEvent {
    let mut event = press(
        LETTERS[usize::from(letter as u8 - b'a')],
        &letter.to_string(),
        Some(letter),
    );
    event.mods = Mods::CTRL;
    event
}

/// The key presses that type `text` on a US keyboard; `\r` is Enter.
pub fn typing(text: &str) -> Vec<KeyEvent> {
    text.chars()
        .map(|c| match c {
            '\r' => press(Key::Enter, "", None),
            ' ' => press(Key::Space, " ", Some(' ')),
            'a'..='z' => press(
                LETTERS[usize::from(c as u8 - b'a')],
                &c.to_string(),
                Some(c),
            ),
            'A'..='Z' => {
                let lower = c.to_ascii_lowercase();
                let mut event = press(
                    LETTERS[usize::from(lower as u8 - b'a')],
                    &c.to_string(),
                    Some(lower),
                );
                event.mods = Mods::SHIFT;
                event.consumed_mods = Mods::SHIFT;
                event
            }
            '0'..='9' => press(DIGITS[usize::from(c as u8 - b'0')], &c.to_string(), Some(c)),
            // Symbols: the text is what counts in legacy encoding.
            _ => press(Key::Unidentified, &c.to_string(), None),
        })
        .collect()
}

/// Ctrl+Shift and a letter, as the platform layer reports it: winit's
/// text leaves Ctrl out, so the key types the capital letter, with Shift
/// used up.
pub fn ctrl_shift(letter: char) -> KeyEvent {
    let mut event = press(
        LETTERS[usize::from(letter as u8 - b'a')],
        &letter.to_ascii_uppercase().to_string(),
        Some(letter),
    );
    event.mods = Mods::CTRL | Mods::SHIFT;
    event.consumed_mods = Mods::SHIFT;
    event
}

/// The release of a key pressed with `press`.
pub fn release(press: &KeyEvent) -> KeyEvent {
    KeyEvent {
        action: KeyAction::Release,
        text: String::new(),
        ..press.clone()
    }
}
