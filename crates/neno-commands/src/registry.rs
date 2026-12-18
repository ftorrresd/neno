//! The command registry (ADR 0016): every neno action as a command with a
//! stable ID, a title, an optional value step, conditions saying when it
//! applies, and whether it needs the Host connected.

use std::borrow::{Borrow, Cow};
use std::collections::HashMap;
use std::fmt;

use crate::key::KeyCombo;

/// The IDs of the built-in commands. They are part of the config file's
/// format: never change one, add an alias instead.
pub mod ids {
    pub const PALETTE_OPEN: &str = "palette.open";
    pub const TAB_NEW: &str = "tab.new";
    pub const TAB_CLOSE: &str = "tab.close";
    pub const TAB_NEXT: &str = "tab.next";
    pub const TAB_PREVIOUS: &str = "tab.previous";
    pub const HOST_CHOOSE: &str = "host.choose";
    pub const APP_QUIT: &str = "app.quit";
    pub const CLIPBOARD_COPY: &str = "clipboard.copy";
    pub const CLIPBOARD_PASTE: &str = "clipboard.paste";
    pub const SESSION_RENAME: &str = "session.rename";
    pub const SESSION_TERMINATE: &str = "session.terminate";
    pub const SESSION_TAKE_CONTROL: &str = "session.take_control";
    pub const SESSION_MOVE: &str = "session.move";
    pub const RELEASE_UPDATE: &str = "release.update";
    pub const TRANSFER_UPLOAD: &str = "transfer.upload";
    pub const TRANSFER_DOWNLOAD: &str = "transfer.download";
    pub const THEME_CHOOSE: &str = "theme.choose";
    pub const CONFIG_SHOW_PATH: &str = "config.show_path";
    pub const RECIPE_CHOOSE: &str = "recipe.choose";
    pub const RECIPE_RUN_AGAIN: &str = "recipe.run_again";
    /// The prefix of the per-Recipe commands, `recipe.open.<name>`.
    pub const RECIPE_OPEN_PREFIX: &str = "recipe.open.";
}

/// A stable, dotted command ID such as `tab.new`: two or more parts joined
/// by `.`, each made of ASCII letters, digits, `-` and `_`.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CommandId(String);

/// A string that isn't a valid command ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidCommandId(pub String);

impl fmt::Display for InvalidCommandId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} isn't a command ID: IDs are dotted names such as \"tab.new\"",
            self.0
        )
    }
}

impl std::error::Error for InvalidCommandId {}

impl CommandId {
    pub fn new(id: &str) -> Result<CommandId, InvalidCommandId> {
        let part_ok = |part: &str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        };
        if id.contains('.') && id.split('.').all(part_ok) {
            Ok(CommandId(id.to_owned()))
        } else {
            Err(InvalidCommandId(id.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CommandId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for CommandId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CommandId({:?})", self.0)
    }
}

impl Borrow<str> for CommandId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl PartialEq<str> for CommandId {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for CommandId {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

/// The window state that decides which commands apply. The Client fills it
/// in for the window the palette or key belongs to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Context {
    /// Whether the window's Connection to its Host is up.
    pub host_connected: bool,
    /// The focused Tab, if the window has one.
    pub tab: Option<TabContext>,
}

/// What the commands need to know about the focused Tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabContext {
    /// Another Client holds Control of the Tab's Session.
    pub read_only: bool,
    /// The Session's name, if it has one.
    pub session_name: Option<String>,
    /// The newest Release installed on the Host, when the Session runs on an
    /// older one, so it can Move there.
    pub move_to: Option<String>,
    /// The Session records a Recipe and Tab that still exist in the config
    /// file.
    pub recipe_tab: bool,
}

/// One condition a command needs before it applies. A command applies when
/// all of its conditions hold; with none, it always applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Condition {
    /// The window has a focused Tab.
    InTab,
    /// The focused Tab holds Control (it isn't read-only).
    HasControl,
    /// The focused Tab is read-only: another Client holds Control.
    ReadOnlyTab,
    /// The focused Tab's Session runs on an older Release than the newest
    /// one on the Host.
    OlderRelease,
    /// The focused Tab's Session records a Recipe and Tab that still exist.
    RecipeTab,
}

impl Condition {
    pub fn holds(self, ctx: &Context) -> bool {
        let Some(tab) = &ctx.tab else {
            return false;
        };
        match self {
            Condition::InTab => true,
            Condition::HasControl => !tab.read_only,
            Condition::ReadOnlyTab => tab.read_only,
            Condition::OlderRelease => tab.move_to.is_some(),
            Condition::RecipeTab => tab.recipe_tab,
        }
    }
}

/// Whether a command can be shown and run in a given window state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    /// It doesn't apply: the palette leaves it out.
    Hidden,
    /// The palette lists it, greyed out, with the reason.
    Disabled(DisabledReason),
    /// It can run.
    Enabled,
}

/// Why a command that applies can't run right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisabledReason {
    HostNotConnected,
}

impl fmt::Display for DisabledReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DisabledReason::HostNotConnected => f.write_str("Host not connected"),
        }
    }
}

/// A second step in the palette's box that asks for the value a command
/// needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueStep {
    /// A text field, such as a new name or a remote path.
    Text { prompt: String, prefill: Prefill },
    /// A list to pick from. With `preview`, the Client applies the
    /// highlighted item each time the highlight moves (the Theme picker).
    List { items: ListItems, preview: bool },
}

/// What a text step starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prefill {
    Empty,
    /// The focused Tab's Session name.
    SessionName,
}

/// What a list step lists. The Client supplies the items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListItems {
    Themes,
    Recipes,
}

impl ValueStep {
    /// The text a text step starts with in this window state. Empty for a
    /// list step.
    pub fn initial_text(&self, ctx: &Context) -> String {
        match self {
            ValueStep::Text {
                prefill: Prefill::SessionName,
                ..
            } => ctx
                .tab
                .as_ref()
                .and_then(|t| t.session_name.clone())
                .unwrap_or_default(),
            _ => String::new(),
        }
    }
}

/// One neno action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    id: CommandId,
    title: String,
    aliases: Vec<CommandId>,
    conditions: Vec<Condition>,
    needs_host: bool,
    value_step: Option<ValueStep>,
    default_keys: Vec<KeyCombo>,
}

/// The placeholder in a title that [`Command::title_in`] replaces with
/// [`TabContext::move_to`].
const RELEASE_PLACEHOLDER: &str = "{release}";

impl Command {
    /// A command that always applies, runs locally, has no value step and no
    /// default key. The `with_*`, `when` and `needing_host` methods add to it.
    pub fn new(id: CommandId, title: impl Into<String>) -> Command {
        Command {
            id,
            title: title.into(),
            aliases: Vec::new(),
            conditions: Vec::new(),
            needs_host: false,
            value_step: None,
            default_keys: Vec::new(),
        }
    }

    /// The command that opens the Recipe `name`: `recipe.open.<name>`.
    pub fn open_recipe(name: &str) -> Result<Command, InvalidCommandId> {
        let id = CommandId::new(&format!("{}{name}", ids::RECIPE_OPEN_PREFIX))
            .map_err(|_| InvalidCommandId(name.to_owned()))?;
        Ok(Command::new(id, format!("Open recipe {name}")))
    }

    /// Adds an old ID that keeps working in `[keys]` after a rename.
    pub fn with_alias(mut self, old: CommandId) -> Command {
        self.aliases.push(old);
        self
    }

    /// Adds a condition that must hold for the command to apply.
    pub fn when(mut self, condition: Condition) -> Command {
        self.conditions.push(condition);
        self
    }

    /// Marks the command as needing the Host connected.
    pub fn needing_host(mut self) -> Command {
        self.needs_host = true;
        self
    }

    pub fn with_value_step(mut self, step: ValueStep) -> Command {
        self.value_step = Some(step);
        self
    }

    /// Adds a default key, used when `[keys]` doesn't mention the command.
    pub fn with_default_key(mut self, key: KeyCombo) -> Command {
        self.default_keys.push(key);
        self
    }

    pub fn id(&self) -> &CommandId {
        &self.id
    }

    /// The title as registered, possibly with a `{release}` placeholder.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The title to show in this window state, with `{release}` filled in.
    pub fn title_in(&self, ctx: &Context) -> Cow<'_, str> {
        if !self.title.contains(RELEASE_PLACEHOLDER) {
            return Cow::Borrowed(&self.title);
        }
        let release = ctx
            .tab
            .as_ref()
            .and_then(|t| t.move_to.as_deref())
            .unwrap_or("newer release");
        Cow::Owned(self.title.replace(RELEASE_PLACEHOLDER, release))
    }

    pub fn aliases(&self) -> &[CommandId] {
        &self.aliases
    }

    pub fn conditions(&self) -> &[Condition] {
        &self.conditions
    }

    pub fn needs_host(&self) -> bool {
        self.needs_host
    }

    pub fn value_step(&self) -> Option<&ValueStep> {
        self.value_step.as_ref()
    }

    pub fn default_keys(&self) -> &[KeyCombo] {
        &self.default_keys
    }

    /// Whether the command applies, and if so whether it can run.
    pub fn availability(&self, ctx: &Context) -> Availability {
        if !self.conditions.iter().all(|c| c.holds(ctx)) {
            Availability::Hidden
        } else if self.needs_host && !ctx.host_connected {
            Availability::Disabled(DisabledReason::HostNotConnected)
        } else {
            Availability::Enabled
        }
    }
}

/// Why a command couldn't be registered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryError {
    /// The ID, or one of the aliases, is already a command's ID or alias.
    IdTaken(CommandId),
    /// A default key is already another command's default.
    DefaultKeyTaken { key: KeyCombo, by: CommandId },
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryError::IdTaken(id) => write!(f, "the command ID {id} is already taken"),
            RegistryError::DefaultKeyTaken { key, by } => {
                write!(f, "{key} is already the default key of {by}")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

/// A command found by [`Registry::lookup`].
#[derive(Clone, Copy, Debug)]
pub struct Lookup<'a> {
    pub command: &'a Command,
    /// It was found under an old ID: suggest the current one.
    pub by_alias: bool,
}

/// Every command the Client knows, in registration order.
#[derive(Clone, Debug, Default)]
pub struct Registry {
    commands: Vec<Command>,
    /// Every ID and alias, to the command's index and whether it's an alias.
    names: HashMap<CommandId, (usize, bool)>,
}

impl Registry {
    /// An empty registry.
    pub fn new() -> Registry {
        Registry::default()
    }

    /// The built-in commands of the MVP, command-palette, themes and recipes
    /// specs. Per-Recipe commands ([`Command::open_recipe`]) are added on top
    /// whenever the config file loads.
    pub fn builtin() -> Registry {
        let mut registry = Registry::new();
        for command in builtin_commands() {
            registry
                .register(command)
                .expect("built-in commands have distinct IDs and default keys");
        }
        registry
    }

    /// Adds a command. Fails, leaving the registry unchanged, if its ID or an
    /// alias is taken, or a default key is another command's default.
    pub fn register(&mut self, command: Command) -> Result<(), RegistryError> {
        for name in std::iter::once(&command.id).chain(&command.aliases) {
            if self.names.contains_key(name) {
                return Err(RegistryError::IdTaken(name.clone()));
            }
        }
        if let Some(dup) = command
            .aliases
            .iter()
            .enumerate()
            .find(|(i, a)| **a == command.id || command.aliases[..*i].contains(a))
        {
            return Err(RegistryError::IdTaken(dup.1.clone()));
        }
        for key in &command.default_keys {
            if let Some(other) = self.commands.iter().find(|c| c.default_keys.contains(key)) {
                return Err(RegistryError::DefaultKeyTaken {
                    key: *key,
                    by: other.id.clone(),
                });
            }
        }
        let index = self.commands.len();
        self.names.insert(command.id.clone(), (index, false));
        for alias in &command.aliases {
            self.names.insert(alias.clone(), (index, true));
        }
        self.commands.push(command);
        Ok(())
    }

    /// Every command, in registration order.
    pub fn commands(&self) -> impl ExactSizeIterator<Item = &Command> {
        self.commands.iter()
    }

    /// The command with this current ID (not an alias).
    pub fn get(&self, id: &str) -> Option<&Command> {
        match self.names.get(id) {
            Some(&(index, false)) => Some(&self.commands[index]),
            _ => None,
        }
    }

    /// The command with this ID or alias.
    pub fn lookup(&self, id_or_alias: &str) -> Option<Lookup<'_>> {
        self.names
            .get(id_or_alias)
            .map(|&(index, by_alias)| Lookup {
                command: &self.commands[index],
                by_alias,
            })
    }
}

fn builtin_commands() -> Vec<Command> {
    let id = |s: &str| CommandId::new(s).expect("built-in IDs are valid");
    let key = |s: &str| s.parse::<KeyCombo>().expect("built-in keys are valid");
    let text = |prompt: &str, prefill| ValueStep::Text {
        prompt: prompt.to_owned(),
        prefill,
    };
    use Condition::*;
    vec![
        Command::new(id(ids::PALETTE_OPEN), "Show command palette")
            .with_default_key(key("Ctrl+Shift+P")),
        Command::new(id(ids::TAB_NEW), "New tab")
            .needing_host()
            .with_default_key(key("Ctrl+Shift+T")),
        Command::new(id(ids::TAB_CLOSE), "Close tab (Detach)")
            .when(InTab)
            .with_default_key(key("Ctrl+Shift+W")),
        Command::new(id(ids::TAB_NEXT), "Next tab")
            .when(InTab)
            .with_default_key(key("Ctrl+PageDown")),
        Command::new(id(ids::TAB_PREVIOUS), "Previous tab")
            .when(InTab)
            .with_default_key(key("Ctrl+PageUp")),
        Command::new(id(ids::HOST_CHOOSE), "Open host picker")
            .with_default_key(key("Ctrl+Shift+N")),
        Command::new(id(ids::APP_QUIT), "Quit neno").with_default_key(key("Ctrl+Shift+Q")),
        Command::new(id(ids::CLIPBOARD_COPY), "Copy")
            .when(InTab)
            .with_default_key(key("Ctrl+Shift+C")),
        Command::new(id(ids::CLIPBOARD_PASTE), "Paste")
            .when(HasControl)
            .needing_host()
            .with_default_key(key("Ctrl+Shift+V")),
        Command::new(id(ids::SESSION_RENAME), "Rename session")
            .when(InTab)
            .needing_host()
            .with_value_step(text("Session name", Prefill::SessionName)),
        Command::new(id(ids::SESSION_TERMINATE), "Terminate session")
            .when(InTab)
            .needing_host(),
        Command::new(id(ids::SESSION_TAKE_CONTROL), "Take back Control")
            .when(ReadOnlyTab)
            .needing_host(),
        Command::new(id(ids::SESSION_MOVE), "Move to {release}")
            .when(OlderRelease)
            .needing_host(),
        Command::new(id(ids::RELEASE_UPDATE), "Update neno-server").needing_host(),
        Command::new(id(ids::TRANSFER_UPLOAD), "Upload…")
            .needing_host()
            .with_value_step(text("Remote path", Prefill::Empty)),
        Command::new(id(ids::TRANSFER_DOWNLOAD), "Download…")
            .needing_host()
            .with_value_step(text("Remote path", Prefill::Empty)),
        Command::new(id(ids::THEME_CHOOSE), "Theme…").with_value_step(ValueStep::List {
            items: ListItems::Themes,
            preview: true,
        }),
        Command::new(id(ids::CONFIG_SHOW_PATH), "Show config file location"),
        Command::new(id(ids::RECIPE_CHOOSE), "Open recipe…").with_value_step(ValueStep::List {
            items: ListItems::Recipes,
            preview: false,
        }),
        Command::new(id(ids::RECIPE_RUN_AGAIN), "Run Recipe commands again")
            .when(RecipeTab)
            .when(HasControl)
            .needing_host(),
    ]
}
