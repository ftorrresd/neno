//! The headless neno Client: everything below the GUI, and the main test
//! seam (Seam 1) against real Hosts.
//!
//! - [`bridge`]: Sessions on a Host through `neno-server bridge`: connect
//!   to a Host, list, create, attach and detach Sessions, type into them.
//!   The API the GUI drives.
//! - [`channel`]: reaching a Host: a command run there on a channel of
//!   its own, with its stdin and stdout. How everything below reaches a
//!   Host, whatever carries the channels.
//! - [`connection`]: a Connection to a Host that reconnects by itself after
//!   the network drops and brings attached Sessions back. What the GUI
//!   holds for each Host's window.
//! - [`system_ssh`]: reaching a Host through the user's own `ssh`, one
//!   run per Host whose remote command is `neno-server mux --stdio`
//!   (ADR 0018); [`mux`] is the Client's half of that mux. Used when
//!   `NENO_SYSTEM_SSH=1` until it replaces the built-in client.
//! - [`ssh`]: neno's built-in SSH client, with neno's own host-key checking
//!   (ADR 0008) and the user's ssh_config.
//! - [`config`]: the config file with the Client's Hosts and settings
//!   (ADR 0013).
//! - [`diagnostics`]: why something doesn't work on a Host, from
//!   `neno-server doctor`: Sessions that didn't survive a logout, and the
//!   host policies that explain it.
//! - [`install`]: installing the Client's own `neno-server` Release on a
//!   Host over SSH, without SFTP (ADR 0004).
//! - [`releases`]: a Host's `neno-server` Releases side by side (ADR 0009):
//!   Update decisions, and each Session served by its own Release's bridge.
//!   What the GUI drives for a Host's Sessions.
//! - [`local`]: the Local Host, this computer's own account (ADR 0019).
//! - [`recipes`]: opening a Recipe (ADR 0017): its Tabs grouped by Host,
//!   each Tab's Session reused, Recovered or created, without duplicates.
//! - [`replica`]: the Client's copy of an attached Session's terminal, kept
//!   in step with the worker's events and catch-ups.
//! - [`transfer`]: Transfers and Drops: files between the Client's computer
//!   and a Host through `neno-server transfer`, verified and resumable.
//! - [`workspace`]: the Workspace state file, which neno restores at launch.

mod atomic_file;
mod base_dirs;
pub mod bridge;
pub mod channel;
pub mod config;
pub mod connection;
pub mod diagnostics;
pub mod install;
pub mod local;
pub mod mux;
pub mod recipes;
pub mod releases;
pub mod replica;
mod secret;
pub mod ssh;
pub mod system_ssh;
pub mod transfer;
pub mod workspace;

pub use secret::Secret;

/// This Client's Release ID: `NENO_RELEASE_ID` at build time, or
/// `<version>-dev`. Its built-in `neno-server`, if any, has the same.
pub const RELEASE_ID: &str = env!("NENO_CLIENT_RELEASE_ID");
