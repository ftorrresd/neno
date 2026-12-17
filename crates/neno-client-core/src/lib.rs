//! The headless neno Client: everything below the GUI, and the main test
//! seam (Seam 1) against real Hosts.
//!
//! - [`ssh`]: neno's built-in SSH client, with neno's own host-key checking
//!   (ADR 0008) and the user's ssh_config.
//! - [`config`]: the config file with the Client's Hosts and settings
//!   (ADR 0013).
//! - [`install`]: installing the Client's own `neno-server` Release on a
//!   Host over SSH, without SFTP (ADR 0004).
//! - [`replica`]: the Client's copy of an attached Session's terminal, kept
//!   in step with the worker's events and catch-ups.
//! - [`workspace`]: the Workspace state file, which neno restores at launch.

mod atomic_file;
pub mod config;
pub mod install;
pub mod replica;
mod secret;
pub mod ssh;
pub mod workspace;

pub use secret::Secret;
