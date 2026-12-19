//! One Host's Window together with that Host's Connection, driven as one.
//!
//! The [`Client`](super::Client) keeps Windows and Connections apart: it
//! hands each Connection's events to the Windows that show its Host and
//! disconnects it once none does. A [`HostWindow`] does the same for a
//! single Window on a single Host, on whatever surface it is given: what
//! the tests drive on a headless surface, without a Client or a desktop.
//! [`HostWindow::join`] opens another Window on the same Connection.

use std::ops::{Deref, DerefMut};

use neno_client_core::config::Host;
use neno_client_core::workspace::SavedConnection;
use neno_render::Fonts;

use super::core::Core;
use super::host_connection::HostConnection;
use super::look::Look;
use super::surface::Surface;
use super::window::{Closing, Next, Window};

/// A Window on one Host, with the Host's Connection. It is the [`Window`]
/// for everything but opening, waking and closing.
pub struct HostWindow {
    window: Window,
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
            window: Window::open(core, connection, fonts, look, surface),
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
        let connection = self.window.connection().clone();
        HostWindow {
            window: Window::open(core, connection, fonts, look, surface),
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
            window: Window::restore(core, connection, saved, fonts, look, surface),
            owns_connection: true,
        }
    }

    /// Hands the Window what its Connection said, then what the client
    /// core sent it, and reads every Session's events.
    pub fn woken(&mut self, surface: &mut dyn Surface) -> Next {
        if self.owns_connection {
            let connection = self.window.connection().clone();
            let events = connection.take_events();
            self.window.connection_events(&connection, events, surface);
        }
        self.window.woken(surface)
    }

    /// Closes the Window (every Session detaches and keeps running on the
    /// Host), then the Connection if this one opened it.
    pub fn close(self) -> Closing {
        let connection = self.window.connection().clone();
        let core = self.window.core().clone();
        self.window.close();
        match self.owns_connection {
            true => connection.close(&core),
            false => Closing::done(),
        }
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
