//! The Client: every window of the process, driven by the platform's event
//! loop.

use std::collections::HashMap;
use std::sync::Arc;

use neno_client_core::config::{Host, Reload};
use neno_platform::{App, Event, Platform, PlatformError, WindowId, WindowOptions};
use neno_render::Fonts;

use super::config::AppConfig;
use super::connection::{Closing, Connection, Next};
use super::core::{Connector, Core};
use super::look::Look;
use super::recent::RecentList;

/// The desktop app: one window (Connection) per Host, the client core's
/// runtime, the config file, and the windows still detaching after they
/// closed. Run it with [`neno_platform::run`]; the loop ends once the last
/// window has closed and detached.
pub struct Client {
    connector: Option<Connector>,
    /// The config file, reloaded when it is saved; `None`: the defaults.
    config: Option<AppConfig>,
    look: Look,
    /// The command palette's recent items, shared by every window; `None`
    /// until it starts: the Workspace state file's.
    recent: Option<RecentList>,
    fonts: fn() -> Fonts,
    at_start: Vec<Host>,
    core: Option<Core>,
    windows: HashMap<WindowId, Connection>,
    closing: Vec<Closing>,
}

impl Client {
    /// A Client that reaches Hosts with `connector` and opens a window on
    /// each of `hosts` when it starts.
    pub fn new(connector: Connector, hosts: Vec<Host>) -> Client {
        Client {
            connector: Some(connector),
            config: None,
            look: Look::default(),
            recent: None,
            fonts: Fonts::with_system_fonts,
            at_start: hosts,
            core: None,
            windows: HashMap::new(),
            closing: Vec::new(),
        }
    }

    /// Uses the config file's configuration, reloading it whenever it is
    /// saved, instead of the defaults.
    pub fn with_config(mut self, config: AppConfig) -> Client {
        self.config = Some(config);
        self
    }

    /// Draws windows with this Look (the config file's,
    /// [`Look::from_config`]) instead of the default one.
    pub fn with_look(mut self, look: Look) -> Client {
        self.look = look;
        self
    }

    /// Keeps the command palette's recent items in `recent` instead of the
    /// Workspace state file at its usual place.
    pub fn with_recent_list(mut self, recent: RecentList) -> Client {
        self.recent = Some(recent);
        self
    }

    /// Uses these fonts instead of the embedded font plus the system's
    /// (tests use only the embedded font, which draws the same everywhere).
    pub fn with_fonts(mut self, fonts: fn() -> Fonts) -> Client {
        self.fonts = fonts;
        self
    }

    /// Opens a window on `host`.
    pub fn open(
        &mut self,
        platform: &mut Platform<'_>,
        host: Host,
    ) -> Result<WindowId, PlatformError> {
        // A `Platform` exists only once the event loop runs, after
        // `started` made the core.
        let core = self.core.as_ref().expect("the Client has started");
        let options = WindowOptions {
            title: format!("{} — neno", host.name),
            // neno draws its own title bar, with the Tabs in it.
            decorations: false,
            ..WindowOptions::default()
        };
        let id = platform.open_window(&options)?;
        let window = platform.window(id).expect("just opened");
        let mut connection = Connection::open(core, host, (self.fonts)(), &self.look, window);
        if let Some(config) = &self.config {
            connection.configure(config, window);
        }
        connection.use_recent_list(
            self.recent
                .get_or_insert_with(RecentList::at_default_path)
                .clone(),
        );
        self.windows.insert(id, connection);
        Ok(id)
    }

    /// A window's Connection.
    pub fn connection(&self, window: WindowId) -> Option<&Connection> {
        self.windows.get(&window)
    }

    /// Every open window.
    pub fn windows(&self) -> impl Iterator<Item = (WindowId, &Connection)> {
        self.windows
            .iter()
            .map(|(id, connection)| (*id, connection))
    }

    fn close(&mut self, platform: &mut Platform<'_>, id: WindowId) {
        if let Some(connection) = self.windows.remove(&id) {
            platform.close_window(id);
            self.closing.push(connection.close());
        }
    }

    /// Reloads the config file if it was saved, and gives every window
    /// the result.
    fn reload_config(&mut self, platform: &mut Platform<'_>) {
        let Some(config) = &mut self.config else {
            return;
        };
        match config.reload_if_changed() {
            None | Some(Reload::Unchanged) => return,
            Some(Reload::Applied) => {
                // Windows opened from now on start with it.
                self.look = Look::from_config(config.config());
                for warning in config.live().warnings() {
                    eprintln!("neno: {}, {warning}", config.live().path().display());
                }
            }
            Some(Reload::Rejected) => {
                if let Some(problem) = config.problem() {
                    eprintln!("neno: the config file isn't applied: {problem}");
                }
            }
        }
        for (id, connection) in &mut self.windows {
            if let Some(window) = platform.window(*id) {
                connection.configure(config, window);
            }
        }
    }

    /// Ends the event loop once no window is open or detaching.
    fn exit_when_done(&mut self, platform: &mut Platform<'_>) {
        self.closing.retain(|closing| !closing.is_done());
        if self.windows.is_empty() && self.closing.is_empty() {
            platform.exit();
        }
    }
}

impl App for Client {
    fn started(&mut self, platform: &mut Platform<'_>) {
        let waker = platform.waker();
        let connector = self.connector.take().expect("started once");
        match Core::new(connector, Arc::new(move || waker.wake())) {
            Ok(core) => self.core = Some(core),
            Err(error) => {
                eprintln!("neno: cannot start the client core: {error}");
                platform.exit();
                return;
            }
        }
        if let Some(config) = &mut self.config {
            let waker = platform.waker();
            if let Err(error) = config.watch(Arc::new(move || waker.wake())) {
                eprintln!(
                    "neno: cannot watch {} for changes: {error}",
                    config.live().path().display()
                );
            }
        }
        for host in std::mem::take(&mut self.at_start) {
            if let Err(error) = self.open(platform, host) {
                eprintln!("neno: {error}");
            }
        }
        self.exit_when_done(platform);
    }

    fn event(&mut self, platform: &mut Platform<'_>, id: WindowId, event: Event) {
        let (Some(connection), Some(window)) = (self.windows.get_mut(&id), platform.window(id))
        else {
            return;
        };
        if connection.event(event, window) == Next::Close {
            self.close(platform, id);
            self.exit_when_done(platform);
        }
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        self.reload_config(platform);
        let ids: Vec<WindowId> = self.windows.keys().copied().collect();
        for id in ids {
            let (Some(connection), Some(window)) = (self.windows.get_mut(&id), platform.window(id))
            else {
                continue;
            };
            if connection.woken(window) == Next::Close {
                self.close(platform, id);
            }
        }
        self.exit_when_done(platform);
    }
}
