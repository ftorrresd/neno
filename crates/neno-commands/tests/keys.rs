//! Key combinations: the strings users write in the `[keys]` table, and the
//! key events the platform layer hands over.

use neno_commands::{Key, KeyCombo, KeyEvent, KeyParseError, Modifiers, NamedKey};

fn combo(s: &str) -> KeyCombo {
    s.parse()
        .unwrap_or_else(|e| panic!("{s:?} should parse: {e}"))
}

#[test]
fn ctrl_shift_p_parses_to_the_key_that_types_p_with_ctrl_and_shift() {
    assert_eq!(
        combo("Ctrl+Shift+P"),
        KeyCombo::new(Modifiers::CTRL | Modifiers::SHIFT, Key::Char('p'))
    );
}

#[test]
fn names_are_case_insensitive_and_have_one_display_form() {
    for written in [
        "ctrl+shift+p",
        "CTRL+SHIFT+P",
        "Control+Shift+p",
        "Shift+Ctrl+P",
    ] {
        assert_eq!(combo(written).to_string(), "Ctrl+Shift+P", "{written:?}");
    }
    assert_eq!(combo("ctrl+pagedown").to_string(), "Ctrl+PageDown");
    assert_eq!(combo("Ctrl+PgUp").to_string(), "Ctrl+PageUp");
    assert_eq!(combo("alt+f4").to_string(), "Alt+F4");
    assert_eq!(
        combo("Super+Alt+Shift+Ctrl+X").to_string(),
        "Ctrl+Alt+Shift+Super+X"
    );
    assert_eq!(combo("Meta+Enter").to_string(), "Super+Enter");
    assert_eq!(combo("Esc").to_string(), "Escape");
    assert_eq!(combo("ctrl+shift+space").to_string(), "Ctrl+Shift+Space");
}

#[test]
fn named_keys_and_symbols_parse() {
    assert_eq!(
        combo("Ctrl+PageUp"),
        KeyCombo::new(Modifiers::CTRL, Key::Named(NamedKey::PageUp))
    );
    assert_eq!(
        combo("F12"),
        KeyCombo::new(Modifiers::NONE, Key::Named(NamedKey::F(12)))
    );
    assert_eq!(combo("Ctrl+Shift+1").key(), Key::Char('1'));
    assert_eq!(combo("Ctrl+,").key(), Key::Char(','));
    assert_eq!(combo("Ctrl+Shift+é").to_string(), "Ctrl+Shift+É");
}

#[test]
fn the_plus_key_is_written_plus_or_as_a_final_plus_sign() {
    let ctrl_plus = KeyCombo::new(Modifiers::CTRL, Key::Char('+'));
    assert_eq!(combo("Ctrl+Plus"), ctrl_plus);
    assert_eq!(combo("Ctrl++"), ctrl_plus);
    assert_eq!(ctrl_plus.to_string(), "Ctrl+Plus");
    assert_eq!(
        combo("Ctrl+Plus").to_string().parse::<KeyCombo>(),
        Ok(ctrl_plus)
    );
}

#[test]
fn malformed_key_strings_are_rejected_with_the_reason() {
    let cases = [
        ("", KeyParseError::Empty),
        ("   ", KeyParseError::Empty),
        ("Ctrl+K Ctrl+S", KeyParseError::Chord),
        ("Ctrl+K+S", KeyParseError::Chord),
        ("Ctrl+Shift", KeyParseError::NoKey),
        ("Ctrl+", KeyParseError::EmptyPart),
        ("Ctrl++P", KeyParseError::EmptyPart),
        (
            "Ctrl+Ctrl+P",
            KeyParseError::RepeatedModifier("Ctrl".into()),
        ),
        ("P+Ctrl", KeyParseError::ModifierAfterKey("Ctrl".into())),
        ("Ctrl+Foo", KeyParseError::UnknownKey("Foo".into())),
        ("Hyper+P", KeyParseError::UnknownKey("Hyper".into())),
        ("F0", KeyParseError::UnknownKey("F0".into())),
        ("F25", KeyParseError::UnknownKey("F25".into())),
    ];
    for (written, expected) in cases {
        assert_eq!(written.parse::<KeyCombo>(), Err(expected), "{written:?}");
    }
}

#[test]
fn a_key_event_matches_the_combination_for_the_character_its_key_types() {
    let ctrl_shift_p = combo("Ctrl+Shift+P");
    let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
    // winit may report the letter in either case; both are the P key.
    assert!(ctrl_shift_p.matches(&KeyEvent::new(ctrl_shift, Key::Char('p'))));
    assert!(ctrl_shift_p.matches(&KeyEvent::new(ctrl_shift, Key::Char('P'))));
    // Modifiers must be exactly the ones written.
    assert!(!ctrl_shift_p.matches(&KeyEvent::new(Modifiers::CTRL, Key::Char('p'))));
    assert!(!ctrl_shift_p.matches(&KeyEvent::new(ctrl_shift | Modifiers::ALT, Key::Char('p'))));
    // Another key is another combination.
    assert!(!ctrl_shift_p.matches(&KeyEvent::new(ctrl_shift, Key::Char('o'))));
}

#[test]
fn a_space_character_event_matches_the_space_key() {
    let event = KeyEvent::new(Modifiers::CTRL | Modifiers::SHIFT, Key::Char(' '));
    assert!(combo("Ctrl+Shift+Space").matches(&event));
}

#[test]
fn spaces_around_plus_signs_are_allowed() {
    assert_eq!(combo("Ctrl + Shift + P"), combo("Ctrl+Shift+P"));
    assert_eq!(combo(" Ctrl +Plus "), combo("Ctrl+Plus"));
    assert_eq!(
        "Ctrl + K Ctrl + S".parse::<KeyCombo>(),
        Err(KeyParseError::Chord)
    );
}
