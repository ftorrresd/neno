//! One Host's Window together with that Host's Connection, driven as one.
//!
//! The [`Client`](super::Client) keeps Windows and Connections apart: it
//! hands each Connection's events to the Windows that show its Host and
//! disconnects it once none does. A [`HostWindow`] does the same for a
//! single Window on a single Host, on whatever surface it is given: what
//! the tests drive on a headless surface, without a Client or a desktop.
//! [`HostWindow::join`] opens another Window on the same Connection.

use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use std::sync::Arc;

use neno_client_core::config::{Host, Recipe};
use neno_client_core::recipes::HostTabs;
use neno_client_core::ssh::Prompter;
use neno_client_core::workspace::SavedConnection;
use neno_render::Fonts;

use super::core::Core;
use super::host_connection::{Closing, HostConnection};
use super::look::Look;
use super::surface::Surface;
use super::window::{Next, Window};

/// A Window on one Host, with the Host's Connection. It is the [`Window`]
/// for everything but opening, waking and closing.
pub struct HostWindow {
    window: Window,
    /// The Host's Connection.
    connection: Rc<HostConnection>,
    /// Whether this one opened the Connection: it takes the Connection's
    /// events, and disconnects it when it closes.
    owns_connection: bool,
}

impl HostWindow {
    /// Connects to `host` and opens its Window on `surface`: it shows that
    /// it is connecting at once, and a new Session as soon as it is
    /// attached.
    pub fn open(
        core: &Core,
        host: Host,
        fonts: Fonts,
        look: &Look,
        surface: &mut dyn Surface,
    ) -> HostWindow {
        let connection = HostConnection::open(&core.handle(), host);
        HostWindow {
            window: Window::open(core, connection.clone(), fonts, look, surface),
            connection,
            owns_connection: true,
        }
    }

    /// Opens another Window on this one's Connection, on `surface`: it
    /// starts from where the Connection is (a connected Host gets its new
    /// Session at once). This one keeps the Connection's events (the
    /// other hears only the state it opened in) and disconnects it.
    pub fn join(
        &self,
        core: &Core,
        fonts: Fonts,
        look: &Look,
        surface: &mut dyn Surface,
    ) -> HostWindow {
        let connection = self.connection.clone();
        HostWindow {
            window: Window::open(core, connection.clone(), fonts, look, surface),
            connection,
            owns_connection: false,
        }
    }

    /// Connects to `host` and opens its Window as the Workspace saved it
    /// (`saved`): see [`Window`]'s `restore`.
    pub fn restore(
        core: &Core,
        host: Host,
        saved: &SavedConnection,
        fonts: Fonts,
        look: &Look,
        surface: &mut dyn Surface,
    ) -> HostWindow {
        let connection = HostConnection::open(&core.handle(), host);
        HostWindow {
            window: Window::restore(core, connection.clone(), saved, fonts, look, surface),
            connection,
            owns_connection: true,
        }
    }

    /// Hands the Window what its Connection said, then what the client
    /// core sent it, and reads every Session's events.
    pub fn woken(&mut self, surface: &mut dyn Surface) -> Next {
        if self.owns_connection {
            let events = self.connection.take_events();
            self.window
                .connection_events(&self.connection, events, surface);
        }
        self.window.woken(surface)
    }

    /// Closes the Window (every Session detaches and keeps running on the
    /// Host), then the Connection if this one opened it.
    pub fn close(self) -> Closing {
        let core = self.window.core().clone();
        self.window.close();
        if self.owns_connection {
            self.connection.close(&core)
        } else {
            Closing::done()
        }
    }

    /// Opens `recipe`'s Tabs on the Window's Host (`tabs`), as
    /// [`Window`]'s `open_recipe` does for the app.
    pub fn open_recipe(
        &mut self,
        opening: u64,
        recipe: &Arc<Recipe>,
        tabs: &HostTabs,
        focus: Option<&str>,
    ) {
        let connection = self.connection.clone();
        self.window
            .open_recipe(opening, recipe, tabs, focus, connection);
    }

    /// The Prompter of the Host's Connection: what the SSH layer asks
    /// while logging in (a new host key, a passphrase, the password,
    /// one-time codes) comes to the Window's dialogs, and the user's
    /// answer goes back.
    pub fn prompter(&self) -> Arc<dyn Prompter> {
        self.connection.prompter()
    }
}

impl Deref for HostWindow {
    type Target = Window;

    fn deref(&self) -> &Window {
        &self.window
    }
}

impl DerefMut for HostWindow {
    fn deref_mut(&mut self) -> &mut Window {
        &mut self.window
    }
}
