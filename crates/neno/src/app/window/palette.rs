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
//! A command with a value step (Rename session; later Upload…, Download…,
//! Theme…, Open recipe…) continues in the same box: its step replaces the
//! results ([`super::value_step`]), Enter gives the command the value and
//! Esc goes back to the results. Run by its key, the command opens the box
//! at its step, and Esc closes it. A command's ticket serves its step by
//! adding the command to [`serves_step`] and arms to `step_form` (what it
//! starts with), `step_confirmed` (what the value does) and, for a list
//! that previews, `step_moved` and `step_left` (undo the preview). A
//! command that asks a second question opens its next step from
//! `step_confirmed` ([`Window::show_step`]) and takes Esc there back
//! to its first step in `step_back` (the Theme picker does both).

use neno_client_core::bridge::{SessionState, SessionSummary};
use neno_client_core::config::Host;

use neno_commands::{Candidate, CommandId, Context, ItemKey, ItemKind, ValueStep, ids, search};
use neno_render::ui::{ListPicker, PickerItem, PickerOutcome, PickerPlacement};

use super::super::core::Message;
use super::super::surface::Surface;
use super::tabs::session_title;
use super::value_step::{Step, StepForm, StepOutcome};
use super::{Next, Window, WindowRequest};

/// Whether the Client asks for this command's value in the palette's box.
/// Commands with a value step whose ticket isn't built yet run as before.
pub(super) fn serves_step(id: &CommandId) -> bool {
    matches!(
        id.as_str(),
        ids::SESSION_RENAME
            | ids::RECIPE_CHOOSE
            | ids::THEME_CHOOSE
            | ids::TRANSFER_UPLOAD
            | ids::TRANSFER_DOWNLOAD
    )
}

/// Upload…'s second step: the file to upload.
const UPLOAD_FILE: &str = "File to upload (on this computer)";

/// The search field's placeholder.
const PLACEHOLDER: &str = "Search commands";
/// The groups' headers.
const COMMANDS: &str = "Commands";
const TABS: &str = "Tabs";
const SESSIONS: &str = "Sessions";
const HOSTS: &str = "Hosts";

/// A Host the palette offers ([`Window::set_hosts`]).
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
    /// The value step shown instead of the results.
    step: Option<Step>,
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

impl Window {
    /// Opens the palette over the window, or closes it if it is open (its
    /// key pressed again).
    pub(super) fn toggle_palette(&mut self, surface: &mut dyn Surface) {
        if self.palette.is_some() {
            self.close_palette(surface);
            return;
        }
        // It replaces any other dialog or menu.
        self.set_dialog_aside();
        self.menu = None;
        self.host_picker = None;
        self.show_results("", None, surface);
    }

    /// Opens the box on its results for `query`, `highlight`'s row
    /// highlighted if it is there.
    fn show_results(
        &mut self,
        query: &str,
        highlight: Option<&ItemKey>,
        surface: &mut dyn Surface,
    ) {
        self.palettes += 1;
        let mut picker = ListPicker::with_search(PLACEHOLDER);
        if let Some(field) = picker.search_mut() {
            field.set_text(query);
        }
        self.palette = Some(Palette {
            number: self.palettes,
            query: query.to_owned(),
            context: self.command_context(),
            // Nothing searched yet: `sync_palette` fills the results.
            entries: Vec::new(),
            rows: Vec::new(),
            sessions: None,
            listing: false,
            step: None,
        });
        self.view.ui_mut().open_picker(picker, PickerPlacement::Top);
        self.sync_palette(surface);
        let row = highlight.and_then(|key| {
            let palette = self.palette.as_ref()?;
            palette.rows.iter().position(|(k, _)| k == key)
        });
        if let (Some(row), Some(picker)) = (row, self.view.ui_mut().picker_mut()) {
            picker.set_selected(row);
        }
        surface.request_redraw();
    }

    /// Asks for `id`'s value in the box, in place of the results (whose
    /// query was `back_to`), or opened at the step by the command's key.
    pub(super) fn open_step(
        &mut self,
        id: CommandId,
        back_to: Option<String>,
        surface: &mut dyn Surface,
    ) {
        let Some(value_step) = self
            .commands
            .registry()
            .get(id.as_str())
            .and_then(|command| command.value_step().cloned())
        else {
            return;
        };
        if id.as_str() == ids::TRANSFER_UPLOAD {
            self.transfers.upload_to = None;
        }
        let Some((prompt, form)) = self.step_form(&id, &value_step) else {
            return;
        };
        self.set_dialog_aside();
        self.menu = None;
        let (step, picker) = Step::new(id, prompt, form, back_to, self.active);
        self.show_step(step, picker, surface);
    }

    /// Shows `step` in the box, in place of what it showed.
    pub(super) fn show_step(&mut self, step: Step, picker: ListPicker, surface: &mut dyn Surface) {
        let context = self.command_context();
        self.palette = Some(Palette {
            number: self.palettes,
            query: String::new(),
            context,
            entries: Vec::new(),
            rows: Vec::new(),
            sessions: None,
            // A step lists no Sessions.
            listing: true,
            step: Some(step),
        });
        self.view.ui_mut().open_picker(picker, PickerPlacement::Top);
        surface.request_redraw();
    }

    /// What `id`'s step asks and starts with, if the Client serves it now.
    fn step_form(&mut self, id: &CommandId, step: &ValueStep) -> Option<(String, StepForm)> {
        match (id.as_str(), step) {
            (ids::SESSION_RENAME, ValueStep::Text { prompt, .. }) => Some((
                prompt.clone(),
                StepForm::Text {
                    initial: step.initial_text(&self.command_context()),
                },
            )),
            (ids::THEME_CHOOSE, ValueStep::List { .. }) => Some(self.theme_step_form()),
            (ids::RECIPE_CHOOSE, ValueStep::List { .. }) => Some((
                "Open recipe".to_owned(),
                StepForm::List {
                    items: self.recipes.clone(),
                    current: None,
                    preview: false,
                },
            )),
            // A path on the Host, starting at the shell's directory.
            (ids::TRANSFER_UPLOAD | ids::TRANSFER_DOWNLOAD, ValueStep::Text { prompt, .. }) => {
                Some((
                    prompt.clone(),
                    StepForm::Text {
                        initial: self.upload_prefill(),
                    },
                ))
            }
            _ => None,
        }
    }

    /// Gives the step's command its value. The error, for the user, keeps
    /// the step open.
    fn step_confirmed(
        &mut self,
        step: &Step,
        value: &str,
        surface: &mut dyn Surface,
    ) -> Result<(), String> {
        match step.command.as_str() {
            ids::THEME_CHOOSE => self.theme_confirmed(step, value, surface),
            ids::SESSION_RENAME => match step.tab {
                Some(tab) => self.rename_session(tab, value),
                None => Err("There is no Tab to rename.".to_owned()),
            },
            ids::RECIPE_CHOOSE => {
                if self.recipes.iter().any(|item| item.value == value) {
                    self.request_recipe(value);
                    Ok(())
                } else {
                    Err(format!("There is no Recipe called {value}."))
                }
            }
            ids::TRANSFER_DOWNLOAD => self.download_from_palette(value),
            // Where on the Host, then which file: the second step
            // replaces the first.
            ids::TRANSFER_UPLOAD if self.transfers.upload_to.is_none() => {
                self.upload_destination_chosen(value)?;
                let (next, picker) = Step::new(
                    step.command.clone(),
                    UPLOAD_FILE,
                    StepForm::Text {
                        initial: "~/".to_owned(),
                    },
                    None,
                    step.tab,
                );
                self.show_step(next, picker, surface);
                Ok(())
            }
            ids::TRANSFER_UPLOAD => self.upload_file_chosen(value),
            _ => Ok(()),
        }
    }

    /// The highlight of a previewing list step moved to `value`.
    fn step_moved(&mut self, step: &Step, value: &str, surface: &mut dyn Surface) {
        if step.command.as_str() == ids::THEME_CHOOSE {
            self.theme_moved(value, surface);
        }
    }

    /// The step was left without a value (Esc, or the box closed): undo
    /// what its moves did.
    fn step_left(&mut self, step: &Step, surface: &mut dyn Surface) {
        match step.command.as_str() {
            ids::THEME_CHOOSE => self.theme_left(surface),
            ids::TRANSFER_UPLOAD => self.transfers.upload_to = None,
            _ => {}
        }
    }

    /// Esc in a command's second step: whether the command went back to
    /// its first step itself.
    fn step_back(&mut self, step: &Step, surface: &mut dyn Surface) -> bool {
        step.command.as_str() == ids::THEME_CHOOSE && self.theme_back(step, surface)
    }

    /// What the step's user did.
    fn step_outcome(
        &mut self,
        mut step: Step,
        outcome: PickerOutcome,
        surface: &mut dyn Surface,
    ) -> Next {
        let result = match self.view.ui().picker() {
            Some(picker) => step.outcome(outcome, picker),
            None => StepOutcome::Back,
        };
        match result {
            StepOutcome::None => self.keep_step(step),
            StepOutcome::Moved(value) => {
                self.step_moved(&step, &value, surface);
                self.keep_step(step);
            }
            StepOutcome::Confirmed(value) => match self.step_confirmed(&step, &value, surface) {
                // The command asks its next question in the box.
                Ok(()) if self.palette.as_ref().is_some_and(|p| p.step.is_some()) => {}
                Ok(()) => self.close_palette(surface),
                Err(error) => {
                    if let Some(picker) = self.view.ui_mut().picker_mut() {
                        step.set_error(Some(error), picker);
                    }
                    self.keep_step(step);
                    surface.request_redraw();
                }
            },
            StepOutcome::Back => {
                if self.step_back(&step, surface) {
                    return Next::Open;
                }
                self.step_left(&step, surface);
                match &step.back_to {
                    Some(query) => {
                        let key = ItemKey::command(step.command.as_str());
                        self.show_results(query, Some(&key), surface);
                    }
                    None => self.close_palette(surface),
                }
            }
        }
        Next::Open
    }

    fn keep_step(&mut self, step: Step) {
        if let Some(palette) = &mut self.palette {
            palette.step = Some(step);
        }
    }

    /// What the palette's user did.
    pub(super) fn palette_outcome(
        &mut self,
        outcome: PickerOutcome,
        surface: &mut dyn Surface,
    ) -> Next {
        if let Some(step) = self.palette.as_mut().and_then(|p| p.step.take()) {
            return self.step_outcome(step, outcome, surface);
        }
        match outcome {
            PickerOutcome::Accepted(index) => {
                let Some(((key, row), query)) = self.palette.as_ref().and_then(|palette| {
                    Some((palette.rows.get(index)?.clone(), palette.query.clone()))
                }) else {
                    return Next::Open;
                };
                self.close_palette(surface);
                self.recent.record(key);
                match row {
                    Row::Command(id) => {
                        let has_step = self
                            .commands
                            .registry()
                            .get(id.as_str())
                            .is_some_and(|command| command.value_step().is_some());
                        // `run_command` checks it can run: it may not, now.
                        let next = self.run_command(&id, surface);
                        if has_step
                            && serves_step(&id)
                            && let Some(step) = self.palette.as_mut().and_then(|p| p.step.as_mut())
                        {
                            // Esc in the step goes back to these results.
                            step.back_to = Some(query);
                        }
                        return next;
                    }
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
                self.current().display_name()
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
        if palette.step.is_some() {
            self.sync_step(surface);
            return;
        }
        if !palette.listing
            && let Some(link) = self.current().link()
        {
            let (inbox, number) = (self.inbox.clone(), palette.number);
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

    /// A list step searches again after typing; a step whose Tab went
    /// closes.
    fn sync_step(&mut self, surface: &mut dyn Surface) {
        let Some(mut step) = self.palette.as_mut().and_then(|p| p.step.take()) else {
            return;
        };
        if let Some(tab) = step.tab
            && !self.tabs.iter().any(|t| t.id == tab)
        {
            self.keep_step(step);
            self.close_palette(surface);
            return;
        }
        let outcome = match self.view.ui_mut().picker_mut() {
            Some(picker) if step.is_list() => step.sync(picker),
            _ => StepOutcome::None,
        };
        if let StepOutcome::Moved(value) = outcome {
            self.step_moved(&step, &value, surface);
            surface.request_redraw();
        }
        self.keep_step(step);
    }

    /// Closes the box; a step in it is left without a value.
    pub(super) fn close_palette(&mut self, surface: &mut dyn Surface) {
        if let Some(palette) = self.palette.take() {
            if let Some(step) = &palette.step {
                self.step_left(step, surface);
            }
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

        let current = self.current().clone();
        let host = current.name();
        for tab in self.tabs.iter().filter(|tab| Some(tab.id) != self.active) {
            let label = tab.label();
            let host = tab.connection().name();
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

        if let (true, Some(sessions)) = (current.reached(), sessions) {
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
            let shown = other.host.display_name();
            let mut candidate = Candidate::new(ItemKey::new(ItemKind::Host, name), shown.as_str());
            if other.host.is_local() {
                // `local` finds it too.
                candidate = candidate.with_text(name);
            }
            let mut item = PickerItem::new(shown.as_str()).in_group(HOSTS);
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
