//! A Connection: the one window open to a Host, and its Tabs.

mod clipboard;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use neno_client_core::bridge::{AttachOptions, AttachedSession, NewSession};
use neno_client_core::config::Host;
use neno_commands::{Availability, CommandId, Context, TabContext, ids};
use neno_platform::{Clipboard, Event};
use neno_proto::PresentationFacts;
use neno_render::{CellSize, FontSettings, Fonts, GridSize};
use neno_vt::DefaultColors;

use super::commands::{Commands, KeyRouter, KeyTarget};
use super::config::AppConfig;
use super::core::{Core, CoreHandle, HostLink, Inbox, Message};
use super::input::{Input, Sent};
use super::look::Look;
use super::surface::Surface;
use super::tab::Tab;
use super::view::{Source, View};
use clipboard::ClipboardState;

/// How long reading Sessions' events may hold up the event loop at a time;
/// the rest is read after the next frame.
const READ_BUDGET: Duration = Duration::from_millis(8);

/// How long closing a window waits for each Session to confirm it detached.
const DETACH_TIMEOUT: Duration = Duration::from_secs(2);

/// What the app should do with a window after an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Keep it open.
    Open,
    /// Close it ([`Connection::close`]): the user asked, or its last
    /// Session Ended.
    Close,
}

/// How far the window got in reaching its Host.
enum Link {
    Connecting,
    Connected(Arc<HostLink>),
    Failed,
}

/// One Host's window: its link to the Host, its Tabs, and what it draws.
/// Event-loop side only; the client core's work for it runs on the
/// [`Core`] and comes back through its inbox ([`Connection::woken`]).
pub struct Connection {
    host: Host,
    core: CoreHandle,
    inbox: Arc<Inbox>,
    link: Link,
    tabs: Vec<Tab>,
    active: Option<u64>,
    next_tab: u64,
    view: View,
    look: Look,
    colors: DefaultColors,
    /// The grid that fits the window: every Session in it takes this size.
    grid: GridSize,
    /// The cell size the Sessions' presentation facts give.
    cell: CellSize,
    input: Input,
    /// The commands and the keys that run them.
    commands: Commands,
    router: KeyRouter,
    /// Why the config file as saved isn't in effect.
    config_problem: Option<String>,
    /// Selection, copy and paste.
    clipboard: ClipboardState,
}

impl Connection {
    /// Opens `host`'s window on `surface`: it shows that it is connecting
    /// at once, and a new Session as soon as it is attached.
    pub fn open(
        core: &Core,
        host: Host,
        fonts: Fonts,
        look: &Look,
        surface: &mut dyn Surface,
    ) -> Connection {
        let core = core.handle();
        let view = View::new(fonts, look, surface.scale_factor(), surface.size());
        let grid = view.grid(surface.size());
        let cell = view.cell_size();
        let mut connection = Connection {
            inbox: Inbox::new(core.wake.clone()),
            core,
            link: Link::Connecting,
            tabs: Vec::new(),
            active: None,
            next_tab: 1,
            colors: look.default_colors(),
            look: look.clone(),
            grid,
            cell,
            view,
            input: Input::new(),
            commands: Commands::default(),
            router: KeyRouter::default(),
            config_problem: None,
            clipboard: ClipboardState::default(),
            host,
        };
        connection.view.fit_notice(grid);
        connection
            .view
            .set_notice(&format!("Connecting to {}…", connection.host.name));
        connection.show_title(surface);
        surface.enable_ime(connection.view.first_cell());
        surface.request_redraw();
        connection.connect();
        connection
    }

    /// The Host.
    pub fn host(&self) -> &Host {
        &self.host
    }

    /// Takes the configuration in effect: the commands and the keys bound
    /// to them, the Theme, the font and bold brightening. While the config
    /// file as saved can't be used, the window says so in its title (`neno
    /// config check` shows why); the last good configuration stays in
    /// effect.
    pub fn configure(&mut self, config: &AppConfig, surface: &mut dyn Surface) {
        self.commands = config.commands().clone();
        self.set_look(&Look::from_config(config.config()), surface);
        let problem = config.problem();
        if problem != self.config_problem {
            self.config_problem = problem;
            self.show_title(surface);
        }
    }

    /// Why the config file as saved isn't in effect, if it isn't.
    pub fn config_problem(&self) -> Option<&str> {
        self.config_problem.as_deref()
    }

    /// The text the window shows: the active Tab's screen and scrollback,
    /// or the notice while there is no Session to show.
    pub fn shown_text(&self) -> String {
        let terminal = self
            .active_tab()
            .and_then(|tab| tab.session())
            .filter(|session| session.is_attached())
            .and_then(|session| session.terminal());
        match terminal {
            Some(terminal) => terminal.screen_text().unwrap_or_default(),
            None => self.view.notice_text(),
        }
    }

    /// Handles an event from the window.
    pub fn event(&mut self, event: Event, surface: &mut dyn Surface) -> Next {
        match event {
            Event::Resized { width, height } => self.resized((width, height), surface),
            Event::ScaleChanged(scale) => {
                // A `Resized` follows, which fits the grid.
                self.view.set_scale(scale);
                surface.request_redraw();
            }
            Event::Redraw => self.draw(surface),
            Event::Key(key) => match self.router.route(&key, &self.commands) {
                KeyTarget::Command(id) => self.run_command(&id, surface),
                KeyTarget::Taken => {}
                KeyTarget::Terminal => {
                    let Connection {
                        tabs,
                        active,
                        input,
                        ..
                    } = self;
                    let sent = active_session(tabs, *active)
                        .map_or(Sent::Nothing, |session| input.key(&key, session));
                    self.sent(sent, surface);
                }
            },
            Event::ImePreedit { text, cursor } => {
                self.view.set_preedit(&text, cursor);
                surface.request_redraw();
            }
            Event::ImeCommit(text) => {
                self.view.set_preedit("", None);
                surface.request_redraw();
                let Connection {
                    tabs,
                    active,
                    input,
                    ..
                } = self;
                let sent = active_session(tabs, *active)
                    .map_or(Sent::Nothing, |session| input.text(&text, session));
                self.sent(sent, surface);
            }
            Event::Pointer {
                event,
                mods,
                scroll,
            } => {
                // The title bar's widgets take pointer events first once
                // they are in the window (ticket 25).
                self.pointer(event, mods, scroll, surface);
            }
            Event::ClipboardText { clipboard, text } => {
                self.clipboard_text(clipboard, text, surface);
            }
            Event::Focused(focused) => {
                // The cursor turns into an outline without focus.
                self.view.set_focused(focused);
                surface.request_redraw();
                if !focused {
                    self.input.focus_lost();
                }
                let Connection {
                    tabs,
                    active,
                    input,
                    ..
                } = self;
                let session = active_session(tabs, *active);
                if let Some(session) = session {
                    input.focus(focused, session);
                }
            }
            Event::CloseRequested => return Next::Close,
            _ => {}
        }
        Next::Open
    }

    /// Draws the window with `look` from now on. A new Theme repaints every
    /// Tab, scrollback included, without reattaching: its colours become
    /// each replica's defaults, so colours programs set stay on top, and
    /// the Sessions' workers get them as presentation facts (the Theme is
    /// kept, not previewed). A new font refits the window
    /// ([`Connection::set_font`]).
    pub fn set_look(&mut self, look: &Look, surface: &mut dyn Surface) {
        self.set_font(&look.font, surface);
        if look.bold_is_bright != self.look.bold_is_bright {
            self.look.bold_is_bright = look.bold_is_bright;
            self.view.set_bold_is_bright(look.bold_is_bright);
            surface.request_redraw();
        }
        if look.theme != self.look.theme {
            self.look.theme = look.theme.clone();
            self.colors = self.look.default_colors();
            for tab in &mut self.tabs {
                tab.set_colors(&self.colors);
            }
            self.view.set_colors(&self.colors);
            let facts = self.presentation();
            for tab in &mut self.tabs {
                tab.set_presentation(&facts);
            }
            surface.request_redraw();
        }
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
                Message::Connected(Ok(reached)) => {
                    for warning in &reached.warnings {
                        eprintln!("neno: {}: {warning}", self.host.name);
                    }
                    self.link = Link::Connected(Arc::new(reached.link));
                    self.open_tab(surface);
                }
                Message::Connected(Err(error)) => {
                    self.link = Link::Failed;
                    let what = format!("Could not connect to {}", self.host.name);
                    self.show_failure(&what, &error, surface);
                }
                Message::Attached {
                    tab,
                    result: Ok(session),
                } => {
                    let (grid, colors) = (self.grid, self.colors.clone());
                    match self.tabs.iter_mut().find(|t| t.id == tab) {
                        Some(tab) => {
                            tab.adopt(session, grid, &colors);
                            self.view.invalidate();
                            surface.request_redraw();
                        }
                        // Its Tab is gone: leave the Session detached.
                        None => self.detach_later(session),
                    }
                }
                Message::Attached {
                    tab,
                    result: Err(error),
                } => {
                    self.tabs.retain(|t| t.id != tab);
                    let what = format!("Could not start a Session on {}", self.host.name);
                    self.show_failure(&what, &error, surface);
                }
            }
        }
        self.read_sessions(surface)
    }

    /// Closes the window: every Session is detached and keeps running on
    /// the Host. The work finishes on the client core.
    pub fn close(mut self) -> Closing {
        let sessions: Vec<_> = self.tabs.iter_mut().filter_map(Tab::take_session).collect();
        let link = match std::mem::replace(&mut self.link, Link::Failed) {
            Link::Connected(link) => Some(link),
            _ => None,
        };
        let done = Arc::new(AtomicBool::new(false));
        let finished = done.clone();
        let wake = self.inbox.wake();
        self.core.runtime.spawn(async move {
            let detaches: Vec<_> = sessions
                .into_iter()
                .map(|mut session| {
                    tokio::spawn(async move {
                        let _ = session.detach(DETACH_TIMEOUT).await;
                    })
                })
                .collect();
            for detach in detaches {
                let _ = detach.await;
            }
            if let Some(link) = link.and_then(|link| Arc::try_unwrap(link).ok()) {
                link.close().await;
            }
            finished.store(true, Ordering::Release);
            wake();
        });
        Closing { done }
    }

    /// Runs a command, if it can run in the window's state now. A key
    /// bound to it is the window's either way.
    fn run_command(&mut self, id: &CommandId, surface: &mut dyn Surface) {
        let Some(command) = self.commands.registry().get(id.as_str()) else {
            return;
        };
        if command.availability(&self.command_context()) != Availability::Enabled {
            return;
        }
        // Each command's ticket runs it here: Tabs (MVP 25), the host
        // picker (26), the palette and its value steps (command-palette 02
        // and 04), Control (29), Update and Move (30), Terminate and the
        // config file's location (31), Transfers (35), Themes (themes 06)
        // and Recipes (recipes 05 and 07).
        match id.as_str() {
            ids::CLIPBOARD_COPY => self.copy(surface),
            ids::CLIPBOARD_PASTE => self.paste(Clipboard::Standard, surface),
            _ => {}
        }
    }

    /// The window's state, as commands see it.
    fn command_context(&self) -> Context {
        let attached = self
            .active_tab()
            .and_then(|tab| tab.session())
            .is_some_and(|session| session.is_attached());
        Context {
            host_connected: matches!(self.link, Link::Connected(_)),
            // Control (ticket 29), Moves (30) and Recipes (recipes 07) fill
            // in the rest.
            tab: attached.then(TabContext::default),
        }
    }

    /// The window title: the Host, and whether the config file has a
    /// problem.
    fn show_title(&self, surface: &mut dyn Surface) {
        let mut title = format!("{} — neno", self.host.name);
        if self.config_problem.is_some() {
            title.push_str(" — config file error (`neno config check` shows it)");
        }
        surface.set_title(&title);
    }

    fn connect(&mut self) {
        let inbox = self.inbox.clone();
        let connector = self.core.connector.clone();
        let host = self.host.clone();
        let runtime = self.core.runtime.clone();
        // The client core's SSH login isn't `Send` (its authentication
        // holds a non-`Sync` closure across awaits), so it can't be a task
        // of its own: run it on a thread, inside the runtime.
        let started = std::thread::Builder::new()
            .name("neno-connect".to_owned())
            .spawn(move || {
                let result = runtime.block_on(connector.connect(&host));
                inbox.post(Message::Connected(result));
            });
        if let Err(error) = started {
            self.inbox.post(Message::Connected(Err(format!(
                "cannot start a thread: {error}"
            ))));
        }
    }

    /// Opens a Tab on a new Session.
    fn open_tab(&mut self, surface: &mut dyn Surface) {
        let Link::Connected(link) = &self.link else {
            return;
        };
        let link = link.clone();
        let id = self.next_tab;
        self.next_tab += 1;
        self.tabs.push(Tab::new(id));
        self.active.get_or_insert(id);
        self.view
            .set_notice(&format!("Starting a new Session on {}…", self.host.name));
        surface.request_redraw();

        let grid = self.grid;
        let options = AttachOptions {
            cols: grid.cols,
            rows: grid.rows,
            presentation: Some(self.presentation()),
            on_activity: Some(self.inbox.wake()),
        };
        let inbox = self.inbox.clone();
        self.core.runtime.spawn(async move {
            let result = async {
                let new = NewSession {
                    cols: grid.cols,
                    rows: grid.rows,
                    ..NewSession::default()
                };
                let created = link.create_session(&new).await?;
                link.attach(&created.session_id, options).await
            }
            .await
            .map(Box::new);
            inbox.post(Message::Attached { tab: id, result });
        });
    }

    fn detach_later(&self, mut session: Box<neno_client_core::bridge::AttachedSession>) {
        self.core.runtime.spawn(async move {
            let _ = session.detach(DETACH_TIMEOUT).await;
        });
    }

    fn presentation(&self) -> PresentationFacts {
        self.look.presentation(self.cell)
    }

    fn resized(&mut self, size: (u32, u32), surface: &mut dyn Surface) {
        let grid = self.view.grid(size);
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
        let Connection {
            view, tabs, active, ..
        } = self;
        let terminal = tabs
            .iter_mut()
            .find(|tab| Some(tab.id) == *active)
            .and_then(|tab| {
                let id = tab.id;
                tab.attached()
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
        let mut ended = Vec::new();
        let mut lost = None;
        let mut clipboard_writes = Vec::new();
        for tab in &mut self.tabs {
            let mut changes = tab.read_events(deadline, &self.colors);
            if !changes.clipboard.is_empty() {
                clipboard_writes.push((tab.id, std::mem::take(&mut changes.clipboard)));
            }
            let active = Some(tab.id) == self.active;
            if active && changes.caught_up {
                self.view.invalidate();
            }
            redraw |= active && (changes.screen || changes.caught_up);
            more |= changes.more;
            if changes.ended {
                ended.push(tab.id);
            } else if let Some(reason) = changes.lost
                && active
            {
                lost = Some(reason);
            }
        }
        for (tab, writes) in clipboard_writes {
            self.clipboard_writes(tab, writes, surface);
        }
        if more {
            // Read the rest after the next frame.
            (self.inbox.wake())();
        }
        if let Some(reason) = lost {
            self.show_failure(
                &format!("The connection to {} was lost", self.host.name),
                &format!(
                    "{reason}\n\nThe Session keeps running on {}. Reconnecting comes \
                     with a later version of neno: close this window and connect again.",
                    self.host.name
                ),
                surface,
            );
        }
        if !ended.is_empty() {
            self.tabs.retain(|tab| !ended.contains(&tab.id));
            if self.active.is_some_and(|id| ended.contains(&id)) {
                self.active = self.tabs.first().map(|tab| tab.id);
                self.view.invalidate();
                redraw = true;
            }
            if self.tabs.is_empty() {
                return Next::Close;
            }
        }
        if redraw {
            surface.request_redraw();
        }
        Next::Open
    }

    fn show_failure(&mut self, what: &str, detail: &str, surface: &mut dyn Surface) {
        eprintln!("neno: {what}: {detail}");
        self.view.set_notice(&format!("{what}:\n\n{detail}"));
        self.view.invalidate();
        surface.request_redraw();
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

/// A window being closed: its Sessions are detaching.
#[derive(Debug)]
pub struct Closing {
    done: Arc<AtomicBool>,
}

impl Closing {
    /// Whether every Session has detached (or given up waiting).
    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }
}
