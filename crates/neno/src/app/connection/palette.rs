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
//! candidates in `palette_results`.
//!
//! A command with a value step (Rename session; later Upload…, Download…,
//! Theme…, Open recipe…) continues in the same box: its step replaces the
//! results ([`super::value_step`]), Enter gives the command the value and
//! Esc goes back to the results. Run by its key, the command opens the box
//! at its step, and Esc closes it. A command's ticket serves its step by
//! adding the command to [`serves_step`] and arms to `step_form` (what it
//! starts with), `step_confirmed` (what the value does) and, for a list
//! that previews, `step_moved` and `step_left` (undo the preview).

use neno_commands::{CommandId, Context, ItemKey, ValueStep, ids, search};
use neno_render::ui::{ListPicker, PickerItem, PickerOutcome, PickerPlacement};

use super::super::surface::Surface;
use super::value_step::{Step, StepForm, StepOutcome};
use super::{Connection, Next};

/// Whether the Client asks for this command's value in the palette's box.
/// Commands with a value step whose ticket isn't built yet run as before.
pub(super) fn serves_step(id: &CommandId) -> bool {
    matches!(
        id.as_str(),
        ids::SESSION_RENAME | ids::RECIPE_CHOOSE | ids::TRANSFER_UPLOAD | ids::TRANSFER_DOWNLOAD
    )
}

/// Upload…'s second step: the file to upload.
const UPLOAD_FILE: &str = "File to upload (on this computer)";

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
    /// The value step shown instead of the results.
    step: Option<Step>,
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
        self.show_results("", None, surface);
    }

    /// Opens the box on its results for `query`, `highlight`'s row
    /// highlighted if it is there.
    fn show_results(
        &mut self,
        query: &str,
        highlight: Option<&CommandId>,
        surface: &mut dyn Surface,
    ) {
        let (items, rows) = self.palette_results(query);
        let mut picker = ListPicker::with_search(PLACEHOLDER);
        if let Some(field) = picker.search_mut() {
            field.set_text(query);
        }
        set_results(&mut picker, items);
        if let Some(row) = highlight.and_then(|id| rows.iter().position(|r| r == id)) {
            picker.set_selected(row);
        }
        self.palette = Some(Palette {
            query: query.to_owned(),
            context: self.command_context(),
            rows,
            step: None,
        });
        self.view.ui_mut().open_picker(picker, PickerPlacement::Top);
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
        self.renaming = None;
        self.menu = None;
        let (step, picker) = Step::new(id, prompt, form, back_to, self.active);
        let context = self.command_context();
        self.palette = Some(Palette {
            query: String::new(),
            context,
            rows: Vec::new(),
            step: Some(step),
        });
        self.view.ui_mut().open_picker(picker, PickerPlacement::Top);
        surface.request_redraw();
    }

    /// What `id`'s step asks and starts with, if the Client serves it now.
    fn step_form(&self, id: &CommandId, step: &ValueStep) -> Option<(String, StepForm)> {
        match (id.as_str(), step) {
            (ids::SESSION_RENAME, ValueStep::Text { prompt, .. }) => Some((
                prompt.clone(),
                StepForm::Text {
                    initial: step.initial_text(&self.command_context()),
                },
            )),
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
    fn step_confirmed(&mut self, step: &Step, value: &str) -> Result<(), String> {
        match step.command.as_str() {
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
                if let Some(palette) = &mut self.palette {
                    palette.step = Some(next);
                }
                self.view.ui_mut().open_picker(picker, PickerPlacement::Top);
                Ok(())
            }
            ids::TRANSFER_UPLOAD => self.upload_file_chosen(value),
            _ => Ok(()),
        }
    }

    /// The highlight of a previewing list step moved to `value`.
    fn step_moved(&mut self, step: &Step, value: &str, surface: &mut dyn Surface) {
        // The Theme picker (themes 06) previews the Theme here.
        let _ = (step, value, surface);
    }

    /// The step was left without a value (Esc, or the box closed): undo
    /// what its moves did.
    fn step_left(&mut self, step: &Step, surface: &mut dyn Surface) {
        // The Theme picker (themes 06) puts the old Theme back here.
        let _ = surface;
        if step.command.as_str() == ids::TRANSFER_UPLOAD {
            self.transfers.upload_to = None;
        }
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
            StepOutcome::Confirmed(value) => match self.step_confirmed(&step, &value) {
                // Unless the command asks for another value.
                Ok(()) if self.palette.as_ref().is_some_and(|p| p.step.is_some()) => {
                    surface.request_redraw();
                }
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
                self.step_left(&step, surface);
                match &step.back_to {
                    Some(query) => self.show_results(query, Some(&step.command), surface),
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
                let Some((id, query)) = self.palette.as_ref().and_then(|palette| {
                    Some((palette.rows.get(index)?.clone(), palette.query.clone()))
                }) else {
                    return Next::Open;
                };
                self.recent.record(ItemKey::command(id.as_str()));
                let has_step = self
                    .commands
                    .registry()
                    .get(id.as_str())
                    .is_some_and(|command| command.value_step().is_some());
                if has_step && serves_step(&id) {
                    // `run_command` checks it can run: it may not, now.
                    self.close_palette(surface);
                    let next = self.run_command(&id, surface);
                    if let Some(step) = self.palette.as_mut().and_then(|p| p.step.as_mut()) {
                        step.back_to = Some(query);
                    }
                    return next;
                }
                self.close_palette(surface);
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
        if palette.step.is_some() {
            self.sync_step(surface);
            return;
        }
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
            step: None,
        });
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
