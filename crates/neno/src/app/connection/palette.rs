//! The command palette (ADR 0016): a search box over the window, opened
//! by `palette.open` (Ctrl+Shift+P by default). It lists, grouped in this
//! order:
//!
//! - the commands that apply to the window now, each with its first bound
//!   key, and those that need the Host disabled while it isn't connected;
//! - the window's other Tabs (matched on their name or the terminal title
//!   their program set): choosing one switches to it;
//! - the Host's detached and Interrupted Sessions no Tab shows, listed
//!   when the palette opens (matched on their name): choosing one attaches
//!   it in a new Tab, Recovering an Interrupted one;
//! - the other Hosts the app knows (matched on their name or address):
//!   choosing one opens or focuses its window
//!   ([`super::WindowRequest::OpenHost`]).
//!
//! Typing fuzzy-searches them, recently chosen ones first (the recent list
//! is the Client's, kept in the Workspace state file). Enter runs the
//! highlighted item, Esc closes the palette and the Tab has the keys
//! again. While it is open no key reaches the terminal: the widget kit's
//! picker takes them ([`neno_render::ui::WindowUi::key`]).
//!
//! A command with a value step (command-palette 04) continues in the same
//! box instead of running at once in `palette_outcome`.

use neno_client_core::bridge::{SessionState, SessionSummary};
use neno_client_core::config::Host;

use neno_commands::{Candidate, CommandId, Context, ItemKey, ItemKind, ids, search};
use neno_render::ui::{ListPicker, PickerItem, PickerOutcome, PickerPlacement};

use super::super::core::Message;
use super::super::surface::Surface;
use super::tabs::session_title;
use super::{Connection, Link, Next, WindowRequest};

/// The search field's placeholder.
const PLACEHOLDER: &str = "Search commands";
/// The groups' headers.
const COMMANDS: &str = "Commands";
const TABS: &str = "Tabs";
const SESSIONS: &str = "Sessions";
const HOSTS: &str = "Hosts";

/// A Host the palette offers ([`Connection::set_hosts`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteHost {
    pub host: Host,
    /// It has a window: choosing it brings that forward.
    pub open: bool,
}

impl PaletteHost {
    pub fn new(host: Host, open: bool) -> PaletteHost {
        PaletteHost { host, open }
    }
}

/// The open palette.
pub(super) struct Palette {
    /// Which palette this is (a Session list for an older one is dropped).
    number: u64,
    /// The query its results are for.
    query: String,
    /// The window state its results are for.
    context: Context,
    /// What it searched.
    entries: Vec<Entry>,
    /// What each row does, in row order.
    rows: Vec<(ItemKey, Row)>,
    /// The Host's Sessions; `None` until they are listed.
    sessions: Option<Vec<SessionSummary>>,
    /// Whether the Sessions were asked for.
    listing: bool,
}

/// What choosing a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    /// Runs the command.
    Command(CommandId),
    /// Switches to the Tab.
    Tab(u64),
    /// Attaches the Session in a new Tab.
    Session {
        session_id: String,
        name: Option<String>,
    },
    /// Opens or focuses the Host's window.
    Host(Host),
}

/// Something the palette can find: what it is matched on, its row before
/// marking the matched letters, and what choosing it does.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    candidate: Candidate,
    item: PickerItem,
    row: Row,
}

impl Connection {
    /// Opens the palette over the window, or closes it if it is open (its
    /// key pressed again).
    pub(super) fn toggle_palette(&mut self, surface: &mut dyn Surface) {
        if self.palette.is_some() {
            self.close_palette(surface);
            return;
        }
        // It replaces any other dialog or menu.
        self.renaming = None;
        self.menu = None;
        self.palettes += 1;
        self.palette = Some(Palette {
            number: self.palettes,
            query: String::new(),
            context: self.command_context(),
            entries: Vec::new(),
            rows: Vec::new(),
            sessions: None,
            listing: false,
        });
        self.view
            .ui_mut()
            .open_picker(ListPicker::with_search(PLACEHOLDER), PickerPlacement::Top);
        self.sync_palette(surface);
        surface.request_redraw();
    }

    /// What the palette's user did.
    pub(super) fn palette_outcome(
        &mut self,
        outcome: PickerOutcome,
        surface: &mut dyn Surface,
    ) -> Next {
        match outcome {
            PickerOutcome::Accepted(index) => {
                let Some((key, row)) = self
                    .palette
                    .as_ref()
                    .and_then(|palette| palette.rows.get(index).cloned())
                else {
                    return Next::Open;
                };
                self.close_palette(surface);
                self.recent.record(key);
                match row {
                    Row::Command(id) => return self.run_command(&id, surface),
                    Row::Tab(id) => {
                        if self.tabs.iter().any(|tab| tab.id == id) {
                            self.activate(id, surface);
                        }
                    }
                    Row::Session { session_id, name } => {
                        self.attach_in_new_tab(session_id, name, surface);
                    }
                    Row::Host(host) => self.requests.push(WindowRequest::OpenHost(host)),
                }
                Next::Open
            }
            PickerOutcome::Cancelled => {
                self.close_palette(surface);
                Next::Open
            }
            // The query is read after every event (`sync_palette`).
            _ => Next::Open,
        }
    }

    /// The Host's Sessions came, for the palette opened `number`th.
    pub(super) fn palette_listed(
        &mut self,
        number: u64,
        result: Result<Vec<SessionSummary>, String>,
    ) {
        let Some(palette) = self.palette.as_mut().filter(|p| p.number == number) else {
            return;
        };
        match result {
            Ok(sessions) => palette.sessions = Some(sessions),
            // The palette just offers no Sessions.
            Err(error) => eprintln!(
                "neno: {}: cannot list the Sessions: {error}",
                self.host.name
            ),
        }
    }

    /// Searches again if the query or what there is to find changed since
    /// the palette's results were made: after typing, an input method's
    /// commit or a paste, the Host connecting, a Tab opening, closing or
    /// changing its title, the Host's Sessions being listed. The
    /// highlighted row stays highlighted if it is still there.
    pub(super) fn sync_palette(&mut self, surface: &mut dyn Surface) {
        let Some(palette) = &self.palette else {
            return;
        };
        let Some(query) = self.view.ui().picker().map(|p| p.query().to_owned()) else {
            // Something else closed it.
            self.palette = None;
            return;
        };
        if !palette.listing
            && let Link::Connected(link) = &self.link
        {
            let (link, inbox, number) = (link.clone(), self.inbox.clone(), palette.number);
            self.core.runtime.spawn(async move {
                let result = link.list_sessions().await;
                inbox.post(Message::PaletteSessions {
                    palette: number,
                    result,
                });
            });
            if let Some(palette) = &mut self.palette {
                palette.listing = true;
            }
        }
        let Some(palette) = &self.palette else {
            return;
        };
        let context = self.command_context();
        let entries = self.palette_entries(palette.sessions.as_deref());
        if query == palette.query && context == palette.context && entries == palette.entries {
            return;
        }
        let highlighted = self
            .view
            .ui()
            .picker()
            .and_then(|picker| picker.selected())
            .and_then(|index| palette.rows.get(index))
            .map(|(key, _)| key.clone());
        let (items, rows) = self.palette_results(&query, &entries);
        let keep = highlighted
            .filter(|_| query == palette.query)
            .and_then(|key| rows.iter().position(|(k, _)| *k == key));
        if let Some(picker) = self.view.ui_mut().picker_mut() {
            set_results(picker, items, keep);
        }
        if let Some(palette) = &mut self.palette {
            palette.query = query;
            palette.context = context;
            palette.entries = entries;
            palette.rows = rows;
        }
        surface.request_redraw();
    }

    fn close_palette(&mut self, surface: &mut dyn Surface) {
        if self.palette.take().is_some() {
            self.view.ui_mut().close_overlay();
            surface.request_redraw();
        }
    }

    /// Everything the palette can find now, by kind: the commands that
    /// apply (the palette's own command aside), the other Tabs, the
    /// Host's detached and Interrupted Sessions (once listed, while it is
    /// connected), and the other Hosts.
    fn palette_entries(&self, sessions: Option<&[SessionSummary]>) -> Vec<Entry> {
        let context = self.command_context();
        let mut entries: Vec<Entry> = self
            .commands
            .registry()
            .palette_commands(&context, self.commands.bindings())
            .into_iter()
            .filter(|command| command.id.as_str() != ids::PALETTE_OPEN)
            .map(|command| {
                let detail = match (&command.disabled, &command.key) {
                    (Some(reason), _) => Some(reason.to_string()),
                    (None, Some(key)) => Some(key.to_string()),
                    (None, None) => None,
                };
                let mut item = PickerItem::new(command.title.as_str())
                    .in_group(COMMANDS)
                    .disabled(command.disabled.is_some());
                if let Some(detail) = detail {
                    item = item.with_detail(detail);
                }
                Entry {
                    candidate: command.candidate(),
                    item,
                    row: Row::Command(command.id),
                }
            })
            .collect();

        let host = &self.host.name;
        for tab in self.tabs.iter().filter(|tab| Some(tab.id) != self.active) {
            let label = tab.label();
            let key = match tab.session_id() {
                Some(session) => format!("{host}/{session}"),
                None => format!("{host}/tab-{}", tab.id),
            };
            let mut candidate = Candidate::new(ItemKey::new(ItemKind::Tab, key), label.as_str());
            let mut item = PickerItem::new(label.as_str())
                .in_group(TABS)
                .with_alert(tab.alert);
            // A named Tab also matches on its terminal title, shown beside it.
            if let Some(title) = tab.title().filter(|title| *title != label) {
                candidate = candidate.with_text(title);
                item = item.with_detail(title);
            }
            entries.push(Entry {
                candidate,
                item,
                row: Row::Tab(tab.id),
            });
        }

        if let (Link::Connected(_), Some(sessions)) = (&self.link, sessions) {
            for session in self.detached_sessions(sessions) {
                let title = session_title(session);
                let key = ItemKey::new(ItemKind::Session, format!("{host}/{}", session.session_id));
                let detail = if session.state == SessionState::Interrupted {
                    "interrupted"
                } else {
                    "detached"
                };
                entries.push(Entry {
                    candidate: Candidate::new(key, title.as_str()),
                    item: PickerItem::new(title)
                        .in_group(SESSIONS)
                        .with_detail(detail)
                        .with_alert(!session.alerts.is_empty()),
                    row: Row::Session {
                        session_id: session.session_id.clone(),
                        name: session.name.clone(),
                    },
                });
            }
        }

        for other in self.hosts.iter().filter(|other| other.host.name != *host) {
            let name = other.host.name.as_str();
            let mut candidate = Candidate::new(ItemKey::new(ItemKind::Host, name), name);
            let mut item = PickerItem::new(name).in_group(HOSTS);
            let address = other.host.address.as_deref().filter(|a| *a != name);
            if let Some(address) = address {
                candidate = candidate.with_text(address);
            }
            if other.open {
                item = item.with_detail("open");
            } else if let Some(address) = address {
                item = item.with_detail(address);
            }
            entries.push(Entry {
                candidate,
                item,
                row: Row::Host(other.host.clone()),
            });
        }
        entries
    }

    /// The palette's rows for `query`, and what each does: grouped by
    /// kind, best match first, recent ones ahead of similar matches.
    fn palette_results(
        &self,
        query: &str,
        entries: &[Entry],
    ) -> (Vec<PickerItem>, Vec<(ItemKey, Row)>) {
        let candidates: Vec<Candidate> = entries.iter().map(|e| e.candidate.clone()).collect();
        let hits = search(query, &candidates, &self.recent.items());
        hits.into_iter()
            .map(|hit| {
                let entry = &entries[hit.index];
                // Only letters of the shown title are marked.
                let marked = if hit.text == 0 {
                    hit.positions
                } else {
                    Vec::new()
                };
                let item = entry.item.clone().with_marked(marked);
                (item, (entry.candidate.key().clone(), entry.row.clone()))
            })
            .unzip()
    }
}

/// Shows `items`, row `keep` highlighted, else the first one that can run.
fn set_results(picker: &mut ListPicker, items: Vec<PickerItem>, keep: Option<usize>) {
    let first = keep.or_else(|| items.iter().position(|item| !item.disabled));
    picker.set_items(items);
    if let Some(first) = first {
        picker.set_selected(first);
    }
}
