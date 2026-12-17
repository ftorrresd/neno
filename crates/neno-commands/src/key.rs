//! Key combinations, as written in the `[keys]` table, and the key events
//! they are matched against.

use std::fmt;
use std::ops::{BitOr, BitOrAssign};
use std::str::FromStr;

/// The modifier keys a combination holds down. Left and right count the same.
/// Lock keys (Caps Lock, Num Lock) are never part of a combination.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers(u8);

impl Modifiers {
    /// No modifier.
    pub const NONE: Modifiers = Modifiers(0);
    /// Ctrl.
    pub const CTRL: Modifiers = Modifiers(1);
    /// Alt.
    pub const ALT: Modifiers = Modifiers(1 << 1);
    /// Shift.
    pub const SHIFT: Modifiers = Modifiers(1 << 2);
    /// Super (the Windows or logo key; winit calls it Meta).
    pub const SUPER: Modifiers = Modifiers(1 << 3);

    /// Whether every modifier in `other` is held.
    pub fn contains(self, other: Modifiers) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether no modifier is held.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for Modifiers {
    type Output = Modifiers;
    fn bitor(self, rhs: Modifiers) -> Modifiers {
        Modifiers(self.0 | rhs.0)
    }
}

impl BitOrAssign for Modifiers {
    fn bitor_assign(&mut self, rhs: Modifiers) {
        self.0 |= rhs.0;
    }
}

/// Display order and names of the modifiers.
const MODIFIER_NAMES: [(Modifiers, &str); 4] = [
    (Modifiers::CTRL, "Ctrl"),
    (Modifiers::ALT, "Alt"),
    (Modifiers::SHIFT, "Shift"),
    (Modifiers::SUPER, "Super"),
];

impl fmt::Debug for Modifiers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = MODIFIER_NAMES
            .iter()
            .filter(|(m, _)| self.contains(*m))
            .map(|(_, name)| *name)
            .collect();
        if names.is_empty() {
            f.write_str("Modifiers(NONE)")
        } else {
            write!(f, "Modifiers({})", names.join("+"))
        }
    }
}

/// A key that has a name rather than a character.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NamedKey {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Insert,
    Delete,
    Backspace,
    Tab,
    Enter,
    Escape,
    Space,
    /// F1 to F24.
    F(u8),
}

/// Names accepted in key strings, case-insensitively. The first name of each
/// key is the one neno displays.
const NAMED_KEYS: &[(NamedKey, &[&str])] = &[
    (NamedKey::Up, &["Up", "ArrowUp"]),
    (NamedKey::Down, &["Down", "ArrowDown"]),
    (NamedKey::Left, &["Left", "ArrowLeft"]),
    (NamedKey::Right, &["Right", "ArrowRight"]),
    (NamedKey::PageUp, &["PageUp", "PgUp"]),
    (NamedKey::PageDown, &["PageDown", "PgDn", "PgDown"]),
    (NamedKey::Home, &["Home"]),
    (NamedKey::End, &["End"]),
    (NamedKey::Insert, &["Insert", "Ins"]),
    (NamedKey::Delete, &["Delete", "Del"]),
    (NamedKey::Backspace, &["Backspace"]),
    (NamedKey::Tab, &["Tab"]),
    (NamedKey::Enter, &["Enter", "Return"]),
    (NamedKey::Escape, &["Escape", "Esc"]),
    (NamedKey::Space, &["Space"]),
];

impl NamedKey {
    fn from_name(name: &str) -> Option<NamedKey> {
        for (key, names) in NAMED_KEYS {
            if names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                return Some(*key);
            }
        }
        let digits = name.strip_prefix(['F', 'f'])?;
        if digits.is_empty()
            || digits.starts_with('0')
            || !digits.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        match digits.parse::<u8>() {
            Ok(n @ 1..=24) => Some(NamedKey::F(n)),
            _ => None,
        }
    }
}

impl fmt::Display for NamedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let NamedKey::F(n) = self {
            return write!(f, "F{n}");
        }
        let (_, names) = NAMED_KEYS
            .iter()
            .find(|(key, _)| key == self)
            .expect("every named key but F has a name");
        f.write_str(names[0])
    }
}

/// A key: either the character it types on the current keyboard layout,
/// without modifiers, or a named key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Named(NamedKey),
}

impl Key {
    /// The form keys are compared in: letters in lower case, and characters
    /// that have a named key (space, tab, newline, escape) as that key.
    fn normalized(self) -> Key {
        match self {
            Key::Char(' ') => Key::Named(NamedKey::Space),
            Key::Char('\t') => Key::Named(NamedKey::Tab),
            Key::Char('\r' | '\n') => Key::Named(NamedKey::Enter),
            Key::Char('\u{1b}') => Key::Named(NamedKey::Escape),
            Key::Char(c) => {
                let mut lower = c.to_lowercase();
                match (lower.next(), lower.next()) {
                    (Some(l), None) => Key::Char(l),
                    _ => Key::Char(c),
                }
            }
            named => named,
        }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Char('+') => f.write_str("Plus"),
            Key::Char(c) => {
                let mut upper = c.to_uppercase();
                match (upper.next(), upper.next()) {
                    (Some(u), None) => write!(f, "{u}"),
                    _ => write!(f, "{c}"),
                }
            }
            Key::Named(named) => named.fmt(f),
        }
    }
}

/// A key press as the platform layer reports it: the key and the modifiers
/// held with it.
///
/// For a key that types a character, `key` is that character on the current
/// keyboard layout *without* modifiers (winit's `key_without_modifiers`), so
/// Ctrl+Shift+P arrives as `Key::Char('p')` (or `'P'`; letter case is
/// ignored) with Ctrl and Shift. Only presses are matched; the platform layer
/// drops releases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub modifiers: Modifiers,
}

impl KeyEvent {
    pub fn new(modifiers: Modifiers, key: Key) -> KeyEvent {
        KeyEvent { key, modifiers }
    }
}

/// One key combination, such as Ctrl+Shift+P: modifiers plus one key. neno
/// has no multi-key chords.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyCombo {
    modifiers: Modifiers,
    key: Key,
}

impl KeyCombo {
    pub fn new(modifiers: Modifiers, key: Key) -> KeyCombo {
        KeyCombo {
            modifiers,
            key: key.normalized(),
        }
    }

    pub fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// The key, normalized: letters in lower case, and space, tab, newline
    /// and escape as named keys.
    pub fn key(&self) -> Key {
        self.key
    }

    /// Whether `event` is this combination.
    pub fn matches(&self, event: &KeyEvent) -> bool {
        *self == KeyCombo::from(event)
    }
}

impl From<&KeyEvent> for KeyCombo {
    fn from(event: &KeyEvent) -> KeyCombo {
        KeyCombo::new(event.modifiers, event.key)
    }
}

impl From<KeyEvent> for KeyCombo {
    fn from(event: KeyEvent) -> KeyCombo {
        KeyCombo::from(&event)
    }
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (modifier, name) in MODIFIER_NAMES {
            if self.modifiers.contains(modifier) {
                write!(f, "{name}+")?;
            }
        }
        self.key.fmt(f)
    }
}

impl fmt::Debug for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyCombo({self})")
    }
}

/// Why a key string isn't a key combination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyParseError {
    /// The string is empty.
    Empty,
    /// The string holds more than one combination, such as `Ctrl+K Ctrl+S`.
    /// Every binding is a single key combination.
    Chord,
    /// The string names modifiers but no key, such as `Ctrl+Shift`.
    NoKey,
    /// A part between `+` signs is empty, such as `Ctrl++P`.
    EmptyPart,
    /// The same modifier appears twice.
    RepeatedModifier(String),
    /// A modifier comes after the key, such as `P+Ctrl`.
    ModifierAfterKey(String),
    /// A part is neither a modifier, a single character nor a key name.
    UnknownKey(String),
}

impl fmt::Display for KeyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyParseError::Empty => f.write_str("the key is empty"),
            KeyParseError::Chord => f.write_str(
                "a binding is a single key combination, such as \"Ctrl+Shift+P\"; chords aren't supported",
            ),
            KeyParseError::NoKey => f.write_str("the combination has modifiers but no key"),
            KeyParseError::EmptyPart => f.write_str("the combination has an empty part"),
            KeyParseError::RepeatedModifier(m) => write!(f, "the modifier {m} appears twice"),
            KeyParseError::ModifierAfterKey(m) => {
                write!(f, "the modifier {m} must come before the key")
            }
            KeyParseError::UnknownKey(k) => write!(
                f,
                "{k:?} isn't a key: use a single character or a key name such as PageUp, Enter or F5"
            ),
        }
    }
}

impl std::error::Error for KeyParseError {}

fn modifier_from_name(name: &str) -> Option<Modifiers> {
    const NAMES: &[(&str, Modifiers)] = &[
        ("ctrl", Modifiers::CTRL),
        ("control", Modifiers::CTRL),
        ("alt", Modifiers::ALT),
        ("shift", Modifiers::SHIFT),
        ("super", Modifiers::SUPER),
        ("meta", Modifiers::SUPER),
    ];
    NAMES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, m)| *m)
}

fn key_from_part(part: &str) -> Option<Key> {
    let mut chars = part.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Some(Key::Char(c));
    }
    if part.eq_ignore_ascii_case("plus") {
        return Some(Key::Char('+'));
    }
    NamedKey::from_name(part).map(Key::Named)
}

/// `Ctrl + Shift + P` → `Ctrl+Shift+P`. Other spaces stay, so a chord such as
/// `Ctrl+K Ctrl+S` is still recognised.
fn without_spaces_around_plus(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        if c.is_whitespace() {
            let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
            if out.ends_with('+') || next == Some(&'+') {
                continue;
            }
        }
        out.push(c);
    }
    out
}

impl FromStr for KeyCombo {
    type Err = KeyParseError;

    /// Parses strings such as `Ctrl+Shift+P`, `ctrl+pageup`, `Alt+F4` or
    /// `Ctrl+Plus`. Names are case-insensitive, and spaces around `+` are
    /// allowed. A final `+` is the plus key (`Ctrl++`).
    fn from_str(s: &str) -> Result<KeyCombo, KeyParseError> {
        let tight = without_spaces_around_plus(s.trim());
        let s = tight.as_str();
        if s.is_empty() {
            return Err(KeyParseError::Empty);
        }
        if s.contains(char::is_whitespace) {
            return Err(KeyParseError::Chord);
        }
        // A trailing "++" or a lone "+" means the plus key.
        let (body, plus_key) = if s == "+" {
            ("", true)
        } else if let Some(body) = s.strip_suffix("++") {
            (body, true)
        } else {
            (s, false)
        };

        let mut parts: Vec<&str> = if body.is_empty() {
            Vec::new()
        } else {
            body.split('+').collect()
        };
        let key = if plus_key {
            Key::Char('+')
        } else {
            let last = parts.pop().ok_or(KeyParseError::NoKey)?;
            if last.is_empty() {
                return Err(KeyParseError::EmptyPart);
            }
            if modifier_from_name(last).is_some() {
                return Err(
                    match parts.iter().find(|p| modifier_from_name(p).is_none()) {
                        Some(_) => KeyParseError::ModifierAfterKey(last.to_owned()),
                        None => KeyParseError::NoKey,
                    },
                );
            }
            key_from_part(last).ok_or_else(|| KeyParseError::UnknownKey(last.to_owned()))?
        };

        let mut modifiers = Modifiers::NONE;
        for part in parts {
            if part.is_empty() {
                return Err(KeyParseError::EmptyPart);
            }
            match modifier_from_name(part) {
                Some(m) if modifiers.contains(m) => {
                    return Err(KeyParseError::RepeatedModifier(part.to_owned()));
                }
                Some(m) => modifiers |= m,
                None if key_from_part(part).is_some() => {
                    return Err(KeyParseError::Chord);
                }
                None => return Err(KeyParseError::UnknownKey(part.to_owned())),
            }
        }
        Ok(KeyCombo::new(modifiers, key))
    }
}
