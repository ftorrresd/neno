//! The headless neno Client: everything below the GUI, and the main test
//! seam (Seam 1) against real Hosts.
//!
//! - [`ssh`]: neno's built-in SSH client, with neno's own host-key checking
//!   (ADR 0008) and the user's ssh_config.
//! - [`replica`]: the Client's copy of an attached Session's terminal, kept
//!   in step with the worker's events and catch-ups.

pub mod replica;
mod secret;
pub mod ssh;

pub use secret::Secret;
