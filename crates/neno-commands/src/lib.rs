//! neno's commands, without any display code (command-palette spec,
//! ADR 0016).
//!
//! - [`Registry`]: every neno action as a [`Command`] with a stable dotted
//!   [`CommandId`], a title, [`Condition`]s saying when it applies, whether it
//!   needs the Host connected, and an optional [`ValueStep`].
//! - [`KeysTable`] and [`KeyBindings`]: the config file's `[keys]` table on
//!   top of the default keys, its problems for `neno config check`, and
//!   [`KeyBindings::route`], which says whether a [`KeyEvent`] runs a command,
//!   drives the open palette, or reaches the terminal.
//! - [`search`] and [`RecentItems`]: the palette's fuzzy search, grouped by
//!   kind and boosted by the 50 most recently used items.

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
