//! neno's commands, without any display code.

mod key;
mod registry;

pub use key::{Key, KeyCombo, KeyEvent, KeyParseError, Modifiers, NamedKey};
pub use registry::{
    Availability, Command, CommandId, Condition, Context, DisabledReason, InvalidCommandId,
    ListItems, Lookup, Prefill, Registry, RegistryError, TabContext, ValueStep, ids,
};
