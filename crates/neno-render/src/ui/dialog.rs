//! Modal dialogs: a title, body text, an optional detail block (a host-key
//! fingerprint, a Recipe's commands), labelled text fields, an error line
//! and a row of buttons. Keyboard focus moves with Tab, Shift+Tab and the
//! arrow keys; Enter presses the focused or default button, Escape the
//! cancel button.

use neno_commands::{Modifiers, NamedKey};
use zeroize::Zeroizing;

use super::input::KeyInput;
use super::text_field::{FieldOutcome, TextField};

/// What a button does when Enter or Escape is pressed anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonRole {
    /// Only pressed by clicking it or by Enter/Space while focused.
    Normal,
    /// Enter presses it (drawn emphasised).
    Default,
    /// Escape presses it.
    Cancel,
}

/// A dialog button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogButton {
    /// Handed back in [`DialogOutcome::Pressed`].
    pub id: &'static str,
    /// The label.
    pub label: String,
    /// Default, cancel or neither.
    pub role: ButtonRole,
    /// A disabled button can't be focused or pressed.
    pub enabled: bool,
}

impl DialogButton {
    /// An enabled button with no special role.
    pub fn new(id: &'static str, label: impl Into<String>) -> DialogButton {
        DialogButton {
            id,
            label: label.into(),
            role: ButtonRole::Normal,
            enabled: true,
        }
    }

    /// The same button, pressed by Enter.
    pub fn as_default(mut self) -> DialogButton {
        self.role = ButtonRole::Default;
        self
    }

    /// The same button, pressed by Escape.
    pub fn as_cancel(mut self) -> DialogButton {
        self.role = ButtonRole::Cancel;
        self
    }

    /// The same button, enabled or not.
    pub fn enabled(mut self, enabled: bool) -> DialogButton {
        self.enabled = enabled;
        self
    }
}

/// A labelled text field in a dialog.
#[derive(Debug)]
pub struct DialogField {
    /// The label above the field ("Password", "Verification code:").
    pub label: String,
    /// The field.
    pub field: TextField,
}

impl DialogField {
    /// A field with a label.
    pub fn new(label: impl Into<String>, field: TextField) -> DialogField {
        DialogField {
            label: label.into(),
            field,
        }
    }
}

/// Which control has keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogFocus {
    /// A field, by index.
    Field(usize),
    /// A button, by index.
    Button(usize),
}

/// What a key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogOutcome {
    /// Nothing for the Client to do (the dialog may have changed).
    None,
    /// A button was pressed.
    Pressed(&'static str),
    /// Escape, with no cancel button.
    Cancelled,
}

/// A modal dialog's state.
#[derive(Debug)]
pub struct Dialog {
    title: String,
    body: String,
    detail: Option<String>,
    fields: Vec<DialogField>,
    buttons: Vec<DialogButton>,
    error: Option<String>,
    focus: Option<DialogFocus>,
    focus_set: bool,
    pub(crate) hovered: Option<usize>,
    pub(crate) pressed: Option<usize>,
}

impl Dialog {
    /// A dialog with a title and nothing else yet.
    pub fn new(title: impl Into<String>) -> Dialog {
        Dialog {
            title: title.into(),
            body: String::new(),
            detail: None,
            fields: Vec::new(),
            buttons: Vec::new(),
            error: None,
            focus: None,
            focus_set: false,
            hovered: None,
            pressed: None,
        }
    }

    /// The same dialog with body text: paragraphs separated by `\n`,
    /// wrapped to the dialog's width.
    pub fn with_body(mut self, body: impl Into<String>) -> Dialog {
        self.body = body.into();
        self
    }

    /// The same dialog with a detail block drawn framed below the body,
    /// line by line, for fingerprints, paths and commands.
    pub fn with_detail(mut self, detail: impl Into<String>) -> Dialog {
        self.detail = Some(detail.into());
        self
    }

    /// The same dialog with another field below the others.
    pub fn with_field(mut self, field: DialogField) -> Dialog {
        self.fields.push(field);
        self.reset_focus();
        self
    }

    /// The same dialog with another button, right of the others.
    pub fn with_button(mut self, button: DialogButton) -> Dialog {
        self.buttons.push(button);
        self.reset_focus();
        self
    }

    /// The title.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The body text.
    pub fn body(&self) -> &str {
        &self.body
    }

    /// The detail block.
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    /// The fields.
    pub fn fields(&self) -> &[DialogField] {
        &self.fields
    }

    /// The buttons, left to right.
    pub fn buttons(&self) -> &[DialogButton] {
        &self.buttons
    }

    /// Field `index`.
    pub fn field(&self, index: usize) -> Option<&TextField> {
        self.fields.get(index).map(|f| &f.field)
    }

    /// Field `index`, to prefill it.
    pub fn field_mut(&mut self, index: usize) -> Option<&mut TextField> {
        self.fields.get_mut(index).map(|f| &mut f.field)
    }

    /// The text of field `index`.
    pub fn field_text(&self, index: usize) -> Option<&str> {
        self.field(index).map(TextField::text)
    }

    /// Takes the text out of field `index` (a password, say), leaving it
    /// empty. The buffer is wiped when dropped.
    pub fn take_field_text(&mut self, index: usize) -> Option<Zeroizing<String>> {
        self.field_mut(index).map(TextField::take_text)
    }

    /// The error line ("Wrong password").
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Shows an error line above the buttons, or removes it.
    pub fn set_error(&mut self, error: Option<String>) {
        self.error = error;
    }

    /// Enables or disables the button `id`. A disabled button loses focus.
    pub fn set_button_enabled(&mut self, id: &str, enabled: bool) {
        for button in &mut self.buttons {
            if button.id == id {
                button.enabled = enabled;
            }
        }
        if let Some(DialogFocus::Button(i)) = self.focus
            && !self.buttons[i].enabled
        {
            self.focus = self.focus_order().first().copied();
        }
    }

    /// Which control has keyboard focus.
    pub fn focus(&self) -> Option<DialogFocus> {
        self.focus
    }

    /// Moves keyboard focus (a click on a field, say). Ignored for a
    /// disabled button or an index out of range.
    pub fn set_focus(&mut self, focus: DialogFocus) {
        if self.focus_order().contains(&focus) {
            self.focus = Some(focus);
            self.focus_set = true;
        }
    }

    /// The focused field, which gets typed text and the IME.
    pub fn focused_field(&self) -> Option<&TextField> {
        match self.focus {
            Some(DialogFocus::Field(i)) => self.field(i),
            _ => None,
        }
    }

    fn focused_field_mut(&mut self) -> Option<&mut TextField> {
        match self.focus {
            Some(DialogFocus::Field(i)) => self.field_mut(i),
            _ => None,
        }
    }

    /// Handles a key press.
    pub fn key(&mut self, input: &KeyInput) -> DialogOutcome {
        if let Some((modifiers, key)) = input.named() {
            match (modifiers, key) {
                (Modifiers::NONE, NamedKey::Tab) => {
                    self.cycle(1);
                    return DialogOutcome::None;
                }
                (Modifiers::SHIFT, NamedKey::Tab) => {
                    self.cycle(-1);
                    return DialogOutcome::None;
                }
                (Modifiers::NONE, NamedKey::Escape) => {
                    return match self.button_with(ButtonRole::Cancel) {
                        Some(i) if self.buttons[i].enabled => {
                            DialogOutcome::Pressed(self.buttons[i].id)
                        }
                        Some(_) => DialogOutcome::None,
                        None => DialogOutcome::Cancelled,
                    };
                }
                (Modifiers::NONE, NamedKey::Enter) => {
                    let target = match self.focus {
                        Some(DialogFocus::Button(i)) => Some(i),
                        _ => self.button_with(ButtonRole::Default),
                    };
                    return match target {
                        Some(i) if self.buttons[i].enabled => {
                            DialogOutcome::Pressed(self.buttons[i].id)
                        }
                        _ => DialogOutcome::None,
                    };
                }
                _ => {}
            }
        }
        match self.focus {
            Some(DialogFocus::Button(i)) => self.button_key(i, input),
            Some(DialogFocus::Field(_)) => {
                if let Some(field) = self.focused_field_mut() {
                    let _: FieldOutcome = field.key(input);
                }
                DialogOutcome::None
            }
            None => DialogOutcome::None,
        }
    }

    /// Inserts committed text (an IME commit or a paste) into the focused
    /// field. `false` if no field has focus.
    pub fn insert_text(&mut self, text: &str) -> bool {
        match self.focused_field_mut() {
            Some(field) => {
                field.insert_text(text);
                true
            }
            None => false,
        }
    }

    /// Shows the IME's composition in the focused field. `false` if no
    /// field has focus.
    pub fn set_preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) -> bool {
        match self.focused_field_mut() {
            Some(field) => {
                field.set_preedit(text, cursor);
                true
            }
            None => false,
        }
    }

    fn button_key(&mut self, index: usize, input: &KeyInput) -> DialogOutcome {
        match input.named() {
            Some((Modifiers::NONE, NamedKey::Space)) => {
                DialogOutcome::Pressed(self.buttons[index].id)
            }
            Some((Modifiers::NONE, NamedKey::Left)) => {
                self.move_between_buttons(index, -1);
                DialogOutcome::None
            }
            Some((Modifiers::NONE, NamedKey::Right)) => {
                self.move_between_buttons(index, 1);
                DialogOutcome::None
            }
            _ => DialogOutcome::None,
        }
    }

    fn move_between_buttons(&mut self, from: usize, step: isize) {
        let mut i = from as isize + step;
        while i >= 0 && (i as usize) < self.buttons.len() {
            if self.buttons[i as usize].enabled {
                self.focus = Some(DialogFocus::Button(i as usize));
                return;
            }
            i += step;
        }
    }

    /// Fields, then enabled buttons: the Tab order.
    fn focus_order(&self) -> Vec<DialogFocus> {
        (0..self.fields.len())
            .map(DialogFocus::Field)
            .chain(
                self.buttons
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| b.enabled)
                    .map(|(i, _)| DialogFocus::Button(i)),
            )
            .collect()
    }

    fn cycle(&mut self, step: isize) {
        let order = self.focus_order();
        if order.is_empty() {
            return;
        }
        let at = self
            .focus
            .and_then(|f| order.iter().position(|&o| o == f))
            .unwrap_or(0) as isize;
        let next = (at + step).rem_euclid(order.len() as isize) as usize;
        self.focus = Some(order[next]);
        self.focus_set = true;
    }

    fn button_with(&self, role: ButtonRole) -> Option<usize> {
        self.buttons.iter().position(|b| b.role == role)
    }

    /// Initial focus: the first field, else the default button, else the
    /// first enabled button.
    fn reset_focus(&mut self) {
        if self.focus_set {
            return;
        }
        self.focus = if self.fields.is_empty() {
            self.button_with(ButtonRole::Default)
                .filter(|&i| self.buttons[i].enabled)
                .or_else(|| self.buttons.iter().position(|b| b.enabled))
                .map(DialogFocus::Button)
        } else {
            Some(DialogFocus::Field(0))
        };
    }
}
