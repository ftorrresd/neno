//! One Host's Window together with that Host's Connection, driven as one.
//!
//! The [`Client`](super::Client) keeps Windows and Connections apart: it
//! hands each Connection's events to the Windows that show its Host and
//! disconnects it once none does. A [`Connection`] does the same for a
//! single Window on a single Host, on whatever surface it is given: what
//! the tests drive on a headless surface, without a Client or a desktop.

use std::ops::{Deref, DerefMut};

use neno_client_core::config::Host;
use neno_client_core::workspace::SavedConnection;
use neno_render::Fonts;

use super::core::Core;
use super::host_connection::HostConnection;
use super::look::Look;
use super::surface::Surface;
use super::window::{Closing, Next, Window};

/// A Window on one Host, with the Host's Connection of its own. It is the
/// [`Window`] for everything but opening, waking and closing.
pub struct Connection {
    window: Window,
}

impl Connection {
    /// Connects to `host` and opens its Window on `surface`: it shows that
    /// it is connecting at once, and a new Session as soon as it is
    /// attached.
    pub fn open(
        core: &Core,
        host: Host,
        fonts: Fonts,
        look: &Look,
        surface: &mut dyn Surface,
    ) -> Connection {
        let connection = HostConnection::open(&core.handle(), host);
        Connection {
            window: Window::open(core, connection, fonts, look, surface),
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
    ) -> Connection {
        let connection = HostConnection::open(&core.handle(), host);
        Connection {
            window: Window::restore(core, connection, saved, fonts, look, surface),
        }
    }

    /// Hands the Window what its Connection said, then what the client
    /// core sent it, and reads every Session's events.
    pub fn woken(&mut self, surface: &mut dyn Surface) -> Next {
        let events = self.window.connection().take_events();
        self.window.connection_events(events, surface);
        self.window.woken(surface)
    }

    /// Closes the Window (every Session detaches and keeps running on the
    /// Host), then the Connection.
    pub fn close(self) -> Closing {
        let disconnect = self.window.connection().core_connection();
        self.window.close(Some(disconnect))
    }
}

impl Deref for Connection {
    type Target = Window;

    fn deref(&self) -> &Window {
        &self.window
    }
}

impl DerefMut for Connection {
    fn deref_mut(&mut self) -> &mut Window {
        &mut self.window
    }
}
