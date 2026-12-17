//! Modal dialogs driven by synthetic keys: focus moves with Tab and the
//! arrow keys, Enter presses the default (or focused) button, Escape the
//! cancel button, and typing goes into the focused field.

use neno_commands::{Key, Modifiers, NamedKey};
use neno_render::ui::{
    Dialog, DialogButton, DialogField, DialogFocus, DialogOutcome, KeyInput, TextField,
};

fn named(key: NamedKey) -> KeyInput {
    KeyInput::key(Modifiers::NONE, Key::Named(key))
}

fn shift_tab() -> KeyInput {
    KeyInput::key(Modifiers::SHIFT, Key::Named(NamedKey::Tab))
}

fn type_text(dialog: &mut Dialog, text: &str) {
    for c in text.chars() {
        dialog.key(&KeyInput::typed(c));
    }
}

fn password_dialog() -> Dialog {
    Dialog::new("Password for neno-test@devbox")
        .with_body("neno-test@devbox asks for a password.")
        .with_field(DialogField::new("Password", TextField::secret()))
        .with_button(DialogButton::new("cancel", "Cancel").as_cancel())
        .with_button(DialogButton::new("log-in", "Log in").as_default())
}

#[test]
fn typing_fills_the_first_field_and_enter_presses_the_default_button() {
    let mut dialog = password_dialog();
    assert_eq!(dialog.focus(), Some(DialogFocus::Field(0)));
    type_text(&mut dialog, "hunter2");
    assert_eq!(dialog.field_text(0), Some("hunter2"));
    assert_eq!(
        dialog.key(&named(NamedKey::Enter)),
        DialogOutcome::Pressed("log-in")
    );
    assert_eq!(dialog.take_field_text(0).unwrap().as_str(), "hunter2");
    assert_eq!(dialog.field_text(0), Some(""));
}

#[test]
fn escape_presses_the_cancel_button_or_cancels() {
    let mut dialog = password_dialog();
    assert_eq!(
        dialog.key(&named(NamedKey::Escape)),
        DialogOutcome::Pressed("cancel")
    );

    let mut plain = Dialog::new("Note").with_button(DialogButton::new("ok", "OK").as_default());
    assert_eq!(
        plain.key(&named(NamedKey::Escape)),
        DialogOutcome::Cancelled
    );
}

#[test]
fn tab_and_shift_tab_cycle_through_fields_and_buttons() {
    let mut dialog = Dialog::new("Keyboard-interactive")
        .with_field(DialogField::new("Password:", TextField::secret()))
        .with_field(DialogField::new("Verification code:", TextField::new()))
        .with_button(DialogButton::new("cancel", "Cancel").as_cancel())
        .with_button(DialogButton::new("ok", "Continue").as_default());
    let tab = named(NamedKey::Tab);
    let mut seen = vec![dialog.focus()];
    for _ in 0..4 {
        dialog.key(&tab);
        seen.push(dialog.focus());
    }
    assert_eq!(
        seen,
        [
            Some(DialogFocus::Field(0)),
            Some(DialogFocus::Field(1)),
            Some(DialogFocus::Button(0)),
            Some(DialogFocus::Button(1)),
            Some(DialogFocus::Field(0)),
        ]
    );
    dialog.key(&shift_tab());
    assert_eq!(dialog.focus(), Some(DialogFocus::Button(1)));
    type_text(&mut dialog, "x");
    assert_eq!(
        dialog.field_text(0),
        Some(""),
        "a focused button takes no text"
    );
}

#[test]
fn a_focused_button_is_pressed_by_enter_or_space() {
    let mut dialog = password_dialog();
    dialog.key(&named(NamedKey::Tab));
    assert_eq!(dialog.focus(), Some(DialogFocus::Button(0)));
    assert_eq!(
        dialog.key(&named(NamedKey::Enter)),
        DialogOutcome::Pressed("cancel")
    );
    assert_eq!(
        dialog.key(&KeyInput::typed(' ')),
        DialogOutcome::Pressed("cancel")
    );
    // Left and Right move between buttons.
    dialog.key(&named(NamedKey::Right));
    assert_eq!(dialog.focus(), Some(DialogFocus::Button(1)));
    dialog.key(&named(NamedKey::Right));
    assert_eq!(dialog.focus(), Some(DialogFocus::Button(1)));
    dialog.key(&named(NamedKey::Left));
    assert_eq!(dialog.focus(), Some(DialogFocus::Button(0)));
}

#[test]
fn without_fields_focus_starts_on_the_default_button() {
    let mut dialog = Dialog::new("New host key")
        .with_body("SHA256:2b3VvBZtV1Hb8Yo3rYTrR2NkaW5nLWEta2V5LWZvci10ZXN0cw")
        .with_button(DialogButton::new("cancel", "Cancel").as_cancel())
        .with_button(DialogButton::new("accept", "Accept and connect").as_default());
    assert_eq!(dialog.focus(), Some(DialogFocus::Button(1)));
    assert_eq!(dialog.key(&KeyInput::typed('y')), DialogOutcome::None);
    assert_eq!(
        dialog.key(&named(NamedKey::Enter)),
        DialogOutcome::Pressed("accept")
    );
}

#[test]
fn disabled_buttons_are_skipped_and_never_pressed() {
    let mut dialog = Dialog::new("Add host")
        .with_field(DialogField::new("Address", TextField::new()))
        .with_button(DialogButton::new("cancel", "Cancel").as_cancel())
        .with_button(DialogButton::new("add", "Add").as_default().enabled(false));
    assert_eq!(dialog.key(&named(NamedKey::Enter)), DialogOutcome::None);
    dialog.key(&named(NamedKey::Tab));
    dialog.key(&named(NamedKey::Tab));
    assert_eq!(
        dialog.focus(),
        Some(DialogFocus::Field(0)),
        "Add is skipped"
    );
    dialog.set_button_enabled("add", true);
    type_text(&mut dialog, "devbox");
    assert_eq!(
        dialog.key(&named(NamedKey::Enter)),
        DialogOutcome::Pressed("add")
    );
}

#[test]
fn committed_ime_text_and_preedit_go_to_the_focused_field() {
    let mut dialog = Dialog::new("Rename session")
        .with_field(DialogField::new("Name", TextField::new()))
        .with_button(DialogButton::new("ok", "Rename").as_default());
    dialog.set_preedit("にほ", None);
    assert_eq!(dialog.field(0).unwrap().preedit(), "にほ");
    assert!(dialog.insert_text("日本"));
    assert_eq!(dialog.field_text(0), Some("日本"));
    dialog.key(&named(NamedKey::Tab));
    assert!(!dialog.insert_text("x"), "a button has focus");
}

#[test]
fn an_error_line_can_be_shown_and_cleared() {
    let mut dialog = password_dialog();
    dialog.set_error(Some("Wrong password. Try again.".to_owned()));
    assert_eq!(dialog.error(), Some("Wrong password. Try again."));
    dialog.set_error(None);
    assert_eq!(dialog.error(), None);
}

#[test]
fn a_password_dialog_never_shows_the_password_in_debug_output() {
    let mut dialog = password_dialog();
    type_text(&mut dialog, "hunter2");
    let debug = format!("{dialog:?}");
    assert!(!debug.contains("hunter2"), "{debug}");
}
