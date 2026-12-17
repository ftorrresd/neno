//! Modal dialogs: a title, body text, an optional detail block (a host-key
//! fingerprint, a Recipe's commands), labelled text fields, an error line
//! and a row of buttons. Keyboard focus moves with Tab, Shift+Tab and the
//! arrow keys; Enter presses the focused or default button, Escape the
//! cancel button.

use neno_commands::{Modifiers, NamedKey};
use zeroize::Zeroizing;

use crate::frame::{Frame, Rect};

use super::colours::WidgetColours;
use super::input::KeyInput;
use super::metrics::{line, px};
use super::paint::{self, Corners, TextStyle, UiPainter};
use super::parts::{ButtonLook, button, button_width, text_field};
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

/// What is at a point of a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogHit {
    /// A field, by index.
    Field(usize),
    /// A button, by index.
    Button(usize),
    /// Elsewhere on the dialog.
    Inside,
    /// Outside the dialog.
    Outside,
}

/// Where a dialog's parts are, in physical pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogLayout {
    rect: Rect,
    title: Rect,
    body: Vec<(String, Rect)>,
    detail: Option<(Rect, Vec<(String, Rect)>)>,
    labels: Vec<Rect>,
    fields: Vec<Rect>,
    error: Option<Rect>,
    buttons: Vec<Rect>,
}

impl DialogLayout {
    /// The dialog's box.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Field `index`'s box (where the IME's candidate window goes).
    pub fn field(&self, index: usize) -> Option<Rect> {
        self.fields.get(index).copied()
    }

    /// Button `index`'s box.
    pub fn button(&self, index: usize) -> Option<Rect> {
        self.buttons.get(index).copied()
    }

    /// What is at `(x, y)`.
    pub fn hit(&self, x: f64, y: f64) -> DialogHit {
        if !self.rect.contains(x, y) {
            return DialogHit::Outside;
        }
        if let Some(i) = self.fields.iter().position(|r| r.contains(x, y)) {
            return DialogHit::Field(i);
        }
        if let Some(i) = self.buttons.iter().position(|r| r.contains(x, y)) {
            return DialogHit::Button(i);
        }
        DialogHit::Inside
    }
}

impl Dialog {
    /// Lays the dialog out centred in `area` (the window below the title
    /// bar), a third of the way down. Body lines that don't fit are cut.
    pub fn layout(&self, painter: &mut UiPainter, area: Rect) -> DialogLayout {
        let scale = painter.scale();
        let p = |lp: f64| px(lp, scale);
        let line = painter.line_height();
        let margin = p(16.0);
        let width = p(460.0)
            .min(area.width.saturating_sub(2 * margin))
            .max(p(160.0));
        let pad = p(20.0);
        let inner = width.saturating_sub(2 * pad);
        let gap = p(12.0);
        let body_step = line + p(4.0);

        let body_lines: Vec<String> = if self.body.is_empty() {
            Vec::new()
        } else {
            painter.wrap(&self.body, inner)
        };
        let detail_pad = p(10.0);
        let detail_lines: Vec<String> = match &self.detail {
            Some(detail) => painter.wrap(detail, inner.saturating_sub(2 * detail_pad)),
            None => Vec::new(),
        };
        let detail_step = line + p(2.0);
        let field_h = p(32.0);
        let button_h = p(32.0);
        let error_h = line + p(12.0);

        // Everything but the body, to see how many body lines fit.
        let mut fixed = pad + line + gap + button_h + pad;
        if !detail_lines.is_empty() {
            fixed += 2 * detail_pad + detail_lines.len() as u32 * detail_step + gap;
        }
        fixed += self.fields.len() as u32 * (line + p(4.0) + field_h + gap);
        if self.error.is_some() {
            fixed += error_h + gap;
        }
        let room = area.height.saturating_sub(2 * margin);
        let body_fit = (room.saturating_sub(fixed + gap) / body_step).max(1) as usize;
        let mut body_lines = body_lines;
        if body_lines.len() > body_fit {
            body_lines.truncate(body_fit);
            if let Some(last) = body_lines.last_mut() {
                last.push('…');
            }
        }
        let body_h = if body_lines.is_empty() {
            0
        } else {
            body_lines.len() as u32 * body_step + gap
        };
        let height = fixed + body_h;
        let x = area.x + area.width.saturating_sub(width) / 2;
        let y = area.y
            + (area.height.saturating_sub(height) / 3)
                .max(margin.min(area.height.saturating_sub(height) / 2));
        let rect = Rect::new(x, y, width, height);

        let left = x + pad;
        let mut top = y + pad;
        let title = Rect::new(left, top, inner, line);
        top += line + gap;
        let mut body = Vec::new();
        for text in body_lines {
            body.push((text, Rect::new(left, top, inner, line)));
            top += body_step;
        }
        if !body.is_empty() {
            top += gap;
        }
        let detail = if detail_lines.is_empty() {
            None
        } else {
            let h = 2 * detail_pad + detail_lines.len() as u32 * detail_step;
            let block = Rect::new(left, top, inner, h);
            let mut lines = Vec::new();
            let mut ly = top + detail_pad;
            for text in detail_lines {
                lines.push((
                    text,
                    Rect::new(
                        left + detail_pad,
                        ly,
                        inner.saturating_sub(2 * detail_pad),
                        line,
                    ),
                ));
                ly += detail_step;
            }
            top += h + gap;
            Some((block, lines))
        };
        let mut labels = Vec::new();
        let mut fields = Vec::new();
        for _ in &self.fields {
            labels.push(Rect::new(left, top, inner, line));
            top += line + p(4.0);
            fields.push(Rect::new(left, top, inner, field_h));
            top += field_h + gap;
        }
        let error = self.error.as_ref().map(|_| {
            let r = Rect::new(left, top, inner, error_h);
            top += error_h + gap;
            r
        });
        let mut buttons = Vec::with_capacity(self.buttons.len());
        let mut bx = left + inner;
        let widths: Vec<u32> = self
            .buttons
            .iter()
            .map(|b| button_width(painter, &b.label))
            .collect();
        for w in widths.iter().rev() {
            bx = bx.saturating_sub(*w);
            buttons.push(Rect::new(bx, top, *w, button_h));
            bx = bx.saturating_sub(p(8.0));
        }
        buttons.reverse();
        DialogLayout {
            rect,
            title,
            body,
            detail,
            labels,
            fields,
            error,
            buttons,
        }
    }

    /// Draws the dialog (not the dimming behind it).
    pub fn draw(
        &self,
        painter: &mut UiPainter,
        frame: &mut Frame,
        layout: &DialogLayout,
        c: &WidgetColours,
    ) {
        let clip = layout
            .rect
            .intersect(Rect::new(0, 0, frame.width(), frame.height()));
        let radius = painter.px(10.0);
        paint::round_rect(frame, layout.rect, radius, Corners::All, c.dialog, clip);
        paint::round_rect_outline(
            frame,
            layout.rect,
            radius,
            line(painter.scale()),
            c.dialog_border,
            clip,
        );
        painter.text_in(
            frame,
            layout.title,
            &self.title,
            TextStyle::bold(c.dialog_text),
            clip,
        );
        for (text, rect) in &layout.body {
            painter.text_in(frame, *rect, text, TextStyle::plain(c.dialog_text), clip);
        }
        if let Some((block, lines)) = &layout.detail {
            paint::round_rect(frame, *block, painter.px(6.0), Corners::All, c.field, clip);
            for (text, rect) in lines {
                painter.text_in(frame, *rect, text, TextStyle::plain(c.field_text), clip);
            }
        }
        for (i, f) in self.fields.iter().enumerate() {
            painter.text_in(
                frame,
                layout.labels[i],
                &f.label,
                TextStyle::plain(c.dialog_text),
                clip,
            );
            let focused = self.focus == Some(DialogFocus::Field(i));
            text_field(painter, frame, layout.fields[i], &f.field, focused, c, clip);
        }
        if let (Some(rect), Some(error)) = (layout.error, &self.error) {
            paint::round_rect(frame, rect, painter.px(6.0), Corners::All, c.alert, clip);
            let pad = painter.px(10.0);
            let text = Rect::new(
                rect.x + pad,
                rect.y,
                rect.width.saturating_sub(2 * pad),
                rect.height,
            );
            painter.text_in(frame, text, error, TextStyle::plain(c.alert_text), clip);
        }
        for (i, b) in self.buttons.iter().enumerate() {
            let look = ButtonLook {
                emphasised: b.role == ButtonRole::Default,
                enabled: b.enabled,
                hovered: self.hovered == Some(i),
                pressed: self.pressed == Some(i),
                focused: self.focus == Some(DialogFocus::Button(i)),
            };
            button(painter, frame, layout.buttons[i], &b.label, look, c, clip);
        }
    }

    /// The button under the pointer, drawn highlighted.
    pub fn set_hovered(&mut self, button: Option<usize>) {
        self.hovered = button;
    }

    /// The button held down, drawn pressed.
    pub fn set_pressed(&mut self, button: Option<usize>) {
        self.pressed = button;
    }
}
