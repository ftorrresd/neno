//! The Client's desktop app: windows on Hosts, each showing Sessions.
//!
//! ```text
//!  main thread (event loop)                     client core (tokio, 2 threads)
//!  ───────────────────────────                  ──────────────────────────────
//!  neno_platform::run(Client)
//!   Client ── one Connection per window ──┐     connect: ssh_config, SSH login,
//!     │                                   │       install, bridge   (Connector)
//!     │  Connection (one Host)            │     create + attach Sessions
//!     │   ├─ View: renderer, WindowUi     │     list Sessions (new-tab menu)
//!     │   │   (title bar, Tabs, banners)  │     detach on close
//!     │   └─ Tabs ── AttachedSession ◄────┼──── terminal channel tasks
//!     │        (replica terminal, input,  │       └─ on_activity ─► Wake
//!     │         resize: all sync calls)   │
//!     └─ woken() ◄── Inbox (per window) ◄─┴──── results of spawned work
//! ```
//!
//! - [`Client`] is the [`neno_platform::App`]: it owns the [`Core`] and a
//!   [`Connection`] per window, routes the platform's events to them, and
//!   ends the loop when the last window has closed and detached. Each
//!   Host has at most one window (opening it again brings that window
//!   forward), and one process holds them all: other `neno` commands
//!   reach it ([`crate::instance`]). The host picker is a window of its
//!   own ([`PickerWindow`]); a Host chosen there takes it over. The
//!   Client drives windows through a [`Desktop`]: the event loop, or a
//!   stand-in in tests. It saves the Workspace (its Host windows and the
//!   Sessions their Tabs show) whenever it changes and restores it at
//!   start ([`Client::with_workspace`]); a restored Tab attaches at once,
//!   which Recovers an Interrupted Session, and no other Session is
//!   Recovered.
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
//! - A Connection draws its own title bar with its Tabs in it, banners
//!   below it and any dialog or menu over the terminal
//!   ([`neno_render::ui::WindowUi`]), and puts the terminal in the space
//!   left ([`Connection`]'s module docs say more). It draws through a
//!   [`Surface`]: the platform's window in the app (without the desktop's
//!   decorations; the title bar asks it to move, resize, maximise), a
//!   headless surface in tests (no display needed).
//! - [`Connector`] says how Hosts are reached: over SSH, or (tests) a
//!   bridge on this computer.
//! - [`AppConfig`] is the config file, reloaded when it is saved (a bad
//!   file keeps the last good configuration, and each window says so in a
//!   banner and its title). It gives every Connection its [`Commands`]: a key bound to a
//!   command is the window's, and every other key goes to the terminal
//!   (ADR 0016). [`Connection`] runs commands in `run_command`, where each
//!   command's ticket adds its own.
//! - Alerts (a Session's bell or notification sequence) mark the Tab and
//!   go to the desktop through a [`Notifier`] unless the user is looking
//!   at the Tab; [`DesktopNotifications`] speaks D-Bus to the desktop's
//!   notification service on a thread of its own.

mod approvals;
mod client;
mod commands;
mod config;
mod connection;
mod core;
mod host_picker;
mod input;
mod look;
mod notify;
mod prompts;
mod recent;
mod surface;
mod tab;
mod view;

pub use approvals::RecipeApprovals;
pub use client::{Client, Desktop, no_such_recipe};
pub use commands::Commands;
pub use config::AppConfig;
pub use connection::{Closing, Connection, Next, PaletteHost, RecipeAnswer, WindowRequest};
pub use core::{Connector, Core, Wake};
pub use host_picker::{HostChoices, PickerNext, PickerWindow};
pub use look::Look;
pub use notify::{DesktopNotification, DesktopNotifications, Notifier};
pub use recent::RecentList;
pub use surface::Surface;
