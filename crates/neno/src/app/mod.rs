//! The Client's desktop app: Windows showing Sessions, and a Connection
//! per Host apart from them.
//!
//! ```text
//!  main thread (event loop)                     client core (tokio, 2 threads)
//!  ──────────────────────────────               ──────────────────────────────
//!  neno_platform::run(Client)
//!   Client
//!    ├─ Window (one per desktop window)
//!    │   ├─ View: renderer, WindowUi
//!    │   │   (title bar, Tabs, banners)
//!    │   ├─ Tabs ── AttachedSession ◄─────────┬──── terminal channel tasks
//!    │   │   │   (replica terminal, input,    │       └─ on_activity ─► Wake
//!    │   │   │    resize: all sync calls)     │
//!    │   │   └─ its Host's Connection (Rc)    │
//!    │   ├─ its Host's Connection (Rc)        │     create + attach Sessions,
//!    │   └─ woken() ◄── Inbox (per Window) ◄──┼──── list them, detach on close
//!    │                                        │
//!    └─ HostConnection (one per Host, by name)│     connect: ssh_config, SSH
//!        ├─ HostLink: the client core's ──────┼───►  login, install, bridge,
//!        │   Connection                       │       reconnect
//!        └─ take_events() ◄── Inbox ◄─────────┴──── states, login questions
//!             └─► Window::connection_events (of the Windows on that Host)
//! ```
//!
//! - [`Client`] is the [`neno_platform::App`]: it owns the [`Core`], the
//!   [`Window`]s (one per desktop window) and, apart from them, a
//!   `HostConnection` per Host that a Window shows. It routes the
//!   platform's events to the Windows, hands each Connection's events
//!   (its state, the login's questions) to the Windows that show its Host,
//!   and ends the loop when the last window has closed and detached. A
//!   Connection opens with the first Window on its Host and is
//!   disconnected after the last one closes. Each Window shows one Host
//!   for now and each Host has at most one Window (opening it again brings
//!   that window forward), and one process holds them all: other `neno`
//!   commands reach it ([`crate::instance`]). The host picker is a window
//!   of its own ([`PickerWindow`]); a Host chosen there takes it over. The
//!   Client drives windows through a [`Desktop`]: the event loop, or a
//!   stand-in in tests. It saves the Workspace (its Windows and the
//!   Sessions their Tabs show) whenever it changes and restores it at
//!   start ([`Client::with_workspace`]); a restored Tab attaches at once,
//!   which Recovers an Interrupted Session, and no other Session is
//!   Recovered.
//! - A `HostConnection` (`host_connection.rs`) is the app's side of one
//!   Host's Connection: the client core's Connection (which logs in,
//!   reconnects and brings Sessions back by itself) and the Prompter it
//!   logs in with. It lives on the event-loop thread behind an `Rc`, held
//!   by the Client, by each Window on its Host and by each Tab of a
//!   Session there. Its state and the login's questions come to its own
//!   inbox, which the Client empties into the Windows.
//! - [`Core`] is the client core's tokio runtime. Anything that waits on
//!   the network (connecting, starting and attaching Sessions, detaching)
//!   runs there as a task, which posts its result to the Window's inbox
//!   and wakes the event loop ([`Wake`]).
//! - A [`Window`] lives on the event-loop thread and owns its Tabs, each
//!   with its [`AttachedSession`](neno_client_core::bridge::AttachedSession),
//!   so frames are drawn straight from the replica terminals. Typing and
//!   resizing are non-blocking calls on them; reading their events (which
//!   applies output to the replicas) happens in [`Window::woken`],
//!   within a time budget so a flood of output never starves the frames.
//! - A Window draws its own title bar with its Tabs in it, banners below
//!   it and any dialog or menu over the terminal
//!   ([`neno_render::ui::WindowUi`]), and puts the terminal in the space
//!   left ([`Window`]'s module docs say more). It draws through a
//!   [`Surface`]: the platform's window in the app (without the desktop's
//!   decorations; the title bar asks it to move, resize, maximise), a
//!   headless surface in tests (no display needed).
//! - [`HostWindow`] is one Window on one Host with the Host's Connection,
//!   driven together on any surface: what tests drive without a Client.
//! - [`Connector`] says how Hosts are reached: over SSH, or (tests) a
//!   bridge on this computer.
//! - [`AppConfig`] is the config file, reloaded when it is saved (a bad
//!   file keeps the last good configuration, and each window says so in a
//!   banner and its title). It gives every Window its [`Commands`]: a key
//!   bound to a command is the Window's, and every other key goes to the
//!   terminal (ADR 0016). [`Window`] runs commands in `run_command`, where
//!   each command's ticket adds its own.
//! - Alerts (a Session's bell or notification sequence) mark the Tab and
//!   go to the desktop through a [`Notifier`] unless the user is looking
//!   at the Tab; [`DesktopNotifications`] speaks D-Bus to the desktop's
//!   notification service on a thread of its own.

mod approvals;
mod client;
mod commands;
mod config;
mod core;
mod host_connection;
mod host_picker;
mod host_window;
mod input;
mod look;
mod notify;
mod prompts;
mod recent;
mod surface;
mod tab;
mod view;
mod window;

pub use approvals::RecipeApprovals;
pub use client::{Client, Desktop, no_such_recipe};
pub use commands::Commands;
pub use config::AppConfig;
pub use core::{Connector, Core, Wake};
pub use host_connection::Closing;
pub use host_picker::{HostChoices, PickerNext, PickerWindow};
pub use host_window::HostWindow;
pub use look::Look;
pub use notify::{DesktopNotification, DesktopNotifications, Notifier};
pub use recent::RecentList;
pub use surface::Surface;
pub use window::{Next, PaletteHost, RecipeAnswer, Window, WindowRequest};
