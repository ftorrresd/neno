//! The config file's shape: what serde reads, field by field. The JSON
//! Schema is derived from these types, so it can't drift from the parser.
//!
//! A new table or setting is a new field here (with `#[serde(default)]`),
//! plus its checks and its place in the public model (see `notes/config.md`).

use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;
use serde::de::{self, Deserializer, Visitor};

/// The whole file. Every field is optional.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(super) struct ConfigFile {
    /// The Hosts, by name.
    pub hosts: BTreeMap<String, HostEntry>,
}

/// One Host's entry. Empty means the Host's name is all there is: an alias
/// from `~/.ssh/config` or a host name.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub(super) struct HostEntry {
    pub address: Option<String>,
    pub user: Option<String>,
    pub port: Option<Port>,
    pub identity_file: Option<String>,
}

/// A TCP port, 1 to 65535.
#[derive(Clone, Copy, Debug)]
pub(super) struct Port(pub u16);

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
