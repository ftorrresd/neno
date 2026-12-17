//! A single-line text field: typed text and IME commits, the IME's
//! preedit shown in place, caret movement by grapheme and word, and a
//! password variant that never shows or logs its text.

use std::fmt;

use neno_commands::{Modifiers, NamedKey};
use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroizing;

use super::input::KeyInput;

/// What a key or text event did to a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldOutcome {
    /// The text changed.
    Edited,
    /// Only the caret moved.
    Moved,
    /// The field doesn't use this key.
    Ignored,
}

/// What kind of text a field holds, for the IME and for drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextPurpose {
    /// Ordinary text: the IME may compose it.
    Normal,
    /// A password or passphrase: drawn as bullets, never composed by the
    /// IME (turn it off), never in `Debug` output.
    Password,
}

/// A single-line text field.
///
/// The text lives in a buffer that is wiped when it is dropped or
/// reallocated, so a password doesn't linger in freed memory.
pub struct TextField {
    text: Zeroizing<String>,
    caret: usize,
    preedit: String,
    preedit_cursor: Option<(usize, usize)>,
    purpose: TextPurpose,
    placeholder: String,
}

impl TextField {
    /// The most characters a field holds; longer pastes are cut.
    pub const MAX_CHARS: usize = 1024;

    /// An empty field for ordinary text.
    pub fn new() -> TextField {
        TextField {
            text: Zeroizing::new(String::new()),
            caret: 0,
            preedit: String::new(),
            preedit_cursor: None,
            purpose: TextPurpose::Normal,
            placeholder: String::new(),
        }
    }

    /// An empty password field.
    pub fn secret() -> TextField {
        TextField {
            purpose: TextPurpose::Password,
            ..TextField::new()
        }
    }

    /// The same field showing `placeholder` while empty.
    pub fn with_placeholder(mut self, placeholder: impl Into<String>) -> TextField {
        self.placeholder = placeholder.into();
        self
    }

    /// The text shown while the field is empty.
    pub fn placeholder(&self) -> &str {
        &self.placeholder
    }

    /// Whether this is a password field.
    pub fn is_secret(&self) -> bool {
        self.purpose == TextPurpose::Password
    }

    /// What the field holds, for the IME.
    pub fn purpose(&self) -> TextPurpose {
        self.purpose
    }

    /// The text (without any preedit).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the field holds no text.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The caret, as a byte offset into [`TextField::text`].
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The IME's composition in progress (empty when none).
    pub fn preedit(&self) -> &str {
        &self.preedit
    }

    /// The IME's cursor inside the preedit, as byte offsets.
    pub fn preedit_cursor(&self) -> Option<(usize, usize)> {
        self.preedit_cursor
    }

    /// Replaces the text (a prefilled name, say) and puts the caret at the
    /// end.
    pub fn set_text(&mut self, text: &str) {
        self.clear();
        self.insert_text(text);
    }

    /// Empties the field.
    pub fn clear(&mut self) {
        self.text.clear();
        self.caret = 0;
        self.preedit.clear();
        self.preedit_cursor = None;
    }

    /// Takes the text out, leaving the field empty. The returned buffer is
    /// wiped when dropped.
    pub fn take_text(&mut self) -> Zeroizing<String> {
        let text = std::mem::replace(&mut self.text, Zeroizing::new(String::new()));
        self.clear();
        text
    }

    /// Inserts text at the caret: typed text, an IME commit or a paste.
    /// Line breaks and tabs become spaces, other control characters are
    /// dropped, and the field holds at most [`TextField::MAX_CHARS`]
    /// characters. Ends any preedit.
    pub fn insert_text(&mut self, text: &str) -> FieldOutcome {
        self.preedit.clear();
        self.preedit_cursor = None;
        let room = TextField::MAX_CHARS.saturating_sub(self.text.chars().count());
        let clean: String = text
            .chars()
            .filter_map(|c| match c {
                '\n' | '\r' | '\t' => Some(' '),
                c if c.is_control() => None,
                c => Some(c),
            })
            .take(room)
            .collect();
        if clean.is_empty() {
            return FieldOutcome::Ignored;
        }
        self.reserve(clean.len());
        self.text.insert_str(self.caret, &clean);
        self.caret += clean.len();
        FieldOutcome::Edited
    }

    /// Shows the IME's composition at the caret. An empty `text` ends it.
    /// Password fields don't compose.
    pub fn set_preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) {
        if self.is_secret() {
            return;
        }
        self.preedit.clear();
        self.preedit
            .extend(text.chars().filter(|c| !c.is_control()));
        self.preedit_cursor = cursor.filter(|_| !self.preedit.is_empty());
    }

    /// Handles a key: editing keys move or delete, keys that type text
    /// insert it, everything else is [`FieldOutcome::Ignored`].
    pub fn key(&mut self, input: &KeyInput) -> FieldOutcome {
        if let Some((modifiers, key)) = input.named() {
            let word = modifiers == Modifiers::CTRL;
            if modifiers == Modifiers::NONE || word {
                let outcome = match key {
                    NamedKey::Left => self.move_to(self.left(word)),
                    NamedKey::Right => self.move_to(self.right(word)),
                    NamedKey::Home if !word => self.move_to(0),
                    NamedKey::End if !word => self.move_to(self.text.len()),
                    NamedKey::Backspace => self.delete(self.left(word), self.caret),
                    NamedKey::Delete => self.delete(self.caret, self.right(word)),
                    _ => None,
                };
                if let Some(outcome) = outcome {
                    return outcome;
                }
            }
        }
        if input.text.is_empty() {
            FieldOutcome::Ignored
        } else {
            self.insert_text(&input.text)
        }
    }

    fn move_to(&mut self, caret: usize) -> Option<FieldOutcome> {
        let moved = caret != self.caret;
        self.caret = caret;
        Some(if moved {
            FieldOutcome::Moved
        } else {
            FieldOutcome::Ignored
        })
    }

    fn delete(&mut self, from: usize, to: usize) -> Option<FieldOutcome> {
        if from >= to {
            return Some(FieldOutcome::Ignored);
        }
        self.text.replace_range(from..to, "");
        self.caret = from;
        Some(FieldOutcome::Edited)
    }

    /// The caret position one grapheme (or word) to the left. Password
    /// fields have no words: word movement goes to the start.
    fn left(&self, word: bool) -> usize {
        if word && self.is_secret() {
            return 0;
        }
        let before = &self.text[..self.caret];
        let mut graphemes = before.grapheme_indices(true).rev().peekable();
        if !word {
            return graphemes.next().map_or(0, |(i, _)| i);
        }
        let mut at = self.caret;
        while let Some((i, _)) = graphemes.next_if(|(_, g)| !is_word(g)) {
            at = i;
        }
        while let Some((i, _)) = graphemes.next_if(|(_, g)| is_word(g)) {
            at = i;
        }
        at
    }

    /// The caret position one grapheme (or word) to the right.
    fn right(&self, word: bool) -> usize {
        if word && self.is_secret() {
            return self.text.len();
        }
        let after = &self.text[self.caret..];
        let mut graphemes = after
            .grapheme_indices(true)
            .map(|(i, g)| (self.caret + i + g.len(), g))
            .peekable();
        if !word {
            return graphemes.next().map_or(self.caret, |(end, _)| end);
        }
        let mut at = self.caret;
        while let Some((end, _)) = graphemes.next_if(|(_, g)| !is_word(g)) {
            at = end;
        }
        while let Some((end, _)) = graphemes.next_if(|(_, g)| is_word(g)) {
            at = end;
        }
        at
    }

    /// Makes room for `extra` bytes; a reallocation copies into a new
    /// buffer and wipes the old one.
    fn reserve(&mut self, extra: usize) {
        let needed = self.text.len() + extra;
        if self.text.capacity() >= needed {
            return;
        }
        let capacity = needed.max(self.text.capacity() * 2).max(32);
        let mut grown = Zeroizing::new(String::with_capacity(capacity));
        grown.push_str(&self.text);
        self.text = grown;
    }
}

impl Default for TextField {
    fn default() -> TextField {
        TextField::new()
    }
}

impl fmt::Debug for TextField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("TextField");
        if self.is_secret() {
            s.field("text", &"<redacted>");
        } else {
            s.field("text", &self.text.as_str())
                .field("caret", &self.caret)
                .field("preedit", &self.preedit);
        }
        s.finish_non_exhaustive()
    }
}

fn is_word(grapheme: &str) -> bool {
    grapheme
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
}
