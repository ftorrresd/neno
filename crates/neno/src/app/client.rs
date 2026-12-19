//! The Client: every window of the process, driven by the platform's event
//! loop.
//!
//! One process holds every window (the `neno` command line reaches it
//! through [`crate::instance`]). The Client owns the [`Window`]s and,
//! apart from them, one `HostConnection` per Host a Window shows Tabs of
//! (`connections`, by the Host's name; ADR 0020): a Connection opens with
//! the first Tab of its Host in any Window (or a Window opening on it),
//! its states go to every Window that shows the Host, and the login's
//! questions to the Window whose action started it while it shows the
//! Host, else to the one focused last (`asking_window`). It is closed
//! once no Window shows the Host, after the Sessions of its Tabs have
//! detached (`release_connections`). A Window's host picker
//! (Ctrl+Shift+H) adds a Tab of the chosen Host to that Window
//! ([`WindowRequest::OpenTabOn`]). `neno --connect HOST` brings forward a
//! Window that shows HOST (the one focused last), else opens one on it;
//! `neno --new-window` and `neno` alone show the host picker in a window
//! of its own ([`PickerWindow`]), at most one, which a Host chosen there
//! takes over.
//!
//! The Workspace (the Windows and the Sessions their Tabs show) is
//! saved in its state file whenever it changes, and restored when the
//! Client starts; with nothing to restore, the Client starts on a window
//! of the Local Host (this computer, ADR 0019) with a new Session, or on
//! the host picker when asked to (`neno --new-window`). The Local Host is
//! `local` everywhere a Host is named, and windows show it as this
//! computer's name marked "(local)" ([`Host::display_name`]).
//!
//! Closing a window takes it out of the Workspace, except the last one:
//! closing that quits neno, and it comes back next time
//! (unless its last Tab was closed). "Quit neno" (`app.quit`) keeps every
//! window. So does neno ending any other way (a signal, the display
//! going away): the Workspace on disk is the one saved after the last
//! change, which only closing a window by hand takes a window out of.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use neno_client_core::config::{Config, Host, LOCAL_HOST, Reload};
use neno_client_core::recipes::RecipePlan;
use neno_client_core::ssh::SshConfig;
use neno_client_core::workspace::{SavedConnection, Workspace, WorkspaceError};
use neno_platform::{App, Event, Platform, WindowId, WindowOptions};
use neno_render::Fonts;

use super::approvals::RecipeApprovals;
use super::commands::Commands;
use super::config::AppConfig;
use super::core::{ConnectionEvent, Connector, Core, Wake};
use super::host_connection::{Closing, HostConnection, HostName};
use super::host_picker::{HostChoices, PickerNext, PickerWindow};
use super::look::Look;
use super::notify::{DesktopNotifications, Notifier};
use super::recent::RecentList;
use super::surface::Surface;
use super::window::{Next, PaletteHost, RecipeAnswer, Window, WindowRequest};
use crate::instance::{Listener, Opening};

/// The desktop the app's windows live on: the platform's event loop in the
/// app, a stand-in in tests (no display needed).
pub trait Desktop {
    /// Opens a window.
    fn open_window(&mut self, options: &WindowOptions) -> Result<WindowId, String>;
    /// An open window.
    fn window(&mut self, id: WindowId) -> Option<&mut dyn Surface>;
    /// Closes a window.
    fn close_window(&mut self, id: WindowId);
    /// Ends the event loop.
    fn exit(&mut self);
}

impl Desktop for Platform<'_> {
    fn open_window(&mut self, options: &WindowOptions) -> Result<WindowId, String> {
        Platform::open_window(self, options).map_err(|error| error.to_string())
    }

    fn window(&mut self, id: WindowId) -> Option<&mut dyn Surface> {
        Platform::window(self, id).map(|window| window as &mut dyn Surface)
    }

    fn close_window(&mut self, id: WindowId) {
        Platform::close_window(self, id);
    }

    fn exit(&mut self) {
        Platform::exit(self);
    }
}

/// One of the app's windows.
enum AppWindow {
    /// A Window, showing a Host's Tabs.
    Window(Box<Window>),
    /// The host picker.
    Picker(Box<PickerWindow>),
}

/// A Host's Connection, open while a Window shows the Host.
struct OpenHost {
    connection: Rc<HostConnection>,
    /// The Window whose action opened it: the login asks there.
    asker: WindowId,
}

/// The desktop app: the Windows, a Connection per Host they show, the
/// host picker, the client core's runtime, the config file, and the
/// windows still detaching after they closed. Run it with
/// [`neno_platform::run`]; the loop ends once the last window has closed
/// and detached.
pub struct Client {
    connector: Option<Connector>,
    /// The config file, reloaded when it is saved; `None`: the defaults.
    config: Option<AppConfig>,
    /// The user's ssh_config, whose aliases the host picker lists.
    ssh_config: Option<SshConfig>,
    look: Look,
    /// The command palette's recent items, shared by every window; `None`
    /// until it starts: the Workspace state file's.
    recent: Option<RecentList>,
    /// The approvals of Recipes' commands, shared by every window; `None`
    /// until it starts: the Workspace state file's.
    approvals: Option<RecipeApprovals>,
    /// How many Recipes were opened: each opening's number.
    recipe_openings: u64,
    fonts: fn() -> Fonts,
    at_start: Vec<Host>,
    /// The Recipe the command line asked for (`neno --recipe`).
    recipe_at_start: Option<String>,
    /// Whether to show the host picker when nothing else opens at start
    /// (`neno --new-window`), rather than the Local Host.
    picker_at_start: bool,
    core: Option<Core>,
    windows: HashMap<WindowId, AppWindow>,
    /// The Connection of each Host a Window shows.
    connections: HashMap<HostName, OpenHost>,
    /// The Windows by when they were last focused, the latest last.
    focus_order: Vec<WindowId>,
    /// The host picker's window.
    picker: Option<WindowId>,
    closing: Vec<Closing>,
    /// This process is the instance other `neno` processes reach.
    instance: Option<Listener>,
    /// What other `neno` processes asked for.
    requests: Arc<Mutex<Vec<Opening>>>,
    /// The Workspace state file; `None`: the Workspace isn't kept.
    workspace: Option<PathBuf>,
    /// The Host windows, in the order they opened.
    opened: Vec<WindowId>,
    /// The last Host window closed while no other was open: it stays in
    /// the Workspace until another Host window opens.
    kept: Option<SavedConnection>,
    /// The Workspace's Connections as last saved.
    saved: Vec<SavedConnection>,
    notifier: Arc<dyn Notifier>,
}

impl Client {
    /// A Client that reaches Hosts with `connector` and, when it starts,
    /// restores the Workspace ([`Client::with_workspace`]) and opens (or
    /// brings forward) a window on each of `hosts`; with no window open
    /// then, it opens a window on the Local Host with a new Session.
    pub fn new(connector: Connector, hosts: Vec<Host>) -> Client {
        Client {
            connector: Some(connector),
            config: None,
            ssh_config: None,
            look: Look::default(),
            recent: None,
            approvals: None,
            recipe_openings: 0,
            fonts: Fonts::with_system_fonts,
            at_start: hosts,
            recipe_at_start: None,
            picker_at_start: false,
            core: None,
            windows: HashMap::new(),
            connections: HashMap::new(),
            focus_order: Vec::new(),
            picker: None,
            closing: Vec::new(),
            instance: None,
            requests: Arc::new(Mutex::new(Vec::new())),
            workspace: None,
            opened: Vec::new(),
            kept: None,
            saved: Vec::new(),
            notifier: Arc::new(DesktopNotifications::new()),
        }
    }

    /// Opens the Recipe `name` when it starts (`neno --recipe NAME`),
    /// instead of the host picker. No Recipe opens unless asked for.
    pub fn with_recipe(mut self, name: impl Into<String>) -> Client {
        self.recipe_at_start = Some(name.into());
        self
    }

    /// Shows the host picker when it starts with no window to open
    /// (`neno --new-window`), instead of a window on the Local Host.
    pub fn with_host_picker(mut self) -> Client {
        self.picker_at_start = true;
        self
    }

    /// Keeps the Workspace in the state file at `path`
    /// ([`Workspace::default_path`] in the app): restores it when the
    /// Client starts, and saves it whenever it changes. The palette's
    /// recent items are kept there too, unless
    /// [`Client::with_recent_list`] says otherwise.
    pub fn with_workspace(mut self, path: PathBuf) -> Client {
        self.workspace = Some(path);
        self
    }

    /// Sends Alerts' desktop notifications to `notifier` instead of the
    /// desktop's notification service.
    pub fn with_notifier(mut self, notifier: Arc<dyn Notifier>) -> Client {
        self.notifier = notifier;
        self
    }

    /// Uses the config file's configuration, reloading it whenever it is
    /// saved, instead of the defaults. The host picker lists its Hosts and
    /// adds new ones to it.
    pub fn with_config(mut self, config: AppConfig) -> Client {
        self.config = Some(config);
        self
    }

    /// Lists `ssh_config`'s aliases in the host picker.
    pub fn with_ssh_config(mut self, ssh_config: SshConfig) -> Client {
        self.ssh_config = Some(ssh_config);
        self
    }

    /// Takes the requests of other `neno` processes from `listener` (see
    /// [`crate::instance`]), until the last window closes.
    pub fn with_instance(mut self, listener: Listener) -> Client {
        self.instance = Some(listener);
        self
    }

    /// Draws windows with this Look (the config file's,
    /// [`Look::from_config`]) instead of the default one. With a config
    /// file ([`Client::with_config`]), a Host's window takes the file's
    /// Look for that Host ([`Look::for_host`]).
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

    /// Keeps the approvals of Recipes' commands in `approvals` instead of
    /// the Workspace state file at its usual place.
    pub fn with_recipe_approvals(mut self, approvals: RecipeApprovals) -> Client {
        self.approvals = Some(approvals);
        self
    }

    /// Uses these fonts instead of the embedded font plus the system's
    /// (tests use only the embedded font, which draws the same everywhere).
    pub fn with_fonts(mut self, fonts: fn() -> Fonts) -> Client {
        self.fonts = fonts;
        self
    }

    /// Starts the client core, watches the config file and opens the first
    /// windows. `wake` wakes the event loop, which then calls
    /// [`Client::wake_up`].
    pub fn start(&mut self, desktop: &mut dyn Desktop, wake: Wake) {
        let connector = self.connector.take().expect("started once");
        match Core::new(connector, wake.clone()) {
            Ok(core) => self.core = Some(core.with_notifier(self.notifier.clone())),
            Err(error) => {
                eprintln!("neno: cannot start the client core: {error}");
                desktop.exit();
                return;
            }
        }
        if let Some(config) = &mut self.config
            && let Err(error) = config.watch(wake.clone())
        {
            eprintln!(
                "neno: cannot watch {} for changes: {error}",
                config.live().path().display()
            );
        }
        if let Some(instance) = &self.instance {
            let requests = self.requests.clone();
            let wake = wake.clone();
            let served = instance.serve(move |opening| {
                requests
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(opening);
                wake();
            });
            if let Err(error) = served {
                eprintln!("neno: other neno commands can't reach this one: {error}");
            }
        }
        if self.recent.is_none()
            && let Some(path) = &self.workspace
        {
            self.recent = Some(RecentList::load(path.clone()));
        }
        self.restore_workspace(desktop);
        let hosts = std::mem::take(&mut self.at_start);
        let recipe = self.recipe_at_start.take();
        if let Some(name) = &recipe
            && let Err(error) = self.open_recipe(desktop, name, None)
        {
            eprintln!("neno: {error}");
        }
        if hosts.is_empty() && self.opened.is_empty() {
            if self.picker_at_start {
                self.choose_host(desktop, None);
            } else {
                let local = self.host_named(LOCAL_HOST);
                self.open_host(desktop, local, None);
            }
        }
        for host in hosts {
            self.open_host(desktop, host, None);
        }
        self.save_workspace();
        self.exit_when_done(desktop);
    }

    /// Opens the Host windows of the saved Workspace, each with its Tabs.
    fn restore_workspace(&mut self, desktop: &mut dyn Desktop) {
        let Some(path) = &self.workspace else {
            return;
        };
        let workspace = match Workspace::load(path) {
            Ok(workspace) => workspace,
            Err(error @ (WorkspaceError::Newer { .. } | WorkspaceError::Read { .. })) => {
                // Left as it is, for the neno that can read it.
                eprintln!("neno: the Workspace isn't restored or kept: {error}");
                self.workspace = None;
                return;
            }
            Err(error) => {
                eprintln!("neno: the Workspace isn't restored: {error}");
                return;
            }
        };
        self.saved = workspace.connections.clone();
        for saved in &workspace.connections {
            if saved.host.is_empty() || self.window_showing(&HostName::new(&*saved.host)).is_some()
            {
                continue;
            }
            let host = self.host_named(&saved.host);
            self.open_window(desktop, host, Some(saved), None);
        }
    }

    /// What the Workspace is now: every Host window, in the order they
    /// opened, else the last one closed.
    fn workspace_now(&self) -> Vec<SavedConnection> {
        let open: Vec<SavedConnection> = self
            .opened
            .iter()
            .filter_map(|id| match self.windows.get(id) {
                Some(AppWindow::Window(window)) => Some(window.saved()),
                _ => None,
            })
            .collect();
        if open.is_empty() {
            self.kept.iter().cloned().collect()
        } else {
            open
        }
    }

    /// Saves the Workspace if it changed, keeping what else the state
    /// file holds (the palette's recent items).
    fn save_workspace(&mut self) {
        let Some(path) = &self.workspace else {
            return;
        };
        let now = self.workspace_now();
        if now == self.saved {
            return;
        }
        let saved = match Workspace::load(path) {
            Ok(mut workspace) => {
                workspace.connections = now.clone();
                workspace.save(path)
            }
            // A damaged file is replaced.
            Err(WorkspaceError::Invalid { .. }) => Workspace {
                connections: now.clone(),
                ..Workspace::default()
            }
            .save(path),
            Err(error) => Err(error),
        };
        if let Err(error) = saved {
            eprintln!("neno: the Workspace isn't kept: {error}");
        }
        // Tried once per change.
        self.saved = now;
    }

    /// Opens or focuses what another `neno` process (or the command line)
    /// asked for: a Host's window, or the host picker. Returns the window.
    pub fn request(&mut self, desktop: &mut dyn Desktop, opening: Opening) -> Option<WindowId> {
        let token = opening.activation_token;
        if let Some(name) = opening.recipe {
            return match self.open_recipe(desktop, &name, token) {
                Ok(id) => Some(id),
                Err(error) => {
                    eprintln!("neno: {error}");
                    None
                }
            };
        }
        match opening.host {
            Some(name) => {
                let host = self.host_named(&name);
                self.open_host(desktop, host, token)
            }
            None => self.choose_host(desktop, token),
        }
    }

    /// Brings forward a Window that shows `host`, else opens one on it: a
    /// Host never gets a second login.
    pub fn open_host(
        &mut self,
        desktop: &mut dyn Desktop,
        host: Host,
        activation_token: Option<String>,
    ) -> Option<WindowId> {
        if let Some(id) = self.window_showing(&HostName::new(&*host.name)) {
            if let Some(window) = desktop.window(id) {
                window.focus();
            }
            return Some(id);
        }
        self.open_window(desktop, host, None, activation_token)
    }

    /// Opens a new window on `host`, restoring `saved`'s Tabs if given.
    fn open_window(
        &mut self,
        desktop: &mut dyn Desktop,
        host: Host,
        saved: Option<&SavedConnection>,
        activation_token: Option<String>,
    ) -> Option<WindowId> {
        let options = WindowOptions {
            title: format!("{} — neno", host.display_name()),
            // neno draws its own title bar, with the Tabs in it.
            decorations: false,
            activation_token,
            ..WindowOptions::default()
        };
        let id = match desktop.open_window(&options) {
            Ok(id) => id,
            Err(error) => {
                eprintln!("neno: {error}");
                return None;
            }
        };
        self.show_host(desktop, id, host, saved);
        Some(id)
    }

    /// Opens the Recipe called `name` (ADR 0017): opens or focuses the
    /// window of each Host it uses, and hands each window its part, which
    /// opens its Tabs once that Host is connected. The window of the Tab
    /// to focus comes forward last (with `activation_token`); it is
    /// returned. An unknown name is an error that lists the Recipes.
    pub fn open_recipe(
        &mut self,
        desktop: &mut dyn Desktop,
        name: &str,
        activation_token: Option<String>,
    ) -> Result<WindowId, String> {
        let config = self.config.as_ref().map(|config| &**config.config());
        let Some(recipe) = config.and_then(|config| config.recipe(name)) else {
            return Err(no_such_recipe(name, config));
        };
        let plan = RecipePlan::new(recipe);
        let recipe = Arc::new(recipe.clone());
        self.recipe_openings += 1;
        let opening = self.recipe_openings;
        // The focused Tab's Host last, so that its window ends up in front.
        let mut parts: Vec<_> = plan.hosts.iter().collect();
        parts.sort_by_key(|part| part.host == plan.focus.host);
        let mut focused = None;
        for part in parts {
            let focus = (part.host == plan.focus.host).then_some(plan.focus.tab.as_str());
            let token = focus.and(activation_token.clone());
            let host = self.host_named(&part.host);
            let Some(id) = self.open_host(desktop, host.clone(), token) else {
                continue;
            };
            let connection = self.connection_to(host, id);
            if let Some(AppWindow::Window(window)) = self.windows.get_mut(&id) {
                window.open_recipe(opening, &recipe, part, focus, connection);
            }
            if focus.is_some() {
                focused = Some(id);
            }
        }
        focused.ok_or_else(|| format!("no window could open for Recipe {name}"))
    }

    /// Shows the host picker: brings its window forward, or opens one.
    pub fn choose_host(
        &mut self,
        desktop: &mut dyn Desktop,
        activation_token: Option<String>,
    ) -> Option<WindowId> {
        if let Some(id) = self.picker {
            let choices = self.host_choices();
            if let (Some(AppWindow::Picker(picker)), Some(window)) =
                (self.windows.get_mut(&id), desktop.window(id))
            {
                picker.set_choices(choices, window);
                window.focus();
            }
            return Some(id);
        }
        let options = WindowOptions {
            title: "Open a host — neno".to_owned(),
            decorations: false,
            activation_token,
            ..WindowOptions::default()
        };
        let id = match desktop.open_window(&options) {
            Ok(id) => id,
            Err(error) => {
                eprintln!("neno: {error}");
                return None;
            }
        };
        let window = desktop.window(id).expect("just opened");
        let picker = PickerWindow::open(self.host_choices(), &self.look, self.commands(), window);
        self.windows.insert(id, AppWindow::Picker(Box::new(picker)));
        self.picker = Some(id);
        Some(id)
    }

    /// A Window (not the host picker's).
    pub fn window(&self, window: WindowId) -> Option<&Window> {
        match self.windows.get(&window) {
            Some(AppWindow::Window(window)) => Some(window),
            _ => None,
        }
    }

    /// A Window (not the host picker's), to drive it (tests).
    pub fn window_mut(&mut self, window: WindowId) -> Option<&mut Window> {
        match self.windows.get_mut(&window) {
            Some(AppWindow::Window(window)) => Some(window),
            _ => None,
        }
    }

    /// Every Host's window.
    pub fn windows(&self) -> impl Iterator<Item = (WindowId, &Window)> {
        self.windows
            .iter()
            .filter_map(|(id, app_window)| match app_window {
                AppWindow::Window(window) => Some((*id, &**window)),
                AppWindow::Picker(_) => None,
            })
    }

    /// The configuration in use: the config file's as last read, if the
    /// Client has one.
    pub fn config(&self) -> Option<&Arc<Config>> {
        self.config.as_ref().map(AppConfig::config)
    }

    /// A Window that shows the Host named `name`: the one focused last.
    pub fn host_window(&self, name: &str) -> Option<WindowId> {
        self.window_showing(&HostName::new(name))
    }

    /// Whether the Host named `name` has a Connection open: some Window
    /// shows it.
    pub fn is_connected_to(&self, name: &str) -> bool {
        self.connections.contains_key(&HostName::new(name))
    }

    /// The host picker's window, while it is open.
    pub fn picker_window(&self) -> Option<(WindowId, &PickerWindow)> {
        let id = self.picker?;
        match self.windows.get(&id) {
            Some(AppWindow::Picker(picker)) => Some((id, picker)),
            _ => None,
        }
    }

    /// How many windows are open (Hosts' and the host picker).
    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    /// Handles an event of one of the windows.
    pub fn window_event(&mut self, desktop: &mut dyn Desktop, id: WindowId, event: Event) {
        let Some(surface) = desktop.window(id) else {
            return;
        };
        if event == Event::Focused(true) {
            self.focus_order.retain(|window| *window != id);
            self.focus_order.push(id);
        }
        match self.windows.get_mut(&id) {
            Some(AppWindow::Window(window)) => {
                let next = window.event(event, surface);
                let requests = window.take_requests();
                if next == Next::Close {
                    self.close(desktop, id);
                }
                self.window_requests(desktop, id, requests);
                self.release_connections(desktop);
            }
            Some(AppWindow::Picker(picker)) => {
                let next = picker.event(event, surface);
                self.picker_next(desktop, id, next);
            }
            None => {}
        }
        self.save_workspace();
        self.exit_when_done(desktop);
    }

    /// The event loop woke: the config file may have changed, other
    /// `neno` processes may have asked for windows, and the client core
    /// may have sent the windows something.
    pub fn wake_up(&mut self, desktop: &mut dyn Desktop) {
        self.reload_config(desktop);
        let openings = std::mem::take(
            &mut *self
                .requests
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        for opening in openings {
            self.request(desktop, opening);
        }
        self.connection_events(desktop);
        let ids: Vec<WindowId> = self.windows.keys().copied().collect();
        for id in ids {
            let (Some(AppWindow::Window(window)), Some(surface)) =
                (self.windows.get_mut(&id), desktop.window(id))
            else {
                continue;
            };
            let next = window.woken(surface);
            let requests = window.take_requests();
            if next == Next::Close {
                self.close(desktop, id);
            }
            self.window_requests(desktop, id, requests);
        }
        self.release_connections(desktop);
        self.save_workspace();
        self.exit_when_done(desktop);
    }

    /// Hands what each Host's Connection said to the Windows that show
    /// the Host: its state to each of them, the login's questions to the
    /// one that asks ([`Client::asking_window`]).
    fn connection_events(&mut self, desktop: &mut dyn Desktop) {
        let connections: Vec<Rc<HostConnection>> = (self.connections.values())
            .map(|open| open.connection.clone())
            .collect();
        for connection in connections {
            let events = connection.take_events();
            if events.is_empty() {
                continue;
            }
            let showing = self.windows_showing(connection.name());
            let asking = self.asking_window(connection.name());
            let mut states = Vec::new();
            let mut prompts = Vec::new();
            for event in events {
                match event {
                    ConnectionEvent::State(state) => states.push(state),
                    prompt @ ConnectionEvent::Prompt(_) => prompts.push(prompt),
                }
            }
            let mut prompts = Some(prompts);
            for id in showing.iter().copied().chain(asking) {
                let (Some(AppWindow::Window(window)), Some(surface)) =
                    (self.windows.get_mut(&id), desktop.window(id))
                else {
                    continue;
                };
                let mut mine: Vec<ConnectionEvent> = if showing.contains(&id) {
                    states.iter().cloned().map(ConnectionEvent::State).collect()
                } else {
                    Vec::new()
                };
                if Some(id) == asking {
                    mine.extend(prompts.take().unwrap_or_default());
                }
                if !mine.is_empty() {
                    window.connection_events(&connection, mine, surface);
                }
            }
        }
    }

    /// The Window the login to the Host called `name` asks in: the one
    /// whose action started its Connection while it shows the Host, else
    /// the one focused last among those that show it, else the one
    /// focused last.
    fn asking_window(&self, name: &HostName) -> Option<WindowId> {
        let showing = self.windows_showing(name);
        let asker = self.connections.get(name).map(|open| open.asker);
        asker
            .filter(|id| showing.contains(id))
            .or_else(|| self.last_focused(|id| showing.contains(id)))
            .or_else(|| self.last_focused(|_| true))
            .or_else(|| showing.first().copied())
    }

    /// The Window focused last of those `which` accepts.
    fn last_focused(&self, which: impl Fn(&WindowId) -> bool) -> Option<WindowId> {
        (self.focus_order.iter().rev())
            .copied()
            .find(|id| matches!(self.windows.get(id), Some(AppWindow::Window(_))) && which(id))
    }

    /// The Windows that show the Host called `name`, in the order they
    /// opened.
    fn windows_showing(&self, name: &HostName) -> Vec<WindowId> {
        (self.opened.iter())
            .filter(|id| match self.windows.get(id) {
                Some(AppWindow::Window(window)) => window.shows(name),
                _ => false,
            })
            .copied()
            .collect()
    }

    /// A Window that shows the Host called `name`: the one focused last,
    /// else the first opened.
    fn window_showing(&self, name: &HostName) -> Option<WindowId> {
        let showing = self.windows_showing(name);
        self.last_focused(|id| showing.contains(id))
            .or_else(|| showing.first().copied())
    }

    /// The Connection to `host`: the one open, else a new one, whose login
    /// asks in Window `asker`.
    fn connection_to(&mut self, host: Host, asker: WindowId) -> Rc<HostConnection> {
        // The core exists once the Client has started.
        let core = self.core.as_ref().expect("the Client has started");
        let name = HostName::new(&*host.name);
        if let Some(open) = self.connections.get(&name) {
            return open.connection.clone();
        }
        let connection = HostConnection::open(&core.handle(), host);
        let open = OpenHost {
            connection: connection.clone(),
            asker,
        };
        self.connections.insert(name, open);
        connection
    }

    /// Closes the Connections that no Window shows any more, once their
    /// Sessions have detached.
    fn release_connections(&mut self, desktop: &mut dyn Desktop) {
        let unused: Vec<HostName> = (self.connections.keys())
            .filter(|name| self.windows_showing(name).is_empty())
            .cloned()
            .collect();
        if unused.is_empty() {
            return;
        }
        let core = self.core.as_ref().expect("the Client has started").handle();
        for name in unused {
            if let Some(open) = self.connections.remove(&name) {
                self.closing.push(open.connection.close(&core));
            }
        }
        self.picker_choices_changed(desktop);
    }

    /// Puts a Window on `host` in window `id` (a new one, or the host
    /// picker's).
    fn show_host(
        &mut self,
        desktop: &mut dyn Desktop,
        id: WindowId,
        host: Host,
        saved: Option<&SavedConnection>,
    ) {
        if desktop.window(id).is_none() {
            return;
        }
        let name = host.name.clone();
        let connection = self.connection_to(host, id);
        let core = self.core.as_ref().expect("the Client has started");
        let surface = desktop.window(id).expect("checked above");
        // Drawn in the Host's own Theme from its first frame.
        let look = match &self.config {
            Some(config) => Look::for_host(config.config(), config.themes(), &name),
            None => self.look.clone(),
        };
        let mut window = match saved {
            Some(saved) => Window::restore(core, connection, saved, (self.fonts)(), &look, surface),
            None => Window::open(core, connection, (self.fonts)(), &look, surface),
        };
        if let Some(config) = &self.config {
            window.configure(config, surface);
        }
        window.use_recent_list(
            self.recent
                .get_or_insert_with(RecentList::at_default_path)
                .clone(),
        );
        window.use_recipe_approvals(
            self.approvals
                .get_or_insert_with(RecipeApprovals::at_default_path)
                .clone(),
        );
        self.windows.insert(id, AppWindow::Window(Box::new(window)));
        self.opened.push(id);
        self.kept = None;
        self.picker_choices_changed(desktop);
    }

    fn picker_next(&mut self, desktop: &mut dyn Desktop, id: WindowId, next: PickerNext) {
        match next {
            PickerNext::Open => {}
            PickerNext::Close => self.close(desktop, id),
            PickerNext::Quit => self.quit(desktop),
            PickerNext::Connect(host) => {
                if self.window_showing(&HostName::new(&*host.name)).is_some() {
                    // Its window comes forward; the picker goes.
                    self.close(desktop, id);
                    self.open_host(desktop, host, None);
                } else {
                    // The picker's window becomes the Host's.
                    self.windows.remove(&id);
                    self.picker = None;
                    if let Some(config) = &mut self.config {
                        // The form may have just added it: read it now.
                        config.mark_changed();
                    }
                    self.show_host(desktop, id, host, None);
                    if let Some(window) = desktop.window(id) {
                        window.request_redraw();
                    }
                }
            }
        }
    }

    fn window_requests(
        &mut self,
        desktop: &mut dyn Desktop,
        id: WindowId,
        requests: Vec<WindowRequest>,
    ) {
        for request in requests {
            match request {
                WindowRequest::OpenTabOn(host) => self.open_tab_on(desktop, id, host),
                WindowRequest::Quit => self.quit(desktop),
                WindowRequest::ConfigSaved => {
                    // Every window takes the change now, not when the
                    // watcher notices.
                    if let Some(config) = &self.config {
                        config.mark_changed();
                    }
                    self.reload_config(desktop);
                }
                WindowRequest::OpenHost(host) => {
                    self.open_host(desktop, host, None);
                }
                WindowRequest::OpenRecipe(name) => {
                    if let Err(error) = self.open_recipe(desktop, &name, None) {
                        eprintln!("neno: {error}");
                    }
                }
                WindowRequest::RecipeAnswered { opening, answer } => {
                    self.recipe_answered(desktop, opening, answer);
                }
            }
        }
    }

    /// Opens a Tab on a new Session of `host` in Window `id` (its host
    /// picker chose it), opening the Host's Connection if it isn't open.
    fn open_tab_on(&mut self, desktop: &mut dyn Desktop, id: WindowId, host: Host) {
        if let Some(config) = &mut self.config {
            // The picker's form may have just added it: read it now.
            config.mark_changed();
        }
        self.reload_config(desktop);
        // The config file's entry for it, if it has one now.
        let host = match self
            .config
            .as_ref()
            .and_then(|c| c.config().host(&host.name))
        {
            Some(configured) => configured.clone(),
            None => host,
        };
        if !matches!(self.windows.get(&id), Some(AppWindow::Window(_))) {
            return;
        }
        let connection = self.connection_to(host, id);
        if let (Some(AppWindow::Window(window)), Some(surface)) =
            (self.windows.get_mut(&id), desktop.window(id))
        {
            window.open_tab_on(connection, surface);
        }
        self.picker_choices_changed(desktop);
    }

    /// Hands the user's answer to the approval of the Recipe opened
    /// `opening`th to every window: their parts of it go on by it, and a
    /// window it leaves with nothing to show closes.
    fn recipe_answered(&mut self, desktop: &mut dyn Desktop, opening: u64, answer: RecipeAnswer) {
        let mut empty = Vec::new();
        for (&id, app_window) in &mut self.windows {
            let (AppWindow::Window(window), Some(surface)) = (app_window, desktop.window(id))
            else {
                continue;
            };
            if window.recipe_answered(opening, answer, surface) {
                empty.push(id);
            }
        }
        for id in empty {
            self.close(desktop, id);
        }
    }

    /// The Host called `name`: the config file's, else an ssh_config alias
    /// or an address.
    fn host_named(&self, name: &str) -> Host {
        self.config
            .as_ref()
            .and_then(|config| config.config().host(name).cloned())
            .unwrap_or_else(|| Host::alias(name))
    }

    /// What the host picker offers now.
    fn host_choices(&self) -> HostChoices {
        let (aliases, alias_problem) = match self.ssh_config.as_ref().map(SshConfig::aliases) {
            Some(Ok(aliases)) => (aliases, None),
            Some(Err(error)) => (Vec::new(), Some(error.to_string())),
            None => (Vec::new(), None),
        };
        HostChoices {
            local: true,
            configured: self
                .config
                .as_ref()
                .map(|config| config.config().hosts.clone())
                .unwrap_or_default(),
            aliases,
            alias_problem,
            open: (self.connections.keys())
                .map(ToString::to_string)
                .collect::<BTreeSet<_>>(),
            config_path: self
                .config
                .as_ref()
                .map(|config| config.live().path().to_owned()),
            local_user: self.ssh_config.as_ref().map(|ssh| ssh.local.user.clone()),
        }
    }

    /// The Hosts the command palettes offer: the config file's, in file
    /// order, then the ssh_config aliases it doesn't name, then any other
    /// Host a Window shows (each window leaves out its current Tab's).
    fn palette_hosts(&self) -> Vec<PaletteHost> {
        let choices = self.host_choices();
        let mut others: Vec<Host> = (self.connections.values())
            .map(|open| open.connection.host().clone())
            .collect();
        others.sort_by(|a, b| a.name.cmp(&b.name));
        let mut hosts: Vec<PaletteHost> = Vec::new();
        let all = (choices.configured.into_iter())
            .chain(choices.aliases.into_iter().map(Host::alias))
            .chain(others);
        for host in all {
            // The first of a name wins: the config file's over an alias.
            if !hosts.iter().any(|known| known.host.name == host.name) {
                let open = choices.open.contains(&host.name);
                hosts.push(PaletteHost::new(host, open));
            }
        }
        hosts
    }

    /// The commands and the keys that run them.
    fn commands(&self) -> Commands {
        self.config
            .as_ref()
            .map(|config| config.commands().clone())
            .unwrap_or_default()
    }

    /// The host picker's list and the Hosts the windows' command palettes
    /// offer follow the Hosts' windows and the config file.
    fn picker_choices_changed(&mut self, desktop: &mut dyn Desktop) {
        let hosts = self.palette_hosts();
        let choices = self.host_choices();
        for app_window in self.windows.values_mut() {
            if let AppWindow::Window(window) = app_window {
                window.set_hosts(hosts.clone());
                window.set_host_choices(choices.clone());
            }
        }
        let Some(id) = self.picker else {
            return;
        };
        let commands = self.commands();
        if let (Some(AppWindow::Picker(picker)), Some(window)) =
            (self.windows.get_mut(&id), desktop.window(id))
        {
            picker.set_commands(commands);
            picker.set_choices(choices, window);
        }
    }

    /// Quits neno: every Host window stays in the Workspace, and every
    /// window closes (its Sessions detach and keep running).
    fn quit(&mut self, desktop: &mut dyn Desktop) {
        self.save_workspace();
        // What the windows closing now do isn't the user's doing.
        self.workspace = None;
        let ids: Vec<WindowId> = self.windows.keys().copied().collect();
        for id in ids {
            self.close(desktop, id);
        }
    }

    fn close(&mut self, desktop: &mut dyn Desktop, id: WindowId) {
        let Some(window) = self.windows.remove(&id) else {
            return;
        };
        desktop.close_window(id);
        match window {
            AppWindow::Window(window) => {
                self.opened.retain(|window| *window != id);
                if self.opened.is_empty() {
                    // Closing the last window quits neno: it comes back
                    // next time, unless its last Tab was closed.
                    let saved = window.saved();
                    self.kept = (!saved.tabs.is_empty()).then_some(saved);
                }
                self.focus_order.retain(|window| *window != id);
                // Its Hosts' Connections go with the last Window that
                // shows them, once their Sessions have detached.
                window.close();
                self.release_connections(desktop);
                self.picker_choices_changed(desktop);
            }
            AppWindow::Picker(_) => self.picker = None,
        }
        if self.windows.is_empty() {
            // From now on, `neno` starts a process of its own.
            self.instance = None;
        }
    }

    /// Reloads the config file if it was saved, and gives every window
    /// the result.
    fn reload_config(&mut self, desktop: &mut dyn Desktop) {
        let Some(config) = &mut self.config else {
            return;
        };
        match config.reload_if_changed() {
            None | Some(Reload::Unchanged) => return,
            Some(Reload::Applied) => {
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
        // Windows opened from now on start with it; Theme files may have
        // changed while the config file can't be used.
        self.look = Look::from_config(config.config(), config.themes());
        if let Some(problem) = config.theme_problem() {
            eprintln!("neno: the Theme file isn't applied: {problem}");
        }
        for (id, window) in &mut self.windows {
            if let (AppWindow::Window(host_window), Some(surface)) = (window, desktop.window(*id)) {
                host_window.configure(config, surface);
            }
        }
        self.picker_choices_changed(desktop);
    }

    /// Ends the event loop once no window is open or detaching.
    fn exit_when_done(&mut self, desktop: &mut dyn Desktop) {
        self.closing.retain(|closing| !closing.is_done());
        if self.windows.is_empty() && self.closing.is_empty() {
            self.instance = None;
            desktop.exit();
        }
    }
}

/// Why `neno --recipe NAME` can't open `name`: the Recipes `config` has
/// (none without a config file).
pub fn no_such_recipe(name: &str, config: Option<&Config>) -> String {
    let names: Vec<&str> = config
        .map(|config| config.recipes.iter().map(|r| r.name.as_str()).collect())
        .unwrap_or_default();
    if names.is_empty() {
        format!("there is no Recipe called {name}: the config file has no Recipes")
    } else {
        format!(
            "there is no Recipe called {name}. The Recipes are: {}",
            names.join(", ")
        )
    }
}

impl App for Client {
    fn started(&mut self, platform: &mut Platform<'_>) {
        let waker = platform.waker();
        self.start(platform, Arc::new(move || waker.wake()));
    }

    fn event(&mut self, platform: &mut Platform<'_>, id: WindowId, event: Event) {
        self.window_event(platform, id, event);
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        self.wake_up(platform);
    }
}
