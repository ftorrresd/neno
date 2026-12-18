//! The config file's `[keys]` table, the bindings it produces, and where a
//! key press goes.

use std::collections::HashMap;
use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

use crate::key::{Key, KeyCombo, KeyEvent, KeyParseError, Modifiers, NamedKey};
use crate::registry::{CommandId, Registry};

/// One line of the `[keys]` table: a command ID (or alias), as written, and
/// its key strings, as written. An empty list unbinds the command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeysEntry {
    pub command: String,
    pub keys: Vec<String>,
}

/// The `[keys]` table as written in the config file, not yet checked.
///
/// It deserializes from a table mapping command IDs to one key string or a
/// list of key strings. TOML reads an unquoted dotted ID such as
/// `palette.open = "Ctrl+P"` as nested tables; those are joined back into
/// the ID.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeysTable {
    entries: Vec<KeysEntry>,
}

impl KeysTable {
    /// An empty table: every command keeps its default keys.
    pub fn new() -> KeysTable {
        KeysTable::default()
    }

    /// Adds an entry, as the config file's `command = [keys...]` would.
    pub fn bind<I, S>(mut self, command: impl Into<String>, keys: I) -> KeysTable
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.entries.push(KeysEntry {
            command: command.into(),
            keys: keys.into_iter().map(Into::into).collect(),
        });
        self
    }

    pub fn entries(&self) -> &[KeysEntry] {
        &self.entries
    }

    /// Every problem in the table, as `neno config check` reports them:
    /// unknown IDs, malformed keys, commands listed twice, keys bound to more
    /// than one command, and old IDs (accepted, with the new ID suggested).
    pub fn check(&self, registry: &Registry) -> Vec<KeysProblem> {
        resolve(registry, self).1
    }
}

/// A problem in the `[keys]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeysProblem {
    /// No command has this ID or alias.
    UnknownCommand { id: String },
    /// The entry uses an old ID. It still works; `id` is the current one.
    /// The only problem that isn't an error.
    Alias { alias: String, id: CommandId },
    /// The command appears more than once, counting its old IDs.
    DuplicateCommand { id: CommandId },
    /// A key string isn't a key combination.
    InvalidKey {
        command: String,
        key: String,
        error: KeyParseError,
    },
    /// One key is bound to more than one command, counting the defaults of
    /// commands the table doesn't mention. Commands are in registry order.
    Conflict {
        key: KeyCombo,
        commands: Vec<CommandId>,
    },
}

impl KeysProblem {
    /// Whether the table is invalid. An invalid table isn't applied: the last
    /// good bindings stay in effect.
    pub fn is_error(&self) -> bool {
        match self {
            KeysProblem::Alias { .. } => false,
            // A Recipe the file no longer has: the binding does nothing,
            // and the rest of the table applies.
            KeysProblem::UnknownCommand { id } => !Self::is_recipe_command(id),
            _ => true,
        }
    }

    /// Whether `id` names a Recipe's command, `recipe.open.<name>`.
    pub fn is_recipe_command(id: &str) -> bool {
        id.starts_with(crate::registry::ids::RECIPE_OPEN_PREFIX)
            && crate::registry::Command::open_recipe(
                &id[crate::registry::ids::RECIPE_OPEN_PREFIX.len()..],
            )
            .is_ok()
    }
}

impl fmt::Display for KeysProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeysProblem::UnknownCommand { id } => write!(f, "{id} isn't a command ID"),
            KeysProblem::Alias { alias, id } => {
                write!(f, "{alias} is an old ID of {id}: write {id} instead")
            }
            KeysProblem::DuplicateCommand { id } => write!(
                f,
                "{id} appears more than once in [keys] (counting its old IDs)"
            ),
            KeysProblem::InvalidKey {
                command,
                key,
                error,
            } => write!(f, "{key:?} for {command}: {error}"),
            KeysProblem::Conflict { key, commands } => {
                write!(f, "{key} is bound to more than one command: ")?;
                for (i, id) in commands.iter().enumerate() {
                    match i {
                        0 => {}
                        _ if i + 1 == commands.len() => f.write_str(" and ")?,
                        _ => f.write_str(", ")?,
                    }
                    write!(f, "{id}")?;
                }
                Ok(())
            }
        }
    }
}

/// The keys in effect: the commands' default keys, replaced command by
/// command by the `[keys]` table.
#[derive(Clone, Debug, Default)]
pub struct KeyBindings {
    by_command: HashMap<CommandId, Vec<KeyCombo>>,
    by_key: HashMap<KeyCombo, CommandId>,
}

impl KeyBindings {
    /// Every command's default keys.
    pub fn defaults(registry: &Registry) -> KeyBindings {
        resolve(registry, &KeysTable::new()).0
    }

    /// Applies a `[keys]` table on top of the registry's defaults, as on
    /// each config reload. Returns every problem. If any is an error, the
    /// bindings stay as they were.
    pub fn apply(&mut self, registry: &Registry, table: &KeysTable) -> Vec<KeysProblem> {
        let (bindings, problems) = resolve(registry, table);
        if !problems.iter().any(KeysProblem::is_error) {
            *self = bindings;
        }
        problems
    }

    /// The command's keys, first one first. Empty when it has none.
    pub fn keys(&self, id: &str) -> &[KeyCombo] {
        self.by_command.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The key the palette shows next to the command: its first key.
    pub fn shown_key(&self, id: &str) -> Option<KeyCombo> {
        self.keys(id).first().copied()
    }

    /// The command bound to this key press, if any.
    pub fn command_for(&self, event: &KeyEvent) -> Option<&CommandId> {
        self.by_key.get(&KeyCombo::from(event))
    }

    /// Where a key press goes. While the palette is open, its own keys come
    /// first, then bound commands, and every other key goes to its search
    /// field, never to the terminal. While it's closed, bound keys run their
    /// command and every other key goes to the terminal.
    ///
    /// A bound key is neno's even when its command doesn't apply or is
    /// disabled at that moment; it never falls through to the terminal.
    pub fn route(&self, event: &KeyEvent, palette_open: bool) -> KeyRoute {
        if palette_open && let Some(key) = PaletteKey::from_event(event) {
            return KeyRoute::Palette(key);
        }
        match self.command_for(event) {
            Some(id) => KeyRoute::Command(id.clone()),
            None if palette_open => KeyRoute::PaletteField,
            None => KeyRoute::Terminal,
        }
    }
}

/// Where a key press goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyRoute {
    /// One of the open palette's own keys.
    Palette(PaletteKey),
    /// Run this command.
    Command(CommandId),
    /// The palette is open: the key belongs to its search field (or its
    /// value step's text field).
    PaletteField,
    /// The program in the terminal gets the key.
    Terminal,
}

/// The open palette's own keys, which take priority over `[keys]` bindings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteKey {
    /// Up, Ctrl+P or Shift+Tab: highlight the previous item.
    Previous,
    /// Down, Ctrl+N or Tab: highlight the next item.
    Next,
    /// Enter: run the highlighted item, or confirm a value step.
    Accept,
    /// Esc: close the palette, or go back from a value step to the list.
    Back,
}

impl PaletteKey {
    pub fn from_event(event: &KeyEvent) -> Option<PaletteKey> {
        let combo = KeyCombo::from(event);
        let (modifiers, key) = (combo.modifiers(), combo.key());
        let none = Modifiers::NONE;
        match key {
            Key::Named(NamedKey::Up) if modifiers == none => Some(PaletteKey::Previous),
            Key::Named(NamedKey::Down) if modifiers == none => Some(PaletteKey::Next),
            Key::Char('p') if modifiers == Modifiers::CTRL => Some(PaletteKey::Previous),
            Key::Char('n') if modifiers == Modifiers::CTRL => Some(PaletteKey::Next),
            Key::Named(NamedKey::Tab) if modifiers == Modifiers::SHIFT => {
                Some(PaletteKey::Previous)
            }
            Key::Named(NamedKey::Tab) if modifiers == none => Some(PaletteKey::Next),
            Key::Named(NamedKey::Enter) if modifiers == none => Some(PaletteKey::Accept),
            Key::Named(NamedKey::Escape) if modifiers == none => Some(PaletteKey::Back),
            _ => None,
        }
    }
}

/// Resolves a table against the registry: the bindings it would give, and
/// every problem with it.
fn resolve(registry: &Registry, table: &KeysTable) -> (KeyBindings, Vec<KeysProblem>) {
    let mut problems = Vec::new();
    let mut overrides: HashMap<CommandId, Vec<KeyCombo>> = HashMap::new();

    for entry in table.entries() {
        let Some(found) = registry.lookup(&entry.command) else {
            problems.push(KeysProblem::UnknownCommand {
                id: entry.command.clone(),
            });
            continue;
        };
        let id = found.command.id();
        if found.by_alias {
            problems.push(KeysProblem::Alias {
                alias: entry.command.clone(),
                id: id.clone(),
            });
        }
        let mut keys = Vec::new();
        for written in &entry.keys {
            match written.parse::<KeyCombo>() {
                Ok(key) if !keys.contains(&key) => keys.push(key),
                Ok(_) => {}
                Err(error) => problems.push(KeysProblem::InvalidKey {
                    command: entry.command.clone(),
                    key: written.clone(),
                    error,
                }),
            }
        }
        if overrides.insert(id.clone(), keys).is_some() {
            problems.push(KeysProblem::DuplicateCommand { id: id.clone() });
        }
    }

    let mut bindings = KeyBindings::default();
    let mut claimed: Vec<(KeyCombo, Vec<CommandId>)> = Vec::new();
    for command in registry.commands() {
        let keys = overrides
            .remove(command.id())
            .unwrap_or_else(|| command.default_keys().to_vec());
        for key in &keys {
            match claimed.iter_mut().find(|(k, _)| k == key) {
                Some((_, ids)) => ids.push(command.id().clone()),
                None => claimed.push((*key, vec![command.id().clone()])),
            }
            bindings.by_key.insert(*key, command.id().clone());
        }
        if !keys.is_empty() {
            bindings.by_command.insert(command.id().clone(), keys);
        }
    }
    for (key, commands) in claimed {
        if commands.len() > 1 {
            problems.push(KeysProblem::Conflict { key, commands });
        }
    }
    (bindings, problems)
}

/// A value in the `[keys]` table before flattening.
enum RawValue {
    Keys(Vec<String>),
    Nested(Vec<(String, RawValue)>),
}

impl<'de> Deserialize<'de> for RawValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RawValue, D::Error> {
        deserializer.deserialize_any(RawValueVisitor)
    }
}

struct RawValueVisitor;

impl<'de> Visitor<'de> for RawValueVisitor {
    type Value = RawValue;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a key such as \"Ctrl+Shift+P\", or a list of keys")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<RawValue, E> {
        Ok(RawValue::Keys(vec![v.to_owned()]))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<RawValue, A::Error> {
        let mut keys = Vec::new();
        while let Some(key) = seq.next_element::<KeyString>()? {
            keys.push(key.0);
        }
        Ok(RawValue::Keys(keys))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<RawValue, A::Error> {
        let mut entries = Vec::new();
        while let Some((name, value)) = map.next_entry::<String, RawValue>()? {
            entries.push((name, value));
        }
        Ok(RawValue::Nested(entries))
    }
}

/// One key string inside a list.
struct KeyString(String);

impl<'de> Deserialize<'de> for KeyString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<KeyString, D::Error> {
        struct KeyStringVisitor;
        impl Visitor<'_> for KeyStringVisitor {
            type Value = KeyString;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a key such as \"Ctrl+Shift+P\"")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<KeyString, E> {
                Ok(KeyString(v.to_owned()))
            }
        }
        deserializer.deserialize_str(KeyStringVisitor)
    }
}

fn flatten(prefix: &str, entries: Vec<(String, RawValue)>, out: &mut Vec<KeysEntry>) {
    for (name, value) in entries {
        let command = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}.{name}")
        };
        match value {
            RawValue::Keys(keys) => out.push(KeysEntry { command, keys }),
            RawValue::Nested(inner) => flatten(&command, inner, out),
        }
    }
}

impl<'de> Deserialize<'de> for KeysTable {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<KeysTable, D::Error> {
        struct TableVisitor;
        impl<'de> Visitor<'de> for TableVisitor {
            type Value = KeysTable;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a table of command IDs and keys")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<KeysTable, A::Error> {
                let RawValue::Nested(entries) = RawValueVisitor.visit_map(map)? else {
                    unreachable!("a map visits as a nested table");
                };
                let mut table = KeysTable::new();
                flatten("", entries, &mut table.entries);
                Ok(table)
            }
        }
        deserializer.deserialize_map(TableVisitor)
    }
}
