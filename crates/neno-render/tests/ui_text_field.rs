//! The widget kit's text field, driven by synthetic key and text events the
//! way the platform layer delivers them: typed text, IME preedit and
//! commit, and the editing keys.

use neno_commands::{Key, Modifiers, NamedKey};
use neno_render::ui::{FieldOutcome, KeyInput, TextField};

fn named(key: NamedKey) -> KeyInput {
    KeyInput::key(Modifiers::NONE, Key::Named(key))
}

fn ctrl(key: NamedKey) -> KeyInput {
    KeyInput::key(Modifiers::CTRL, Key::Named(key))
}

fn type_text(field: &mut TextField, text: &str) {
    for c in text.chars() {
        field.key(&KeyInput::typed(c));
    }
}

#[test]
fn typed_characters_are_inserted_at_the_caret() {
    let mut field = TextField::new();
    type_text(&mut field, "helo");
    field.key(&named(NamedKey::Left));
    assert_eq!(field.key(&KeyInput::typed('l')), FieldOutcome::Edited);
    assert_eq!(field.text(), "hello");
    assert_eq!(field.caret(), 4);
}

#[test]
fn editing_keys_move_and_delete_by_grapheme() {
    let mut field = TextField::new();
    // "e" + combining acute is one grapheme of two chars.
    field.insert_text("cafe\u{301}!");
    field.key(&named(NamedKey::Left));
    field.key(&named(NamedKey::Left));
    assert_eq!(field.caret(), 3);
    field.key(&named(NamedKey::Delete));
    assert_eq!(field.text(), "caf!");
    field.key(&named(NamedKey::Home));
    assert_eq!(
        field.key(&named(NamedKey::Backspace)),
        FieldOutcome::Ignored
    );
    field.key(&named(NamedKey::End));
    field.key(&named(NamedKey::Backspace));
    assert_eq!(field.text(), "caf");
}

#[test]
fn ctrl_arrows_and_ctrl_backspace_work_by_word() {
    let mut field = TextField::new();
    field.insert_text("ssh  user@devbox -p 22");
    field.key(&ctrl(NamedKey::Left));
    assert_eq!(&field.text()[field.caret()..], "22");
    field.key(&ctrl(NamedKey::Left));
    field.key(&ctrl(NamedKey::Left));
    assert_eq!(&field.text()[field.caret()..], "devbox -p 22");
    field.key(&ctrl(NamedKey::Right));
    assert_eq!(&field.text()[field.caret()..], " -p 22");
    field.key(&ctrl(NamedKey::Backspace));
    assert_eq!(field.text(), "ssh  user@ -p 22");
    field.key(&ctrl(NamedKey::Delete));
    assert_eq!(field.text(), "ssh  user@ 22");
}

#[test]
fn keys_with_ctrl_or_alt_insert_nothing() {
    let mut field = TextField::new();
    let ctrl_a = KeyInput::key(Modifiers::CTRL, Key::Char('a'));
    assert_eq!(field.key(&ctrl_a), FieldOutcome::Ignored);
    assert_eq!(field.key(&named(NamedKey::Enter)), FieldOutcome::Ignored);
    assert_eq!(field.key(&named(NamedKey::Escape)), FieldOutcome::Ignored);
    assert_eq!(field.text(), "");
}

#[test]
fn control_characters_and_newlines_never_get_in() {
    let mut field = TextField::new();
    field.insert_text("one\ntwo\r\tthree\u{1b}[31m\u{7f}\u{9b}");
    assert_eq!(field.text(), "one two  three[31m");
}

#[test]
fn ime_preedit_is_shown_but_only_a_commit_changes_the_text() {
    let mut field = TextField::new();
    field.insert_text("a");
    field.set_preedit("にほ", Some((0, 6)));
    assert_eq!(field.preedit(), "にほ");
    assert_eq!(field.text(), "a");
    field.insert_text("日本");
    assert_eq!(field.preedit(), "");
    assert_eq!(field.text(), "a日本");
}

#[test]
fn a_prefilled_field_puts_the_caret_at_the_end() {
    let mut field = TextField::new();
    field.set_text("build-server");
    assert_eq!(field.caret(), "build-server".len());
    field.key(&KeyInput::typed('2'));
    assert_eq!(field.text(), "build-server2");
}

#[test]
fn a_password_field_never_shows_its_text_in_debug_output() {
    let mut field = TextField::secret();
    type_text(&mut field, "hunter2");
    assert!(field.is_secret());
    let debug = format!("{field:?}");
    assert!(!debug.contains("hunter2"), "{debug}");
    assert!(!debug.contains("hunter"), "{debug}");
    assert_eq!(field.text(), "hunter2");
    let taken = field.take_text();
    assert_eq!(taken.as_str(), "hunter2");
    assert_eq!(field.text(), "");
}

#[test]
fn a_password_field_ignores_preedit_and_moves_by_whole_text() {
    let mut field = TextField::secret();
    field.insert_text("correct horse battery");
    field.set_preedit("x", None);
    assert_eq!(field.preedit(), "");
    // Word movement would reveal where the spaces are.
    field.key(&ctrl(NamedKey::Left));
    assert_eq!(field.caret(), 0);
    field.key(&named(NamedKey::End));
    field.key(&ctrl(NamedKey::Backspace));
    assert_eq!(field.text(), "");
}

#[test]
fn a_very_long_paste_is_cut_at_the_limit() {
    let mut field = TextField::new();
    field.insert_text(&"é".repeat(10_000));
    assert_eq!(field.text().chars().count(), TextField::MAX_CHARS);
}
