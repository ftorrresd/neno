//! The headless neno Client: everything below the GUI, and the main test
//! seam (Seam 1) against real Hosts.
//!
//! - [`bridge`]: Sessions on a Host through `neno-server bridge`: connect
//!   to a Host, list, create, attach and detach Sessions, type into them.
//!   The API the GUI drives.
//! - [`connection`]: a Connection to a Host that reconnects by itself after
//!   the network drops and brings attached Sessions back. What the GUI
//!   holds for each Host's window.
//! - [`ssh`]: neno's built-in SSH client, with neno's own host-key checking
//!   (ADR 0008) and the user's ssh_config.
//! - [`config`]: the config file with the Client's Hosts and settings
//!   (ADR 0013).
//! - [`install`]: installing the Client's own `neno-server` Release on a
//!   Host over SSH, without SFTP (ADR 0004).
//! - [`releases`]: a Host's `neno-server` Releases side by side (ADR 0009):
//!   Update decisions, and each Session served by its own Release's bridge.
//!   What the GUI drives for a Host's Sessions.
//! - [`replica`]: the Client's copy of an attached Session's terminal, kept
//!   in step with the worker's events and catch-ups.
//! - [`transfer`]: Transfers and Drops: files between the Client's computer
//!   and a Host through `neno-server transfer`, verified and resumable.
//! - [`workspace`]: the Workspace state file, which neno restores at launch.

mod atomic_file;
pub mod bridge;
pub mod config;
pub mod connection;
pub mod install;
pub mod releases;
pub mod replica;
mod secret;
pub mod ssh;
pub mod transfer;
pub mod workspace;

pub use secret::Secret;
