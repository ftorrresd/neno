//! The headless neno Client: everything below the GUI, and the main test
//! seam (Seam 1) against real Hosts.
//!
//! - [`ssh`]: neno's built-in SSH client, with neno's own host-key checking
//!   (ADR 0008).

mod secret;
pub mod ssh;

pub use secret::Secret;
