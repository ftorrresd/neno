//! The command palette (ADR 0016): a search box over the window, opened
//! by `palette.open` (Ctrl+Shift+P by default). It lists the commands
//! that apply to the window now, each with its first bound key, and those
//! that need the Host disabled while it isn't connected. Typing
//! fuzzy-searches them, recently run ones first (the recent list is the
//! Client's, kept in the Workspace state file). Enter runs the
//! highlighted command through `run_command`, Esc closes the palette and
//! the Tab has the keys again. While it is open no key reaches the
//! terminal: the widget kit's picker takes them
//! ([`neno_render::ui::WindowUi::key`]).
//!
//! Adding results (Tabs, Sessions, Hosts: command-palette 03) means more
//! candidates in `palette_results`; a command with a value step
//! (command-palette 04) continues in the same box instead of running at
//! once in `palette_outcome`.

use neno_commands::{CommandId, Context, ItemKey, ids, search};
use neno_render::ui::{ListPicker, PickerItem, PickerOutcome, PickerPlacement};

use super::super::surface::Surface;
use super::{Connection, Next};

/// The search field's placeholder.
const PLACEHOLDER: &str = "Search commands";
/// The header of the commands' group.
const COMMANDS: &str = "Commands";

/// The open palette.
pub(super) struct Palette {
    /// The query its results are for.
    query: String,
    /// The window state its results are for.
    context: Context,
    /// The command each row runs, in row order.
    rows: Vec<CommandId>,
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
        self.dialog = None;
        self.menu = None;
        let (items, rows) = self.palette_results("");
        let mut picker = ListPicker::with_search(PLACEHOLDER);
        set_results(&mut picker, items);
        self.palette = Some(Palette {
            query: String::new(),
            context: self.command_context(),
            rows,
        });
        self.view.ui_mut().open_picker(picker, PickerPlacement::Top);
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
                let Some(id) = self
                    .palette
                    .as_ref()
                    .and_then(|palette| palette.rows.get(index).cloned())
                else {
                    return Next::Open;
                };
                self.close_palette(surface);
                self.recent.record(ItemKey::command(id.as_str()));
                self.run_command(&id, surface)
            }
            PickerOutcome::Cancelled => {
                self.close_palette(surface);
                Next::Open
            }
            // The query is read after every event (`sync_palette`).
            _ => Next::Open,
        }
    }

    /// Searches again if the query or the window's state changed since
    /// the palette's results were made: after typing, an input method's
    /// commit or a paste, the Host connecting, a Tab opening or closing.
    pub(super) fn sync_palette(&mut self, surface: &mut dyn Surface) {
        let Some(palette) = &self.palette else {
            return;
        };
        let Some(query) = self.view.ui().picker().map(|p| p.query().to_owned()) else {
            // Something else closed it.
            self.palette = None;
            return;
        };
        let context = self.command_context();
        if query == palette.query && context == palette.context {
            return;
        }
        let (items, rows) = self.palette_results(&query);
        if let Some(picker) = self.view.ui_mut().picker_mut() {
            set_results(picker, items);
        }
        self.palette = Some(Palette {
            query,
            context,
            rows,
        });
        surface.request_redraw();
    }

    fn close_palette(&mut self, surface: &mut dyn Surface) {
        if self.palette.take().is_some() {
            self.view.ui_mut().close_overlay();
            surface.request_redraw();
        }
    }

    /// The palette's rows for `query`, and the command each runs: the
    /// commands that apply now (the palette's own command aside), best
    /// match first, recent ones ahead of similar matches.
    fn palette_results(&self, query: &str) -> (Vec<PickerItem>, Vec<CommandId>) {
        let context = self.command_context();
        let commands: Vec<_> = self
            .commands
            .registry()
            .palette_commands(&context, self.commands.bindings())
            .into_iter()
            .filter(|command| command.id.as_str() != ids::PALETTE_OPEN)
            .collect();
        let candidates: Vec<_> = commands.iter().map(|c| c.candidate()).collect();
        let hits = search(query, &candidates, &self.recent.items());
        hits.into_iter()
            .map(|hit| {
                let command = &commands[hit.index];
                let detail = match (&command.disabled, &command.key) {
                    (Some(reason), _) => Some(reason.to_string()),
                    (None, Some(key)) => Some(key.to_string()),
                    (None, None) => None,
                };
                let mut item = PickerItem::new(command.title.as_str())
                    .in_group(COMMANDS)
                    .with_marked(hit.positions)
                    .disabled(command.disabled.is_some());
                if let Some(detail) = detail {
                    item = item.with_detail(detail);
                }
                (item, command.id.clone())
            })
            .unzip()
    }
}

/// Shows `items`, the first one that can run selected.
fn set_results(picker: &mut ListPicker, items: Vec<PickerItem>) {
    let first = items.iter().position(|item| !item.disabled);
    picker.set_items(items);
    if let Some(first) = first {
        picker.set_selected(first);
    }
}
