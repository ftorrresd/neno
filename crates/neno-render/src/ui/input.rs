//! Input events the widget kit understands: key presses with the text they
//! type, and pointer events in physical pixels. Tests build them directly;
//! the Client converts the platform layer's events with
//! [`KeyInput::from_vt`].

use std::time::Duration;

use neno_commands::{Key, KeyEvent, Modifiers, NamedKey};
use neno_vt::{KeyAction, Mods};

/// A key press (or auto-repeat) as the widgets see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyInput {
    /// The key and modifiers, in the form key bindings match. `None` for a
    /// key that has no single character (a layout key typing a whole
    /// string), which can only type its text.
    pub event: Option<KeyEvent>,
    /// The text the key types into a text field: empty for keys that type
    /// nothing and for shortcuts (Ctrl, Alt or Super held and not used up
    /// by the keyboard layout).
    pub text: String,
}

impl KeyInput {
    /// A key with modifiers that types nothing (a shortcut or an editing
    /// key).
    pub fn key(modifiers: Modifiers, key: Key) -> KeyInput {
        KeyInput {
            event: Some(KeyEvent::new(modifiers, key)),
            text: String::new(),
        }
    }

    /// A key without modifiers that types `c`.
    pub fn typed(c: char) -> KeyInput {
        let key = match c {
            ' ' => Key::Named(NamedKey::Space),
            c => Key::Char(c),
        };
        KeyInput {
            event: Some(KeyEvent::new(Modifiers::NONE, key)),
            text: c.to_string(),
        }
    }

    /// Converts a key event from the platform layer. Releases and lone
    /// modifier keys give `None`.
    pub fn from_vt(event: &neno_vt::KeyEvent) -> Option<KeyInput> {
        if event.action == KeyAction::Release || event.composing {
            return None;
        }
        let mut modifiers = Modifiers::NONE;
        for (vt, ours) in [
            (Mods::CTRL, Modifiers::CTRL),
            (Mods::ALT, Modifiers::ALT),
            (Mods::SHIFT, Modifiers::SHIFT),
            (Mods::SUPER, Modifiers::SUPER),
        ] {
            if event.mods.contains(vt) {
                modifiers |= ours;
            }
        }
        let key = named_key(event.key)
            .map(Key::Named)
            .or_else(|| event.unshifted.map(Key::Char));
        if key.is_none() && event.text.is_empty() {
            return None;
        }
        let unconsumed = event.mods.without(event.consumed_mods);
        let shortcut = [Mods::CTRL, Mods::ALT, Mods::SUPER]
            .iter()
            .any(|m| unconsumed.contains(*m));
        Some(KeyInput {
            event: key.map(|key| KeyEvent::new(modifiers, key)),
            text: if shortcut {
                String::new()
            } else {
                event.text.clone()
            },
        })
    }

    pub(crate) fn named(&self) -> Option<(Modifiers, NamedKey)> {
        match self.event {
            Some(KeyEvent {
                key: Key::Named(k),
                modifiers,
            }) => Some((modifiers, k)),
            _ => None,
        }
    }
}

fn named_key(key: neno_vt::Key) -> Option<NamedKey> {
    use neno_vt::Key as K;
    Some(match key {
        K::ArrowUp | K::NumpadUp => NamedKey::Up,
        K::ArrowDown | K::NumpadDown => NamedKey::Down,
        K::ArrowLeft | K::NumpadLeft => NamedKey::Left,
        K::ArrowRight | K::NumpadRight => NamedKey::Right,
        K::PageUp | K::NumpadPageUp => NamedKey::PageUp,
        K::PageDown | K::NumpadPageDown => NamedKey::PageDown,
        K::Home | K::NumpadHome => NamedKey::Home,
        K::End | K::NumpadEnd => NamedKey::End,
        K::Insert | K::NumpadInsert => NamedKey::Insert,
        K::Delete | K::NumpadDelete => NamedKey::Delete,
        K::Backspace | K::NumpadBackspace => NamedKey::Backspace,
        K::Tab => NamedKey::Tab,
        K::Enter | K::NumpadEnter => NamedKey::Enter,
        K::Escape => NamedKey::Escape,
        K::Space => NamedKey::Space,
        K::F1 => NamedKey::F(1),
        K::F2 => NamedKey::F(2),
        K::F3 => NamedKey::F(3),
        K::F4 => NamedKey::F(4),
        K::F5 => NamedKey::F(5),
        K::F6 => NamedKey::F(6),
        K::F7 => NamedKey::F(7),
        K::F8 => NamedKey::F(8),
        K::F9 => NamedKey::F(9),
        K::F10 => NamedKey::F(10),
        K::F11 => NamedKey::F(11),
        K::F12 => NamedKey::F(12),
        K::F13 => NamedKey::F(13),
        K::F14 => NamedKey::F(14),
        K::F15 => NamedKey::F(15),
        K::F16 => NamedKey::F(16),
        K::F17 => NamedKey::F(17),
        K::F18 => NamedKey::F(18),
        K::F19 => NamedKey::F(19),
        K::F20 => NamedKey::F(20),
        K::F21 => NamedKey::F(21),
        K::F22 => NamedKey::F(22),
        K::F23 => NamedKey::F(23),
        K::F24 => NamedKey::F(24),
        _ => return None,
    })
}

/// A pointer (mouse) button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    /// The primary button.
    Left,
    /// The wheel button.
    Middle,
    /// The secondary button.
    Right,
}

/// A pointer event in physical pixels from the window's top-left corner.
/// `time` is any monotonic clock (the Client's start, say); it is only
/// compared between events, for double-clicks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerEvent {
    /// The pointer moved.
    Moved {
        /// Position.
        x: f64,
        /// Position.
        y: f64,
    },
    /// A button went down.
    Pressed {
        /// Position.
        x: f64,
        /// Position.
        y: f64,
        /// Which button.
        button: PointerButton,
        /// When.
        time: Duration,
    },
    /// A button came up.
    Released {
        /// Position.
        x: f64,
        /// Position.
        y: f64,
        /// Which button.
        button: PointerButton,
    },
    /// The wheel turned: `lines` > 0 scrolls up (towards the start).
    Scrolled {
        /// Position.
        x: f64,
        /// Position.
        y: f64,
        /// Lines (or line-equivalents for touchpads).
        lines: f64,
    },
    /// The pointer left the window.
    Left,
}
