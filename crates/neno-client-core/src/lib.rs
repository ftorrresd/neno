//! The headless neno Client: everything below the GUI, and the main test
//! seam (Seam 1) against real Hosts.
//!
//! - [`ssh`]: neno's built-in SSH client, with neno's own host-key checking
//!   (ADR 0008) and the user's ssh_config.
//! - [`config`]: the config file with the Client's Hosts and settings
//!   (ADR 0013).
//! - [`workspace`]: the Workspace state file, which neno restores at launch.

mod atomic_file;
pub mod config;
mod secret;
pub mod ssh;
pub mod workspace;

pub use secret::Secret;
