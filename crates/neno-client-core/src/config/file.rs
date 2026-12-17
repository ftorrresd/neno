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
    /// The Hosts neno connects to, by name: `[hosts.<name>]`. The name is
    /// what the window title, the host picker and Recipes show. Every
    /// alias in ~/.ssh/config is a Host already, without an entry here; an
    /// entry can also be just the alias (`[hosts.dev]`), so that it has
    /// neno settings of its own. ~/.ssh/config is read on every connect,
    /// and a Host's own settings win over it.
    #[schemars(extend("propertyNames" = { "minLength": 1, "pattern": "^\\S(.*\\S)?$" }))]
    pub hosts: BTreeMap<String, HostEntry>,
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
