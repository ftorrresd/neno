//! A Window: one desktop window, its Tabs and what it draws.
//!
//! A Window owns its Tabs, its [`WindowUi`] and the state of its widgets;
//! the app hands it the surface to draw on with every call. It doesn't own
//! the Hosts' Connections: each of its Tabs refers to its Host's
//! ([`HostConnection`], held by the app), and the app hands it each
//! Connection's state and login questions
//! ([`Window::connection_events`]).
//!
//! A Window holds Tabs of any Hosts (ADR 0020), and has no Host of its
//! own: each Tab acts through its own Host's Connection, Drops and
//! Transfers included. `shown_hosts` holds each Host the Window shows, in
//! Tab-row order, as a group of the Tab row with its Connection's state as
//! the Window last heard it, its banners and its Transfer queue; a Host
//! leaves it with its last Tab, so the Window never holds on to a
//! Connection the app has closed. Commands act on the current Tab's Host
//! ([`Window::current`]). Hosts join from the host picker the Window shows
//! as an overlay (`host.choose`, `host_picker.rs`), which the app answers
//! with [`Window::open_tab_on`], and from Recipes, each of whose parts
//! names its Host.
//!
//! A Window opens on a Host (`opening`), whose first Tabs it opens once
//! that Host is reached: a new Session, the Workspace's or a Recipe's; the
//! Update question is asked then. Until later tickets give them a place
//! of their own, what is still per Window follows the Window's first
//! group's Host ([`Window::host`]): the Theme (ticket 05), and the
//! Workspace, whose format holds one Host per Window, so the Window saves
//! only that Host's Tabs (ticket 03). The last Host a Window shows stays
//! for its notice.
//!
//! The window draws its own title bar (ADRs 0014, 0015) with the Tabs in
//! it, and banners below it ([`neno_render::ui::WindowUi`], owned by the
//! [`View`]). The Tabs are `tabs`, left to right, each Host's together,
//! each showing one Session; `active` is the one shown. The title bar's
//! Tab strip is rebuilt from them whenever a Tab opens, closes, switches
//! or changes its label, or a Host's state changes
//! ([`Window::show_tabs`]).
//!
//! - `tabs.rs`: opening, switching and closing Tabs (closing Detaches),
//!   Tabs waiting for their Host, the Tab row's Host groups, renaming a
//!   Tab's Session, and the new-tab menu.
//! - `host_picker.rs`: the host picker as an overlay (`host.choose`).
//! - `alerts.rs`: a Session's Alerts mark its Tab and go to the desktop,
//!   unless the user is looking at the Tab.
//! - `title_bar.rs`: pointer events on the title bar and banners, what the
//!   widgets ask the window to do ([`neno_render::ui::UiAction`]), keys
//!   while a dialog or menu is open, banners, and the input method.
//! - `palette.rs`: the command palette.
//! - `theme_picker.rs`: the Theme picker (`theme.choose`), a value step of
//!   the palette that previews each Theme in the window.
//! - `releases.rs`: the Update prompt and command, Moves, and Sessions
//!   lost while the Host kept running.
//! - `restore.rs`: what the Workspace keeps of the window, and its Tabs
//!   coming back when neno starts.
//! - `login.rs`: each Host's Connection's state as the window shows it, and the
//!   login's dialogs (host keys, passphrases, passwords,
//!   keyboard-interactive rounds).
//! - `recipes.rs`: a Recipe's Tabs on each of its Hosts the Window
//!   shows, and "Open recipe…".
//! - `run_again.rs`: "Run Recipe commands again".
//! - `drops.rs`: files dragged onto a Tab are copied to the Host and their
//!   paths typed into that Tab's Session (Drops).
//! - `image_paste.rs`: Ctrl+Shift+V with only an image on the clipboard
//!   Drops it as a PNG file and types its path.
//! - `terminate.rs`: terminating a Tab's Session, and showing where the
//!   config file is.
//! - `transfers.rs`: Transfers (Shift+drop, `neno get`, Upload… and
//!   Download…), their progress toasts and the overwrite question.

mod dialogs;
mod host_picker;
mod login;
mod palette;
mod recipes;
mod releases;
mod restore;
mod run_again;
mod tabs;
mod terminate;
mod theme_picker;
mod title_bar;
mod value_step;

mod alerts;
mod clipboard;
mod drops;
mod image_paste;
mod transfers;

pub(crate) use drops::DropDone;
pub(crate) use drops::DropQueue;
pub(crate) use transfers::Queued;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neno_client_core::bridge::AttachedSession;
use neno_client_core::config::{Config, Host, Recipe};
use neno_client_core::connection::ConnectionState;
use neno_client_core::workspace::SavedConnection;
use neno_commands::{Availability, CommandId, Context, TabContext, ids};
use neno_platform::{Clipboard, Event};
use neno_proto::PresentationFacts;
use neno_render::ui::{CursorShape, GroupId, ImeRequest, WindowLayout, WindowUi};
use neno_render::{CellSize, FontSettings, Fonts, GridSize};
use neno_theme::{Theme, ThemeCatalogue};
use neno_vt::DefaultColors;

use super::approvals::RecipeApprovals;
use super::commands::{Commands, KeyRouter, KeyTarget};
use super::config::AppConfig;
use super::core::{ConnectionEvent, Core, CoreHandle, Inbox, Message};
use super::host_connection::{HostConnection, HostName};
use super::input::{Input, Sent};
use super::look::{Look, theme_colors};
use super::recent::RecentList;
use super::surface::Surface;
use super::tab::Tab;
use super::view::{Source, View};
use clipboard::ClipboardState;
use dialogs::OpenDialog;
use login::Waiting;
use palette::Palette;
pub use palette::PaletteHost;
use restore::Restore;
use tabs::NewTabMenu;
use theme_picker::ThemePick;

pub use recipes::RecipeAnswer;

/// How long reading Sessions' events may hold up the event loop at a time;
/// the rest is read after the next frame.
const READ_BUDGET: Duration = Duration::from_millis(8);

/// What the app should do with a window after an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Keep it open.
    Open,
    /// Close it ([`Window::close`]): the user asked, or its last
    /// Tab closed.
    Close,
}

/// What a window asks of the app, beyond itself
/// ([`Window::take_requests`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowRequest {
    /// Open a Tab on a new Session of this Host in the Window (chosen in
    /// its host picker): the app answers with [`Window::open_tab_on`] and
    /// the Host's Connection, which it opens if it isn't.
    OpenTabOn(Host),
    /// Quit neno (`app.quit`), keeping every window in the Workspace.
    Quit,
    /// The window changed the config file (the Theme picker kept a Theme):
    /// read it now, and give every window the result.
    ConfigSaved,
    /// Open this Host's window, or bring it forward if it has one (chosen
    /// in the command palette).
    OpenHost(Host),
    /// Open the Recipe with this name (`recipe.open.<name>`, "Open
    /// recipe…"): it may use other Hosts' windows.
    OpenRecipe(String),
    /// The user answered the approval of the Recipe opened `opening`th
    /// ([`Client`](super::Client) numbers them): the other windows' parts
    /// of it go on by the same answer ([`Window::recipe_answered`]).
    RecipeAnswered { opening: u64, answer: RecipeAnswer },
}

/// A Window: its Tabs, and what it draws. Event-loop side only; the
/// client core's work for it runs on the [`Core`] and comes back through
/// its inbox ([`Window::woken`]).
pub struct Window {
    /// Each Host the Window shows, in Tab-row order: see the module docs.
    /// Never empty.
    shown_hosts: Vec<WindowHost>,
    /// The Host the Window opened on, until its first Tabs open there.
    opening: Option<HostName>,
    /// Whether that Host was reached (its first Tabs may wait for the
    /// Update question).
    opening_reached: bool,
    next_group: u64,
    /// The Tabs waiting for their Host to be reached to start or attach
    /// their Sessions.
    unstarted: Vec<(u64, tabs::Start)>,
    /// The host picker, while it is open.
    host_picker: Option<super::host_picker::HostPicker>,
    /// What the host picker offers.
    host_choices: crate::app::HostChoices,
    core: CoreHandle,
    inbox: Arc<Inbox>,
    /// What the dialog on screen asks: its one owner (`dialogs.rs`).
    dialog: Option<OpenDialog>,
    /// Dialogs pushed aside, to show again once nothing is open.
    deferred: VecDeque<(OpenDialog, neno_render::ui::Dialog)>,
    /// The login's questions waiting for the dialog on screen to close.
    waiting: Waiting,
    /// The Tabs, left to right.
    tabs: Vec<Tab>,
    /// The Tab shown.
    active: Option<u64>,
    next_tab: u64,
    /// What the window shows while it has no Tab: connecting, or why it
    /// couldn't.
    notice: String,
    view: View,
    /// The Look in effect: its Theme is the kept one, which the Sessions'
    /// workers are told about.
    look: Look,
    /// The terminal's default colours as drawn: the kept Theme's, or the
    /// previewed one's.
    colors: DefaultColors,
    /// The Theme the Theme picker previews instead of the kept one.
    previewing: Option<Theme>,
    /// Every Theme by name, for the Theme picker.
    themes: ThemeCatalogue,
    /// The Theme the Window's Host's own entry names, if any.
    host_theme: Option<String>,
    /// The config file in effect, for the Look of the Window's Host.
    config_file: Option<Arc<Config>>,
    /// The Theme picker's progress, while it is open.
    theme_pick: Option<ThemePick>,
    /// The grid that fits the terminal area: every Session in the window
    /// takes this size.
    grid: GridSize,
    /// The cell size the Sessions' presentation facts give.
    cell: CellSize,
    input: Input,
    /// The commands and the keys that run them.
    commands: Commands,
    router: KeyRouter,
    /// Why the config file as saved isn't in effect.
    config_problem: Option<String>,
    /// What the config file in effect warns about.
    config_warning: Option<String>,
    /// Why a Theme file as saved isn't in effect (its last good Theme is).
    theme_problem: Option<String>,
    /// The Sessions lost while their Host (as the user sees it) kept
    /// running, for their details.
    logout_report: Option<(String, neno_client_core::diagnostics::LogoutReport)>,
    /// The config file, once the window is configured (the Theme picker
    /// writes it).
    config_path: Option<PathBuf>,
    /// The open new-tab menu.
    menu: Option<NewTabMenu>,
    /// How many new-tab menus were opened (to drop a late Session list).
    menus: u64,
    /// The open command palette.
    palette: Option<Palette>,
    /// How many palettes were opened (to drop a late Session list).
    palettes: u64,
    /// The other Hosts the palette offers.
    hosts: Vec<PaletteHost>,
    /// The items most recently run from the palette.
    recent: RecentList,
    /// The banners shown for failures, numbered from here.
    next_banner: u64,
    /// The pointer shape shown.
    cursor: Option<CursorShape>,
    /// The text field the input method composes for, if not the terminal.
    ime_field: Option<ImeRequest>,
    /// A paste into the open dialog's or menu's field waits for this
    /// clipboard's text.
    field_paste: Option<Clipboard>,
    /// Selection, copy and paste.
    clipboard: ClipboardState,
    /// What the window asks of the app, until it takes it.
    requests: Vec<WindowRequest>,
    /// The Tabs the Workspace restores, until the Host is reached.
    restore: Option<Restore>,
    /// Whether the window has the keyboard focus: the user is looking at
    /// its active Tab.
    focused: bool,
    /// Drops: the Host's Transfer queue, the open Drop question.
    drops: drops::DropState,
    /// Recipes' parts on this Host that haven't finished.
    recipe_parts: Vec<recipes::RecipePart>,
    next_part: u64,
    /// The approvals of Recipes' commands (the Workspace state file's).
    approvals: RecipeApprovals,
    /// The window has nothing left to show: a Recipe's opening was
    /// cancelled in a window that had no Tab.
    close_requested: bool,
    /// What "Open recipe…" lists: the config file's Recipes.
    recipes: Vec<value_step::StepItem>,
    /// The config file's Recipes, for "Run Recipe commands again".
    recipe_book: Vec<Recipe>,
    /// Where the Hosts the Recipes name connect, which their approvals
    /// cover.
    recipe_hosts: neno_client_core::recipes::RecipeHosts,
    /// Transfers, their progress view and overwrite questions.
    transfers: transfers::TransferView,
}

impl Window {
    /// Opens `host`'s window on `surface`: it shows that it is connecting
    /// at once, and a new Session as soon as it is attached.
    pub(crate) fn open(
        core: &Core,
        connection: Rc<HostConnection>,
        fonts: Fonts,
        look: &Look,
        surface: &mut dyn Surface,
    ) -> Window {
        let core = core.handle();
        let inbox = Inbox::new(core.wake.clone());
        let host = connection.host().clone();
        let downloads = core.downloads.clone();
        let mut view = View::new(
            fonts,
            look,
            surface.scale_factor(),
            surface.size(),
            &host.display_name(),
        );
        let grid = view.fit(surface.size());
        let cell = view.cell_size();
        let mut window = Window {
            inbox,
            core,
            shown_hosts: Vec::new(),
            opening: Some(connection.name().clone()),
            opening_reached: false,
            next_group: 1,
            unstarted: Vec::new(),
            host_picker: None,
            host_choices: Default::default(),
            dialog: None,
            deferred: VecDeque::new(),
            waiting: Waiting::new(),
            tabs: Vec::new(),
            active: None,
            next_tab: 1,
            notice: format!("Connecting to {}…", host.display_name()),
            colors: look.default_colors(),
            look: look.clone(),
            previewing: None,
            themes: ThemeCatalogue::bundled(),
            host_theme: None,
            config_file: None,
            theme_pick: None,
            grid,
            cell,
            view,
            input: Input::new(),
            commands: Commands::default(),
            router: KeyRouter::default(),
            config_problem: None,
            config_warning: None,
            theme_problem: None,
            logout_report: None,
            config_path: None,
            menu: None,
            menus: 0,
            palette: None,
            palettes: 0,
            hosts: Vec::new(),
            recent: RecentList::in_memory(),
            next_banner: title_bar::FIRST_FAILURE_BANNER,
            cursor: None,
            ime_field: None,
            field_paste: None,
            clipboard: ClipboardState::default(),
            requests: Vec::new(),
            restore: None,
            focused: true,
            drops: drops::DropState::default(),
            recipe_parts: Vec::new(),
            next_part: 1,
            approvals: RecipeApprovals::in_memory(),
            close_requested: false,
            recipes: Vec::new(),
            recipe_book: Vec::new(),
            recipe_hosts: Default::default(),
            transfers: transfers::TransferView::new(downloads),
        };
        window.window_host(&connection);
        window
            .view
            .ui_mut()
            .title_bar_mut()
            .set_status(Some("connecting".to_owned()));
        window.view.fit_notice(grid);
        window.show_notice();
        window.show_title(surface);
        surface.enable_ime(window.view.first_cell());
        surface.request_redraw();
        // It looks at where its Connection is once the app has set it up
        // (Tabs to restore, a Recipe's part): it may be connected already.
        window.inbox.post(Message::Joined);
        window
    }

    /// Opens `host`'s window as the Workspace saved it (`saved`): once
    /// the Host is reached, its Tabs attach their Sessions again (an
    /// Interrupted one Recovers), and the Tab that was shown is shown.
    /// Without Tabs to restore, it opens as [`Window::open`] does.
    pub(crate) fn restore(
        core: &Core,
        connection: Rc<HostConnection>,
        saved: &SavedConnection,
        fonts: Fonts,
        look: &Look,
        surface: &mut dyn Surface,
    ) -> Window {
        let mut window = Window::open(core, connection, fonts, look, surface);
        window.restore = Restore::of(saved);
        window
    }

    /// The Window's Host: its first group's, which what is still per
    /// Window follows (see the module docs).
    pub fn host(&self) -> &Host {
        self.first_host().connection.host()
    }

    /// The entry of the Window's first group's Host.
    fn first_host(&self) -> &WindowHost {
        self.shown_hosts.first().expect("a Window shows a Host")
    }

    /// The Connections of the Hosts the Window shows, in Tab-row order.
    fn shown_connections(&self) -> Vec<Rc<HostConnection>> {
        (self.shown_hosts.iter())
            .map(|h| h.connection.clone())
            .collect()
    }

    /// The Window's entry for the Host called `name`, if it shows it.
    fn shown_host(&self, name: &HostName) -> Option<&WindowHost> {
        self.shown_hosts
            .iter()
            .find(|h| h.connection.name() == name)
    }

    /// The client core's side, for what the app does on the Window's
    /// behalf.
    pub(crate) fn core(&self) -> &CoreHandle {
        &self.core
    }

    /// The Connection of the current Tab's Host (the Window's Host while
    /// it has no Tab): what commands act on.
    pub(crate) fn current(&self) -> &Rc<HostConnection> {
        self.active_tab()
            .map_or(&self.first_host().connection, |tab| tab.connection())
    }

    /// The Connection of the Host the Window opened on while its first
    /// Tabs wait for it, else the current Tab's Host's.
    pub(crate) fn opening_connection(&self) -> &Rc<HostConnection> {
        let opening = self.opening.as_ref().and_then(|name| self.shown_host(name));
        opening.map_or_else(|| self.current(), |h| &h.connection)
    }

    /// Whether the Window shows the Host called `name`: it has Tabs of it,
    /// waits for it to open its first Tabs or a Recipe's, or shows it in
    /// its notice.
    pub(crate) fn shows(&self, name: &HostName) -> bool {
        self.shown_host(name).is_some()
    }

    /// The Hosts whose Tabs the Window shows, in Tab-row order, by name.
    pub fn host_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for tab in &self.tabs {
            let name = tab.connection().name();
            if !names.iter().any(|n| *n == *name) {
                names.push(name.to_string());
            }
        }
        names
    }

    /// The labels of the Tab row's Host groups and their Tabs, in order:
    /// each group's header (the Host's name, and its state unless
    /// connected), then its Tabs' labels.
    pub fn tab_row(&self) -> Vec<(String, Vec<String>)> {
        let bar = self.view.ui().title_bar();
        let mut row: Vec<(String, Vec<String>)> = Vec::new();
        let mut last = None;
        for tab in bar.tabs() {
            if tab.group != last || row.is_empty() {
                last = tab.group;
                let group = bar.groups().iter().find(|g| Some(g.id) == tab.group);
                row.push((group.map(|g| g.header()).unwrap_or_default(), Vec::new()));
            }
            row.last_mut().expect("pushed").1.push(tab.title.clone());
        }
        row
    }

    /// What the window asked of the app since the last call: the app
    /// takes them after every event and wake.
    pub fn take_requests(&mut self) -> Vec<WindowRequest> {
        std::mem::take(&mut self.requests)
    }

    /// Takes the configuration in effect: the commands and the keys bound
    /// to them, the Theme (the Host's own, else the default), the font and
    /// bold brightening. While the config file as saved can't be used, a
    /// banner and the window's title say so (`neno config check` shows
    /// why); the last good configuration stays in effect.
    pub fn configure(&mut self, config: &AppConfig, surface: &mut dyn Surface) {
        self.commands = config.commands().clone();
        if *config.themes() != self.themes {
            self.themes = config.themes().clone();
        }
        self.config_file = Some(config.config().clone());
        self.recipes = recipes::recipe_items(config.config());
        self.config_path = Some(config.live().path().to_owned());
        self.recipe_book = config.config().recipes.clone();
        self.recipe_hosts = neno_client_core::recipes::RecipeHosts::from_config(
            config.config(),
            config.live().ssh_config(),
        );
        self.follow_host_look(surface);
        let problem = config.problem();
        let theme_problem = config.theme_problem();
        let warning = config.warning();
        if problem != self.config_problem
            || theme_problem != self.theme_problem
            || warning != self.config_warning
        {
            self.config_problem = problem;
            self.theme_problem = theme_problem;
            self.config_warning = warning;
            self.show_title(surface);
            self.show_config_problem(surface);
        }
    }

    /// Draws the Window in its Host's Theme (see the module docs), as the
    /// config file in effect says: after it is read, and after the
    /// Window's first group's Host changed.
    fn follow_host_look(&mut self, surface: &mut dyn Surface) {
        let Some(config) = self.config_file.clone() else {
            return;
        };
        let name = self.first_host().connection.name().clone();
        self.host_theme = config.host(&name).and_then(|host| host.theme.clone());
        let look = Look::for_host(&config, &self.themes, &name);
        self.set_look(&look, surface);
    }

    /// Ranks the palette's results with `recent`, and records what the
    /// palette runs in it (every window of the Client shares one).
    /// Without it, the window keeps a list of its own in memory.
    pub fn use_recent_list(&mut self, recent: RecentList) {
        self.recent = recent;
    }

    /// What the host picker offers: the app sets it whenever Hosts'
    /// Connections open or close, and when the config file changes.
    pub fn set_host_choices(&mut self, choices: crate::app::HostChoices) {
        self.host_choices = choices;
        self.host_choices_changed();
    }

    /// The host picker, while it is open over the Window.
    pub fn host_picker_items(&self) -> Option<Vec<String>> {
        self.host_picker.as_ref()?;
        self.view
            .ui()
            .picker()
            .map(|picker| picker.items().iter().map(|i| i.title.clone()).collect())
    }

    /// The Hosts the command palette offers besides this window's own:
    /// choosing one opens or focuses its window
    /// ([`WindowRequest::OpenHost`]). The app sets them whenever Hosts'
    /// windows open or close, and when the config file changes.
    pub fn set_hosts(&mut self, hosts: Vec<PaletteHost>) {
        self.hosts = hosts;
    }

    /// Why the config file as saved isn't in effect, if it isn't.
    pub fn config_problem(&self) -> Option<&str> {
        self.config_problem.as_deref()
    }

    /// Why a Theme file as saved isn't in effect, if one isn't.
    pub fn theme_problem(&self) -> Option<&str> {
        self.theme_problem.as_deref()
    }

    /// The window's widgets: the title bar with the Tabs, banners and any
    /// open dialog or menu.
    pub fn ui(&self) -> &WindowUi {
        self.view.ui()
    }

    /// Where the window's widgets and terminal are, in physical pixels.
    pub fn layout(&mut self) -> WindowLayout {
        self.view.ui_mut().layout()
    }

    /// The text the window shows: the active Tab's screen and scrollback,
    /// or the notice while there is no Session to show.
    pub fn shown_text(&self) -> String {
        let terminal = self
            .active_tab()
            .and_then(|tab| tab.session())
            .filter(|session| session.is_attached() || session.is_reconnecting())
            .and_then(|session| session.terminal());
        match terminal {
            Some(terminal) => terminal.screen_text().unwrap_or_default(),
            None => self.view.notice_text(),
        }
    }

    /// Handles an event from the window.
    pub fn event(&mut self, event: Event, surface: &mut dyn Surface) -> Next {
        let next = match event {
            Event::Resized { width, height } => {
                let maximized = surface.is_maximized();
                if self.view.ui().title_bar().maximized() != maximized {
                    self.view.ui_mut().title_bar_mut().set_maximized(maximized);
                }
                self.resized((width, height), surface);
                Next::Open
            }
            Event::ScaleChanged(scale) => {
                // A `Resized` follows, which fits the grid.
                self.view.set_scale(scale);
                surface.request_redraw();
                Next::Open
            }
            Event::Redraw => {
                self.draw(surface);
                Next::Open
            }
            Event::Key(key) => self.key(key, surface),
            Event::ImePreedit { text, cursor } => {
                // A dialog's or menu's field, else the terminal, composes.
                if !self.view.ui_mut().preedit(&text, cursor) {
                    self.view.set_preedit(&text, cursor);
                }
                surface.request_redraw();
                Next::Open
            }
            Event::ImeCommit(text) => {
                if !self.view.ui_mut().text(&text) {
                    self.view.set_preedit("", None);
                    let Window {
                        tabs,
                        active,
                        input,
                        ..
                    } = self;
                    let sent = active_session(tabs, *active)
                        .map_or(Sent::Nothing, |session| input.text(&text, session));
                    self.sent(sent, surface);
                }
                surface.request_redraw();
                Next::Open
            }
            Event::Pointer {
                event,
                mods,
                scroll,
            } => self.pointer(event, mods, scroll, surface),
            Event::ClipboardText { clipboard, text } => {
                if !self.paste_into_field(clipboard, text.as_deref(), surface) {
                    self.clipboard_text(clipboard, text, surface);
                }
                Next::Open
            }
            Event::ClipboardImage { image } => {
                self.clipboard_image(image, surface);
                Next::Open
            }
            Event::Focused(focused) => {
                // The cursor turns into an outline without focus, and the
                // title bar dims.
                self.view.set_focused(focused);
                self.focused = focused;
                // Looking at the active Tab again clears its marker.
                self.show_tabs();
                surface.request_redraw();
                if !focused {
                    self.input.focus_lost();
                }
                let Window {
                    tabs,
                    active,
                    input,
                    ..
                } = self;
                if let Some(session) = active_session(tabs, *active) {
                    input.focus(focused, session);
                }
                Next::Open
            }
            // With Shift, a Transfer into the shell's directory; else
            // Drops.
            Event::FilesDropped { x, y, paths, mods } if mods.contains(neno_vt::Mods::SHIFT) => {
                self.files_shift_dropped(x, y, paths, surface);
                Next::Open
            }
            Event::FilesDropped { x, y, paths, .. } => {
                self.files_dropped(x, y, paths, surface);
                Next::Open
            }
            Event::CloseRequested => Next::Close,
            _ => Next::Open,
        };
        // A dialog pushed aside by a menu that closed now.
        self.show_next_dialog(surface);
        self.sync_tab_bar(surface);
        self.sync_palette(surface);
        self.sync_host_picker();
        self.sync_transfers(surface);
        self.sync_ime(surface);
        next
    }

    /// Draws the window with `look` from now on. A new Theme repaints every
    /// Tab, scrollback included, without reattaching: its colours become
    /// each replica's defaults, so colours programs set stay on top, and
    /// the Sessions' workers get them as presentation facts (the Theme is
    /// kept, not previewed). A new font refits the window
    /// ([`Window::set_font`]).
    pub fn set_look(&mut self, look: &Look, surface: &mut dyn Surface) {
        self.set_font(&look.font, surface);
        if look.bold_is_bright != self.look.bold_is_bright {
            self.look.bold_is_bright = look.bold_is_bright;
            self.view.set_bold_is_bright(look.bold_is_bright);
            surface.request_redraw();
        }
        if look.theme != self.look.theme {
            self.look.theme = look.theme.clone();
            // A previewed Theme stays on screen until the picker closes.
            if self.previewing.is_none() {
                self.show_theme(&look.theme, surface);
            }
            let facts = self.presentation();
            for tab in &mut self.tabs {
                tab.set_presentation(&facts);
            }
        }
    }

    /// Draws every Tab, scrollback included, and the window's chrome in
    /// `theme`'s colours. Only the window changes: the Sessions' workers
    /// aren't told ([`Window::set_look`] tells them).
    fn show_theme(&mut self, theme: &Theme, surface: &mut dyn Surface) {
        self.colors = theme_colors(theme);
        for tab in &mut self.tabs {
            tab.set_colors(&self.colors);
        }
        self.view.set_look_colors(&self.colors, theme.chrome());
        surface.request_redraw();
    }

    /// Whether the active Tab's viewport is scrolled back through the
    /// scrollback, away from the live screen.
    pub fn scrolled_back(&self) -> bool {
        self.active_tab()
            .and_then(|tab| tab.session())
            .and_then(|session| session.terminal())
            .is_some_and(|terminal| !terminal.viewport_at_bottom())
    }

    /// Draws with `font` from now on (a family that isn't installed is
    /// replaced by the embedded font, at `font`'s size). The window's grid
    /// is fitted to the new cell size, and every Session in it takes the
    /// new size and cell size, as after a resize.
    pub fn set_font(&mut self, font: &FontSettings, surface: &mut dyn Surface) {
        if *font == self.look.font {
            return;
        }
        self.look.font = font.clone();
        self.view.set_font(font);
        self.resized(surface.size(), surface);
    }

    /// Handles what the client core sent, and reads every Session's events.
    pub fn woken(&mut self, surface: &mut dyn Surface) -> Next {
        for message in self.inbox.take() {
            match message {
                Message::Joined => {
                    for connection in self.shown_connections() {
                        let state = connection.state();
                        self.host_state(&connection, state, surface);
                    }
                }
                Message::Trusted { host, result } => self.trusted(&host, result, surface),
                Message::Attached {
                    tab,
                    host,
                    result: Ok(session),
                } => self.attached(tab, &host, session, surface),
                Message::Attached {
                    tab,
                    result: Err(error),
                    ..
                } => self.attach_failed(tab, &error, surface),
                Message::Sessions { menu, result } => self.listed(menu, result, surface),
                Message::PaletteSessions { palette, result } => {
                    self.palette_listed(palette, result);
                }
                Message::Updated { host, result } => self.updated(&host, result, surface),
                Message::MoveFailed { offer, error } => self.move_failed(&offer, &error, surface),
                Message::LogoutReport { host, report } => self.lost_sessions(host, report, surface),
                Message::Restorable(result) => self.restore_tabs(result, surface),
                Message::Dropped(done) => self.dropped(done, surface),
                Message::RecipeSessions {
                    part,
                    sessions,
                    error,
                    unrun,
                } => self.recipe_sessions(part, sessions, error, unrun, surface),
                Message::TerminateChecked {
                    tab,
                    session_id,
                    result,
                } => self.terminate_checked(tab, session_id, result, surface),
                Message::Terminated { tab, result } => self.terminated(tab, result, surface),
                Message::RecipeChecked {
                    part,
                    runs_commands,
                } => self.recipe_checked(part, runs_commands, surface),
                Message::TransferQueued(result) => self.transfer_queued(result, surface),
            }
        }
        let next = self.read_sessions(surface);
        // A dialog (an approval, say) waits for the one in its way.
        self.show_next_dialog(surface);
        // Control may have moved, or a link dropped.
        self.sync_tab_bar(surface);
        // The commands that apply may have changed.
        self.sync_palette(surface);
        self.sync_transfers(surface);
        // A Tab that went may have taken its rename dialog with it.
        self.sync_ime(surface);
        next
    }

    /// What a Host's Connection said, taken by the app
    /// ([`HostConnection::take_events`]): its state, and a question of the
    /// login's for this Window to ask (the app picks the Window).
    /// [`Window::woken`] follows.
    pub(crate) fn connection_events(
        &mut self,
        connection: &Rc<HostConnection>,
        events: Vec<ConnectionEvent>,
        surface: &mut dyn Surface,
    ) {
        for event in events {
            match event {
                ConnectionEvent::State(state) => self.host_state(connection, state, surface),
                ConnectionEvent::Prompt(prompt) => {
                    let host = connection.host().clone();
                    self.prompt(login::HostPrompt { host, prompt }, surface);
                }
            }
        }
        self.show_tabs();
    }

    /// Closes the window: every Session is detached through its Host's
    /// Connection and keeps running on the Host. The app closes the
    /// Connections no Window shows any more ([`HostConnection::close`]),
    /// which waits for those detaches.
    pub(crate) fn close(mut self) {
        self.cancel_recipe_parts();
        for tab in &mut self.tabs {
            if let Some(session) = tab.take_session() {
                tab.connection().detach_later(&self.core, session);
            }
        }
        // Questions still open are declined.
        self.dialog = None;
        self.deferred.clear();
        self.waiting.clear();
    }

    /// A key: the open dialog or menu's, a command's, or the terminal's.
    fn key(&mut self, key: neno_vt::KeyEvent, surface: &mut dyn Surface) -> Next {
        if self.view.ui().overlay().is_some() {
            return self.overlay_key(&key, surface);
        }
        match self.router.route(&key, &self.commands) {
            KeyTarget::Command(id) => return self.run_command(&id, surface),
            KeyTarget::Taken => {}
            KeyTarget::Terminal => {
                let Window {
                    tabs,
                    active,
                    input,
                    ..
                } = self;
                let sent = active_session(tabs, *active)
                    .map_or(Sent::Nothing, |session| input.key(&key, session));
                self.sent(sent, surface);
            }
        }
        Next::Open
    }

    /// Runs a command, if it can run in the window's state now. A key
    /// bound to it is the window's either way.
    fn run_command(&mut self, id: &CommandId, surface: &mut dyn Surface) -> Next {
        let Some(command) = self.commands.registry().get(id.as_str()) else {
            return Next::Open;
        };
        if command.availability(&self.command_context()) != Availability::Enabled {
            return Next::Open;
        }
        // A command that needs a value asks for it in the palette's box
        // (`palette.rs` says how a command's ticket serves its step).
        if command.value_step().is_some() && palette::serves_step(id) {
            self.open_step(id.clone(), None, surface);
            return Next::Open;
        }
        // Each command's ticket runs it here: Control (29), Update and Move
        // (30), Terminate and the config file's location (31), Transfers
        // (35), Themes (themes 06) and Recipes (recipes 05 and 07).
        match id.as_str() {
            ids::PALETTE_OPEN => self.toggle_palette(surface),
            ids::CLIPBOARD_COPY => self.copy(surface),
            ids::CLIPBOARD_PASTE => self.paste(Clipboard::Standard, surface),
            ids::TAB_NEW => self.open_new_tab(surface),
            ids::HOST_CHOOSE => self.open_host_picker(surface),
            ids::APP_QUIT => self.requests.push(WindowRequest::Quit),
            ids::TAB_CLOSE => {
                if let Some(active) = self.active {
                    return self.close_tab(active, surface);
                }
            }
            ids::TAB_NEXT => self.cycle_tabs(1, surface),
            ids::TAB_PREVIOUS => self.cycle_tabs(-1, surface),
            ids::RELEASE_UPDATE => self.update_release(surface),
            ids::SESSION_MOVE => self.start_move_of_active_tab(surface),
            ids::SESSION_TERMINATE => {
                if let Some(active) = self.active {
                    self.terminate(active);
                }
            }
            ids::CONFIG_SHOW_PATH => self.show_config_path(surface),
            ids::RECIPE_RUN_AGAIN => self.run_recipe_again(surface),
            ids::SESSION_TAKE_CONTROL => self.take_control(surface),
            other => {
                if let Some(recipe) = other.strip_prefix(ids::RECIPE_OPEN_PREFIX) {
                    self.request_recipe(recipe);
                }
            }
        }
        Next::Open
    }

    /// The window's state, as commands see it. A Tab counts while its
    /// Session is still starting, so that it can be switched away from
    /// and closed.
    fn command_context(&self) -> Context {
        Context {
            host_connected: self.state_of(self.current()) == ConnectionState::Connected,
            tab: self.active_tab().map(|tab| TabContext {
                read_only: tab.read_only(),
                session_name: tab.name().map(str::to_owned),
                recipe_tab: self.recipe_tab().is_some(),
                move_to: self.tab_move_offer(tab).map(|offer| offer.to),
            }),
        }
    }

    /// The window title (for the taskbar; neno draws its own title bar):
    /// the current Tab's Host, and whether the config file has a problem.
    fn show_title(&self, surface: &mut dyn Surface) {
        let mut title = format!("{} — neno", self.current().display_name());
        if self.config_problem.is_some() {
            title.push_str(" — config file error (`neno config check` shows it)");
        } else if self.theme_problem.is_some() {
            title.push_str(" — Theme file error (`neno config check` shows it)");
        }
        surface.set_title(&title);
    }

    fn presentation(&self) -> PresentationFacts {
        self.look.presentation(self.cell)
    }

    /// Fits the window's grid to its size and widgets: after a resize, a
    /// new font, or a banner coming or going.
    fn resized(&mut self, size: (u32, u32), surface: &mut dyn Surface) {
        let grid = self.view.fit(size);
        if grid != self.grid {
            self.grid = grid;
            self.view.fit_notice(grid);
            for tab in &mut self.tabs {
                tab.resize(grid);
            }
        }
        let cell = self.view.cell_size();
        if cell != self.cell {
            self.cell = cell;
            let facts = self.presentation();
            for tab in &mut self.tabs {
                tab.set_presentation(&facts);
            }
        }
        surface.request_redraw();
    }

    fn draw(&mut self, surface: &mut dyn Surface) {
        self.show_notice();
        let Window {
            view, tabs, active, ..
        } = self;
        let terminal = tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == *active)
            .and_then(|tab| {
                let id = tab.id;
                tab.shown()
                    .and_then(|session| session.terminal_mut())
                    .map(|terminal| (id, terminal))
            });
        let source = match terminal {
            Some((id, terminal)) => Source::Tab(id, terminal),
            None => Source::Notice,
        };
        if let Err(error) = view.draw(surface, source) {
            eprintln!("neno: {error}");
        }
    }

    fn read_sessions(&mut self, surface: &mut dyn Surface) -> Next {
        let deadline = Instant::now() + READ_BUDGET;
        let mut redraw = false;
        let mut more = false;
        let mut labels = false;
        let mut ended = Vec::new();
        let mut lost = Vec::new();
        let mut clipboard_writes = Vec::new();
        let mut alerts = Vec::new();
        let mut ran_again = Vec::new();
        let mut downloads = Vec::new();
        for tab in &mut self.tabs {
            let mut changes = tab.read_events(deadline, &self.colors);
            if let Some(result) = changes.ran_again.take() {
                ran_again.push((tab.id, result));
            }
            if !changes.alerts.is_empty() {
                alerts.push((tab.id, std::mem::take(&mut changes.alerts)));
            }
            if !changes.downloads.is_empty() {
                downloads.push((tab.id, std::mem::take(&mut changes.downloads)));
            }
            if !changes.clipboard.is_empty() {
                clipboard_writes.push((tab.id, std::mem::take(&mut changes.clipboard)));
            }
            let active = Some(tab.id) == self.active;
            if active && changes.caught_up {
                self.view.invalidate();
            }
            redraw |= active && (changes.screen || changes.caught_up);
            more |= changes.more;
            // A read-only Tab is marked in the strip.
            labels |= changes.label || changes.control;
            if changes.ended {
                ended.push(tab.id);
            } else if let Some(reason) = changes.lost {
                lost.push((tab.id, reason));
            }
        }
        for (tab, writes) in clipboard_writes {
            self.clipboard_writes(tab, writes, surface);
        }
        for (tab, alerts) in alerts {
            labels |= self.alerted(tab, &alerts);
        }
        for (tab, result) in ran_again {
            self.ran_again(tab, result, surface);
        }
        for (tab, paths) in downloads {
            self.download_requested(tab, paths, surface);
        }
        if more {
            // Read the rest after the next frame.
            (self.inbox.wake())();
        }
        for (tab, reason) in lost {
            let Some(found) = self.tabs.iter().find(|t| t.id == tab) else {
                continue;
            };
            let host = found.connection().display_name();
            let what = format!("The connection to {host} was lost");
            let detail = format!(
                "{reason}\n\nThe Session keeps running on {host}: open it again from the \
                 new-tab menu."
            );
            eprintln!("neno: {what}: {detail}");
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab) {
                tab.notice = format!("{what}:\n\n{detail}");
            }
            redraw |= Some(tab) == self.active;
        }
        // A Session that Ended takes its Tab with it.
        for tab in ended {
            if self.remove_tab(tab, surface) == Next::Close {
                return Next::Close;
            }
        }
        if labels {
            self.show_tabs();
            redraw = true;
        }
        if redraw {
            surface.request_redraw();
        }
        Next::Open
    }

    /// Shows a failure that leaves the window without a Session to show.
    fn show_failure(&mut self, what: &str, detail: &str, surface: &mut dyn Surface) {
        eprintln!("neno: {what}: {detail}");
        self.notice = format!("{what}:\n\n{detail}");
        self.show_notice();
        self.view.invalidate();
        surface.request_redraw();
    }

    /// Puts the notice for what is shown now in the view: the active
    /// Tab's while its Session isn't attached, else the window's.
    fn show_notice(&mut self) {
        let text = match self.active_tab() {
            Some(tab) => tab.notice.clone(),
            None => self.link_notice(),
        };
        self.view.set_notice(&text);
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|tab| Some(tab.id) == self.active)
    }

    fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        let active = self.active;
        self.tabs.iter_mut().find(|tab| Some(tab.id) == active)
    }

    /// After input went to the program: the selection goes, and the
    /// viewport may have come back to the live screen.
    fn sent(&mut self, sent: Sent, surface: &mut dyn Surface) {
        match sent {
            Sent::Nothing => {}
            Sent::Bytes => self.typed(surface),
            Sent::BytesAndScrolled => {
                surface.request_redraw();
                self.typed(surface);
            }
        }
    }
}

/// The active Tab's Session, while it is attached.
fn active_session(tabs: &mut [Tab], active: Option<u64>) -> Option<&mut AttachedSession> {
    tabs.iter_mut()
        .find(|tab| Some(tab.id) == active)
        .and_then(Tab::attached)
}

/// Each Host the Window shows: its group in the Tab row, where its
/// Connection is as the Window last heard, its banners, and the Transfer
/// queue of the Window's Drops and Transfers to it.
pub(crate) struct WindowHost {
    pub group: GroupId,
    pub connection: Rc<HostConnection>,
    pub state: ConnectionState,
    /// The banner saying the Host isn't connected, and what to do.
    pub banner: u64,
    /// The banner naming the ssh_config directives its Connection doesn't
    /// honour, shown once it is first reached here.
    pub warnings_banner: u64,
    /// Whether the Window saw the Host reached.
    pub reached: bool,
    pub queue: DropQueue,
}
