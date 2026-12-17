//! The Client's desktop app: windows on Hosts, each showing Sessions.
//!
//! ```text
//!  main thread (event loop)                     client core (tokio, 2 threads)
//!  ───────────────────────────                  ──────────────────────────────
//!  neno_platform::run(Client)
//!   Client ── one Connection per window ──┐     connect: ssh_config, SSH login,
//!     │                                   │       install, bridge   (Connector)
//!     │  Connection (one Host)            │     create + attach Sessions
//!     │   ├─ View: renderer, notice       │     detach on close
//!     │   └─ Tabs ── AttachedSession ◄────┼──── terminal channel tasks
//!     │        (replica terminal, input,  │       └─ on_activity ─► Wake
//!     │         resize: all sync calls)   │
//!     └─ woken() ◄── Inbox (per window) ◄─┴──── results of spawned work
//! ```
//!
//! - [`Client`] is the [`neno_platform::App`]: it owns the [`Core`] and a
//!   [`Connection`] per window, routes the platform's events to them, and
//!   ends the loop when the last window has closed and detached.
//! - [`Core`] is the client core's tokio runtime. Anything that waits on
//!   the network (connecting, starting and attaching Sessions, detaching)
//!   runs there as a task, which posts its result to the window's inbox
//!   and wakes the event loop ([`Wake`]).
//! - A [`Connection`] lives on the event-loop thread and owns its Tabs'
//!   [`AttachedSession`](neno_client_core::bridge::AttachedSession)s, so
//!   frames are drawn straight from the replica terminals. Typing and
//!   resizing are non-blocking calls on them; reading their events (which
//!   applies output to the replicas) happens in [`Connection::woken`],
//!   within a time budget so a flood of output never starves the frames.
//! - A Connection draws through a [`Surface`]: the platform's window in
//!   the app, a headless surface in tests (no display needed).
//! - [`Connector`] says how Hosts are reached: over SSH, or (tests) a
//!   bridge on this computer.

mod client;
mod connection;
mod core;
mod input;
mod look;
mod surface;
mod tab;
mod view;

pub use client::Client;
pub use connection::{Closing, Connection, Next};
pub use core::{Connector, Core, Wake};
pub use look::Look;
pub use surface::Surface;
