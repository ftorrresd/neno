//! The Client's configuration file (ADR 0013): Hosts and settings in one
//! hand-editable TOML file at [`default_path`].
//!
//! - [`Config::parse`] reads the file's text into a [`Config`], or reports
//!   every problem it finds as a [`Diagnostic`] with a line number. This is
//!   what `neno config check` prints.
//! - [`LiveConfig`] is the configuration in effect. Reload it whenever a
//!   [`ConfigWatcher`] says the file may have changed: a bad file leaves
//!   the last good configuration in effect, and [`LiveConfig::problem`]
//!   says what to show in the window.
//! - [`ConfigEdit`] changes the file from code (the "Add host" form, the
//!   Theme picker, key bindings), keeping comments and formatting. The
//!   watcher then reloads it like any other save.
//! - [`schema`] is the file's JSON Schema (`neno config schema`).
//!
//! # Adding a table or setting
//!
//! 1. Add a field to `ConfigFile` in `file.rs`, with `#[serde(default)]`.
//!    Its doc comment is its description in the JSON Schema, for users and
//!    coding agents. A type from another crate needs a JSON Schema:
//!    `#[schemars(schema_with = "…")]` (`[keys]` lists the command IDs
//!    and aliases of `Registry::builtin()` that way, in `keys.rs`).
//! 2. Add its checked form to [`Config`], built in [`Config::parse`].
//! 3. Check it there: report through `Problems::error` or `Problems::add`
//!    with the key's path (`["hosts", "web", "port"]`), which finds the
//!    line. Errors make the whole file invalid; warnings
//!    ([`Severity::Warning`]) don't. Checks that need more than the text
//!    (the ssh_config aliases Recipes can name, the themes folder) get it
//!    from [`CheckContext`], which `neno config check`, [`LiveConfig`] and
//!    [`ConfigEdit`] fill alike: add a field there. (`[keys]` needs only
//!    [`Config::commands`]: the built-in commands and the file's own
//!    Recipes.)
//! 4. Add valid and invalid samples to the schema-agreement test
//!    (`tests/config_schema.rs`).
//! 5. Teach it to coding agents: a section in the configuration skill
//!    (`skills/neno-config/` at the repository root) with examples, which
//!    CI runs through `neno config check`. The module docs of
//!    `crates/neno/tests/skill_examples.rs` say how to mark them.

mod context;
mod diagnostic;
mod edit;
mod file;
mod font;
mod host;
mod keys;
mod live;
mod parse;
mod recipe;
mod schema;
mod theme;
mod themes;
mod watch;

use std::fmt;
use std::path::{Path, PathBuf};

use neno_commands::{KeyBindings, KeysTable, Registry};

pub use context::CheckContext;
pub use diagnostic::{Diagnostic, Location, Severity};
pub use edit::{ConfigEdit, EditError, EditValue};
pub use font::Font;
pub use host::Host;
pub use live::{ConfigError, LiveConfig, Reload, load};
pub use recipe::{Recipe, RecipeTab};
pub use schema::schema;
pub use themes::{UserThemes, themes_folder};
pub use watch::ConfigWatcher;

use file::ConfigFile;
use parse::{Problems, Source};

/// The configuration: what the config file says, checked. The default is
/// what an empty or missing file means.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// The default Theme's name as written (names compare without regard
    /// to case); `None`: Tokyo Night. [`Config::theme_name`] is the name in
    /// effect.
    pub theme: Option<String>,
    /// Bold text in terminal colours 0–7 is drawn in colours 8–15.
    pub bold_is_bright: bool,
    /// The Hosts with an entry in the file, in file order.
    pub hosts: Vec<Host>,
    /// The Recipes, in file order.
    pub recipes: Vec<Recipe>,
    /// The `[keys]` table as written: which commands get keys other than
    /// their defaults. [`Config::key_bindings`] is the keys in effect.
    pub keys: KeysTable,
    /// The terminal font.
    pub font: Font,
}

/// A config file that can be used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    /// What it says.
    pub config: Config,
    /// Problems that don't stop it from being used.
    pub warnings: Vec<Diagnostic>,
}

/// A config file that can't be used. The last good configuration stays in
/// effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid {
    /// Every problem found, errors and warnings, in file order. At least
    /// one is an error.
    pub diagnostics: Vec<Diagnostic>,
}

impl Config {
    /// Reads a config file's text and checks it. What the check needs from
    /// outside the file, such as which Hosts ~/.ssh/config has, comes from
    /// `context` ([`CheckContext::for_current_user`], or
    /// [`CheckContext::default`] for none).
    pub fn parse(text: &str, context: &CheckContext) -> Result<Parsed, Invalid> {
        let source = match Source::parse(text) {
            Ok(source) => source,
            Err(syntax) => {
                return Err(Invalid {
                    diagnostics: vec![syntax],
                });
            }
        };
        let mut problems = Problems::new(&source);
        let file: ConfigFile = source.deserialize(&mut problems);
        // Recipes can name a Host whose entry has errors: those are
        // reported once, at the Host.
        let host_names: Vec<String> = file.hosts.keys().cloned().collect();
        let mut config = Config {
            theme: theme::theme(file.theme, context, &mut problems),
            bold_is_bright: file.bold_is_bright,
            hosts: host::hosts(file.hosts, context, &source, &mut problems),
            recipes: recipe::recipes(file.recipes, &host_names, context, &source, &mut problems),
            keys: KeysTable::default(),
            font: font::font(file.font, context, &mut problems),
        };
        // `[keys]` can name the commands of the file's own Recipes.
        keys::check(&file.keys, &config.commands(), &source, &mut problems);
        config.keys = file.keys;
        let failed = problems.error_count() > 0;
        let diagnostics = problems.into_sorted();
        if failed {
            Err(Invalid { diagnostics })
        } else {
            Ok(Parsed {
                config,
                warnings: diagnostics,
            })
        }
    }

    /// The name of the default Theme: the file's `theme`, else Tokyo
    /// Night.
    pub fn theme_name(&self) -> &str {
        self.theme.as_deref().unwrap_or(neno_theme::DEFAULT_THEME)
    }

    /// The name of the Theme of `host`'s window: the Host's own `theme`,
    /// else the default ([`Config::theme_name`]). A Host without an entry
    /// (an ssh_config alias) has the default.
    pub fn theme_name_for(&self, host: &str) -> &str {
        self.host(host)
            .and_then(|host| host.theme.as_deref())
            .unwrap_or_else(|| self.theme_name())
    }

    /// The Host with an entry named `name`.
    pub fn host(&self, name: &str) -> Option<&Host> {
        self.hosts.iter().find(|host| host.name == name)
    }

    /// The Recipe named `name`.
    pub fn recipe(&self, name: &str) -> Option<&Recipe> {
        self.recipes.iter().find(|recipe| recipe.name == name)
    }

    /// Every command this configuration has (ADR 0016): the built-in
    /// commands, then `recipe.open.<name>` for each Recipe.
    pub fn commands(&self) -> Registry {
        keys::registry(&self.recipes)
    }

    /// The keys in effect: each command's default keys, replaced by the
    /// `[keys]` table's for the commands it lists.
    pub fn key_bindings(&self) -> KeyBindings {
        let mut bindings = KeyBindings::default();
        // The table was checked when the file was read: it applies.
        bindings.apply(&self.commands(), &self.keys);
        bindings
    }
}

impl Invalid {
    /// The errors (not the warnings).
    pub fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter().filter(|problem| problem.is_error())
    }
}

/// The first error, and how many more there are.
impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut errors = self.errors();
        match errors.next() {
            Some(first) => write!(f, "{first}")?,
            None => f.write_str("invalid config file")?,
        }
        match errors.count() {
            0 => Ok(()),
            1 => f.write_str(" (and 1 more error)"),
            more => write!(f, " (and {more} more errors)"),
        }
    }
}

impl std::error::Error for Invalid {}

/// The config file: `$XDG_CONFIG_HOME/neno/config.toml`, or
/// `~/.config/neno/config.toml`. `None` without either variable.
pub fn default_path() -> Option<PathBuf> {
    let config_home = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) if Path::new(&dir).is_absolute() => PathBuf::from(dir),
        _ => std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())?
            .join(".config"),
    };
    Some(config_home.join("neno/config.toml"))
}
