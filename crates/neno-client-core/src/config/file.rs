//! The config file's shape: what serde reads, field by field. The JSON
//! Schema is derived from these types, so it can't drift from the parser:
//! the doc comments of the fields are the schema's descriptions, written
//! for users and coding agents.
//!
//! A new table or setting is a new field here (with `#[serde(default)]`),
//! plus its checks and its place in the public model (see `notes/config.md`).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use neno_commands::KeysTable;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use serde::de::{self, Deserializer, Visitor};

/// neno's config file: the Client's Hosts and settings. `neno config path`
/// prints where it is, and `neno config check` checks it. neno reloads it
/// whenever it is saved. Every key is optional.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
#[schemars(title = "neno configuration")]
pub(super) struct ConfigFile {
    /// The Theme: the colours of the terminal and of neno's own window, by
    /// name, such as `"Dracula"` or `"Catppuccin Latte"`; case doesn't
    /// matter. Default: `"Tokyo Night"`. The examples are the Themes
    /// bundled with neno. Saving a new Theme repaints every open Tab,
    /// scrollback included; colours that programs set themselves stay.
    /// Your own Themes are files in the themes folder next to this file
    /// (`themes/`): `<name>.toml` in neno's format (`$defs.ThemeFile`), or
    /// a Ghostty theme file as downloaded, named after the whole file name.
    /// A Theme there replaces a bundled Theme of the same name, and is
    /// applied again whenever its file is saved.
    #[schemars(
        schema_with = "super::theme::schema",
        extend("default" = neno_theme::DEFAULT_THEME)
    )]
    pub theme: Option<String>,
    /// Whether bold text in the first eight terminal colours (0–7) is drawn
    /// in their bright versions (8–15), as many older terminals do.
    /// Default: `false`, so bold text keeps its colour.
    pub bold_is_bright: bool,
    /// The Hosts neno connects to, by name: `[hosts.<name>]`. The name is
    /// what the window title, the host picker and Recipes show. Every
    /// alias in ~/.ssh/config is a Host already, without an entry here; an
    /// entry can also be just the alias (`[hosts.dev]`), so that it has
    /// neno settings of its own. ~/.ssh/config is read on every connect,
    /// and a Host's own settings win over it. `local` is the Local Host,
    /// this computer, reached without SSH: `[hosts.local]` may set only
    /// `theme` and `clipboard-write`, and a `local` alias in ~/.ssh/config
    /// is never used.
    #[schemars(
        extend("propertyNames" = { "minLength": 1, "pattern": "^\\S(.*\\S)?$" }),
        transform = local_host_schema
    )]
    pub hosts: BTreeMap<String, HostEntry>,
    /// Recipes, by name: `[recipes.<name>]`, each with its Tabs as
    /// `[[recipes.<name>.tabs]]`. A Recipe opens its Tabs in one step: in
    /// each new Session, neno types the Tab's commands at the shell's
    /// prompt, one at a time, stopping at the first that fails. Opening a
    /// Recipe again reuses the Sessions it created, and runs commands only
    /// in Sessions it creates; Sessions Recovered after a reboot never run
    /// them again by themselves. neno shows the commands and asks before
    /// running them the first time, and again after they change. The name
    /// uses only ASCII letters, digits, `-` and `_`; the command palette
    /// shows it.
    #[schemars(extend("propertyNames" = { "pattern": NAME_PATTERN }))]
    pub recipes: BTreeMap<String, RecipeEntry>,
    /// Key bindings: which keys run which of neno's commands, by command
    /// ID. Each entry replaces the command's default keys with one key
    /// (`"palette.open" = "Ctrl+P"`) or a list of keys, the first of which
    /// the command palette shows. An empty list (`"tab.new" = []`) unbinds
    /// the command, so that its key reaches the program in the terminal;
    /// every key no command has goes there too. A key is one combination
    /// of modifiers (Ctrl, Alt, Shift, Super) and a key, joined by `+`:
    /// `Ctrl+Shift+P`, `Ctrl+PageDown`, `Alt+F1`. A letter or other
    /// character means the key that types it on the current keyboard
    /// layout. A key can run only one command.
    #[schemars(schema_with = "super::keys::schema")]
    pub keys: KeysTable,
    /// The terminal font: `[font]`. Without it, neno draws with the font
    /// built into it, JetBrainsMono Nerd Font Mono, at 12 points.
    pub font: FontEntry,
}

/// The terminal font. Every key is optional.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[schemars(rename = "Font")]
pub(super) struct FontEntry {
    /// The font family, as installed on this computer, such as
    /// `"DejaVu Sans Mono"`; case doesn't matter. neno finds fonts in the
    /// folders fonts.conf lists (~/.local/share/fonts, /usr/share/fonts,
    /// ...) without the fontconfig library; `neno config fonts` lists the
    /// families it finds. Default: `"JetBrainsMono Nerd Font Mono"`, built
    /// into neno, which has Nerd Font icons and Powerline symbols. Choose a
    /// monospaced family; characters a family lacks come from other
    /// installed fonts.
    #[schemars(
        regex(pattern = r"^\S(.*\S)?$"),
        extend("allOf" = [{ "pattern": NO_CONTROL_PATTERN }])
    )]
    pub family: Option<String>,
    /// The font size in points, such as `12` or `10.5`; neno scales it for
    /// HiDPI displays. Default: 12.
    pub size: Option<FontSize>,
}

/// The names of Recipes and their Tabs: ASCII letters, digits, `-` and
/// `_`, so that a Recipe's name can be part of a command ID (ADR 0016).
pub(super) const NAME_PATTERN: &str = "^[A-Za-z0-9_-]+$";

/// Text a shell or path can't hold: line breaks, tabs and other control
/// characters (Unicode category Cc).
const NO_CONTROL_PATTERN: &str = "^[^\\x00-\\x1f\\x7f-\\x9f]*$";

/// `[hosts.local]` in the schema: a Host without the settings only SSH
/// uses ([`HostEntry::ssh_settings`]).
fn local_host_schema(schema: &mut schemars::Schema) {
    let forbidden: serde_json::Map<String, serde_json::Value> = HostEntry::default()
        .ssh_settings()
        .into_iter()
        .map(|(key, _)| (key.to_owned(), serde_json::Value::Bool(false)))
        .collect();
    schema.insert(
        "properties".to_owned(),
        serde_json::json!({
            (crate::local::LOCAL_HOST): {
                "description": "The Local Host: this computer, reached without SSH. \
                    It needs no entry; one may set only `theme` and `clipboard-write`.",
                "$ref": "#/$defs/Host",
                "properties": forbidden,
            }
        }),
    );
}

/// One Host. An empty entry is just the name: an alias from ~/.ssh/config
/// or a host name.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[schemars(rename = "Host")]
pub(super) struct HostEntry {
    /// The host name, IP address or ~/.ssh/config alias to connect to.
    /// Default: the Host's name.
    #[schemars(regex(pattern = r"^[^\s-]\S*$"))]
    pub address: Option<String>,
    /// The user to log in as. Default: ~/.ssh/config's User, else the local
    /// user.
    #[schemars(length(min = 1))]
    pub user: Option<String>,
    /// The SSH port. Default: ~/.ssh/config's Port, else 22.
    pub port: Option<Port>,
    /// A private key file (OpenSSH, PKCS#8 or PuTTY format) to try first,
    /// before the keys ~/.ssh/config names, like `ssh -i`. Its key is used
    /// through the ssh-agent when the agent holds it. `~` is the home
    /// directory, and relative paths are relative to it.
    #[schemars(length(min = 1))]
    pub identity_file: Option<String>,
    /// Whether programs on this Host may put text on this computer's
    /// clipboard (OSC 52, as when vim or tmux yanks). Only the window in
    /// Control of a Session takes them. Programs can never read the
    /// clipboard, whatever this says. Default: true; false locks down a
    /// Host you don't trust.
    #[schemars(extend("default" = true))]
    pub clipboard_write: Option<bool>,
    /// This Host's own Theme, by name, like the top-level `theme`: its
    /// window, chrome included, is drawn in it, so that a Host such as
    /// production looks different from every other. Default: the
    /// top-level `theme`. For a Host that is only an alias in
    /// ~/.ssh/config, an entry holding just this (`[hosts.prod]`,
    /// `theme = "..."`) is enough.
    // `default`: `schema_with` hides the `Option`, which would make the
    // key required in the schema.
    #[serde(default)]
    #[schemars(schema_with = "super::theme::schema")]
    pub theme: Option<String>,
}

impl HostEntry {
    /// The settings only SSH uses, by their keys in the file, and whether
    /// this entry sets each: the Local Host has none of them.
    pub(super) fn ssh_settings(&self) -> [(&'static str, bool); 4] {
        [
            ("address", self.address.is_some()),
            ("user", self.user.is_some()),
            ("port", self.port.is_some()),
            ("identity-file", self.identity_file.is_some()),
        ]
    }
}

/// One Recipe: its Tabs, and the Host they open on unless they name
/// their own.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[schemars(rename = "Recipe")]
pub(super) struct RecipeEntry {
    /// The Host of every Tab that doesn't name its own: a Host in
    /// `[hosts]`, an alias in ~/.ssh/config, or `local`, the Local Host.
    #[schemars(length(min = 1))]
    pub host: Option<String>,
    /// The Tabs, in the order they open, after the Tabs already open in
    /// each Host's window. The Recipe's Tabs may be on several Hosts.
    #[schemars(length(min = 1))]
    pub tabs: Vec<TabEntry>,
}

/// One Tab of a Recipe, and the Session it creates.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[schemars(rename = "RecipeTab")]
pub(super) struct TabEntry {
    /// The Tab's name, different from the Recipe's other Tabs: ASCII
    /// letters, digits, `-` and `_`. It is the name of the Session the Tab
    /// creates. Opening the Recipe again finds that Session by the Recipe's
    /// and the Tab's names, even if the Session was renamed since.
    #[schemars(regex(pattern = NAME_PATTERN))]
    pub name: String,
    /// The Tab's Host: a Host in `[hosts]`, an alias in ~/.ssh/config, or
    /// `local`, the Local Host. Default: the Recipe's `host`.
    #[schemars(length(min = 1))]
    pub host: Option<String>,
    /// The directory on the Host that the shell starts in, instead of a
    /// `cd` command. `~` is the home directory on the Host, and a relative
    /// path starts there. If it doesn't exist, the shell starts in the home
    /// directory and the Tab shows a warning.
    #[schemars(length(min = 1), regex(pattern = NO_CONTROL_PATTERN))]
    pub directory: Option<String>,
    /// The commands to type into the new Session's shell, in order, each
    /// when the prompt is ready and the one before it succeeded. One
    /// command per string, without line breaks; a long-running command,
    /// like a dev server, goes last. They run only in bash and zsh; other
    /// shells show them in a banner instead. There are no environment
    /// settings: a command can `export` what the others need.
    #[serde(default)]
    #[schemars(extend("default" = []))]
    pub commands: Vec<Command>,
    /// Whether to focus this Tab once the Recipe is open. At most one Tab
    /// of a Recipe can; without one, the first Tab is focused.
    #[serde(default)]
    pub focus: bool,
}

/// A command of a Recipe's Tab.
#[derive(Debug, Deserialize)]
#[serde(transparent)]
pub(super) struct Command(pub String);

impl JsonSchema for Command {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "Command".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "string", "pattern": "\\S", "allOf": [{ "pattern": NO_CONTROL_PATTERN }] })
    }
}

/// A TCP port, 1 to 65535.
#[derive(Clone, Copy, Debug)]
pub(super) struct Port(pub u16);

impl JsonSchema for Port {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "Port".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "integer", "minimum": 1, "maximum": 65535 })
    }
}

impl<'de> Deserialize<'de> for Port {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Port, D::Error> {
        struct PortVisitor;

        impl Visitor<'_> for PortVisitor {
            type Value = Port;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a port number from 1 to 65535")
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Port, E> {
                match u16::try_from(value) {
                    Ok(port) if port > 0 => Ok(Port(port)),
                    _ => Err(E::invalid_value(de::Unexpected::Signed(value), &self)),
                }
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Port, E> {
                match u16::try_from(value) {
                    Ok(port) if port > 0 => Ok(Port(port)),
                    _ => Err(E::invalid_value(de::Unexpected::Unsigned(value), &self)),
                }
            }
        }

        deserializer.deserialize_any(PortVisitor)
    }
}

/// A font size in points, from [`FontSize::MIN`] to [`FontSize::MAX`].
#[derive(Clone, Copy, Debug)]
pub(super) struct FontSize(pub f32);

impl FontSize {
    pub(super) const MIN: f32 = 4.0;
    pub(super) const MAX: f32 = 144.0;
}

impl JsonSchema for FontSize {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "FontSize".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "number", "minimum": FontSize::MIN, "maximum": FontSize::MAX })
    }
}

impl<'de> Deserialize<'de> for FontSize {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<FontSize, D::Error> {
        struct SizeVisitor;

        impl SizeVisitor {
            fn check<E: de::Error>(
                &self,
                size: f64,
                unexpected: de::Unexpected<'_>,
            ) -> Result<FontSize, E> {
                if (f64::from(FontSize::MIN)..=f64::from(FontSize::MAX)).contains(&size) {
                    Ok(FontSize(size as f32))
                } else {
                    Err(E::invalid_value(unexpected, self))
                }
            }
        }

        impl Visitor<'_> for SizeVisitor {
            type Value = FontSize;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(
                    f,
                    "a size in points from {} to {}",
                    FontSize::MIN,
                    FontSize::MAX
                )
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<FontSize, E> {
                self.check(value as f64, de::Unexpected::Signed(value))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<FontSize, E> {
                self.check(value as f64, de::Unexpected::Unsigned(value))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<FontSize, E> {
                self.check(value, de::Unexpected::Float(value))
            }
        }

        deserializer.deserialize_any(SizeVisitor)
    }
}
