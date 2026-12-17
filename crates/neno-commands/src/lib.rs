//! neno's commands, without any display code.

mod bindings;
mod key;
mod registry;
mod search;

pub use bindings::{KeyBindings, KeyRoute, KeysEntry, KeysProblem, KeysTable, PaletteKey};
pub use key::{Key, KeyCombo, KeyEvent, KeyParseError, Modifiers, NamedKey};
pub use registry::{
    Availability, Command, CommandId, Condition, Context, DisabledReason, InvalidCommandId,
    ListItems, Lookup, Prefill, Registry, RegistryError, TabContext, ValueStep, ids,
};
pub use search::{
    Candidate, FuzzyMatch, Hit, ItemKey, ItemKind, PaletteCommand, RECENT_CAPACITY, RecentItems,
    fuzzy_match, search,
};
