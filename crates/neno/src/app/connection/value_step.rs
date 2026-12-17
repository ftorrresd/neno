//! A command's value step: the second step in the palette's box, which
//! asks for the value a command needs (ADR 0016). It replaces the result
//! list in the same box, as a text field (a new name, a remote path) or as
//! a list to pick from (Themes, Recipes), fuzzy-searched by what is typed.
//! Enter confirms the value, Esc goes back one step.
//!
//! [`Step`] is the step's state, apart from the window: it makes the
//! picker the box shows and turns what the picker reports into a
//! [`StepOutcome`]. The Connection does the rest by command ID: what a
//! step starts with (`palette.rs`'s `open_step`), what moving through a
//! list does (`step_moved`: the Theme picker's preview), what going back
//! undoes (`step_left`) and what the value does (`step_confirmed`).

use neno_commands::{Candidate, CommandId, ItemKey, ItemKind, RecentItems, search};
use neno_render::ui::{ListPicker, PickerItem, PickerOutcome};

/// One value a list step offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StepItem {
    /// What the list shows and what typing matches.
    pub title: String,
    /// What choosing it gives the command.
    pub value: String,
    /// Shown on the right, dimmed.
    pub detail: Option<String>,
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "list steps come with the Theme and Recipe pickers"
    )
)]
impl StepItem {
    pub fn new(title: impl Into<String>, value: impl Into<String>) -> StepItem {
        StepItem {
            title: title.into(),
            value: value.into(),
            detail: None,
        }
    }
}

/// What a step asks with.
pub(super) enum StepForm {
    /// A text field starting with `initial`.
    Text { initial: String },
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "list steps come with the Theme and Recipe pickers"
        )
    )]
    /// A list of `items`, `current` highlighted. With `preview`, every
    /// move of the highlight reports the item ([`StepOutcome::Moved`]).
    List {
        items: Vec<StepItem>,
        current: Option<String>,
        preview: bool,
    },
}

/// What the step's user did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StepOutcome {
    None,
    /// The highlight moved to this value (a list step with preview).
    Moved(String),
    /// Enter: the value (a text step's text as typed).
    Confirmed(String),
    /// Esc: leave the step.
    Back,
}

/// The open value step.
pub(super) struct Step {
    /// The command it asks for.
    pub command: CommandId,
    /// The palette's query to go back to; `None` when the step was opened
    /// without the results (by the command's key), so Esc closes the box.
    pub back_to: Option<String>,
    /// The Tab the command was run in.
    pub tab: Option<u64>,
    prompt: String,
    error: Option<String>,
    form: Form,
}

enum Form {
    Text,
    List {
        items: Vec<StepItem>,
        preview: bool,
        /// The query the shown rows are for.
        query: String,
        /// The item each row shows.
        rows: Vec<usize>,
        /// The highlighted item.
        highlighted: Option<usize>,
    },
}

impl Step {
    /// A step for `command` asking `prompt`, and the picker that shows it.
    pub fn new(
        command: CommandId,
        prompt: impl Into<String>,
        form: StepForm,
        back_to: Option<String>,
        tab: Option<u64>,
    ) -> (Step, ListPicker) {
        let prompt = prompt.into();
        let mut picker = ListPicker::with_search(prompt.as_str()).with_prompt(prompt.as_str());
        picker.set_empty_text("");
        let form = match form {
            StepForm::Text { initial } => {
                if let Some(field) = picker.search_mut() {
                    field.set_text(&initial);
                }
                Form::Text
            }
            StepForm::List {
                items,
                current,
                preview,
            } => {
                picker.set_empty_text("No matches");
                let highlighted = current
                    .and_then(|value| items.iter().position(|item| item.value == value))
                    .or((!items.is_empty()).then_some(0));
                let mut form = Form::List {
                    items,
                    preview,
                    query: String::new(),
                    rows: Vec::new(),
                    highlighted,
                };
                form.show(&mut picker);
                form
            }
        };
        let step = Step {
            command,
            back_to,
            tab,
            prompt,
            error: None,
            form,
        };
        (step, picker)
    }

    /// Whether it asks with a list.
    pub fn is_list(&self) -> bool {
        matches!(self.form, Form::List { .. })
    }

    /// What a key or click on the step's picker did.
    pub fn outcome(&mut self, outcome: PickerOutcome, picker: &ListPicker) -> StepOutcome {
        match (&mut self.form, outcome) {
            (_, PickerOutcome::Cancelled) => StepOutcome::Back,
            (Form::Text, PickerOutcome::Submitted) => {
                StepOutcome::Confirmed(picker.query().to_owned())
            }
            (
                Form::List {
                    items,
                    rows,
                    highlighted,
                    ..
                },
                PickerOutcome::Accepted(row),
            ) => match rows.get(row) {
                Some(&item) => {
                    *highlighted = Some(item);
                    StepOutcome::Confirmed(items[item].value.clone())
                }
                None => StepOutcome::None,
            },
            (
                Form::List {
                    items,
                    rows,
                    highlighted,
                    preview,
                    ..
                },
                PickerOutcome::Selected(row),
            ) => match rows.get(row) {
                Some(&item) if *highlighted != Some(item) => {
                    *highlighted = Some(item);
                    if *preview {
                        StepOutcome::Moved(items[item].value.clone())
                    } else {
                        StepOutcome::None
                    }
                }
                _ => StepOutcome::None,
            },
            _ => StepOutcome::None,
        }
    }

    /// Searches a list step's items again if the query changed since its
    /// rows were made (typing, an input method's commit, a paste). The
    /// highlight stays on its item while that still matches, else it goes
    /// to the best match, which is a move.
    pub fn sync(&mut self, picker: &mut ListPicker) -> StepOutcome {
        let (preview, before) = match &mut self.form {
            Form::List {
                query,
                preview,
                highlighted,
                ..
            } => {
                if picker.query() == query {
                    return StepOutcome::None;
                }
                *query = picker.query().to_owned();
                (*preview, *highlighted)
            }
            Form::Text => return StepOutcome::None,
        };
        self.form.show(picker);
        match &self.form {
            Form::List {
                items,
                highlighted: Some(now),
                ..
            } if preview && before != Some(*now) => StepOutcome::Moved(items[*now].value.clone()),
            _ => StepOutcome::None,
        }
    }

    /// Shows why the value can't be used, keeping the step open. The
    /// prompt line says it, after the question.
    pub fn set_error(&mut self, error: Option<String>, picker: &mut ListPicker) {
        self.error = error;
        let prompt = match &self.error {
            Some(error) => format!("{} — {error}", self.prompt),
            None => self.prompt.clone(),
        };
        picker.set_prompt(prompt);
    }
}

impl Form {
    /// Fills the picker with the items matching the query, the highlighted
    /// one selected if it still matches, else the best match.
    fn show(&mut self, picker: &mut ListPicker) {
        let Form::List {
            items,
            query,
            rows,
            highlighted,
            ..
        } = self
        else {
            return;
        };
        let candidates: Vec<Candidate> = items
            .iter()
            .map(|item| Candidate::new(ItemKey::new(ItemKind::Command, &item.value), &item.title))
            .collect();
        let hits = search(query, &candidates, &RecentItems::new());
        let mut shown = Vec::with_capacity(hits.len());
        let mut rows_now = Vec::with_capacity(hits.len());
        for hit in hits {
            let item = &items[hit.index];
            let mut row = PickerItem::new(item.title.as_str()).with_marked(hit.positions);
            if let Some(detail) = &item.detail {
                row = row.with_detail(detail.as_str());
            }
            shown.push(row);
            rows_now.push(hit.index);
        }
        let selected = highlighted
            .and_then(|item| rows_now.iter().position(|&i| i == item))
            .or((!rows_now.is_empty()).then_some(0));
        *highlighted = selected.map(|row| rows_now[row]).or(*highlighted);
        *rows = rows_now;
        picker.set_items(shown);
        if let Some(selected) = selected {
            picker.set_selected(selected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neno_commands::PaletteKey;

    fn themes() -> StepForm {
        StepForm::List {
            items: vec![
                StepItem::new("Catppuccin Latte", "catppuccin-latte"),
                StepItem::new("Dracula", "dracula"),
                StepItem::new("Nord", "nord"),
            ],
            current: Some("dracula".to_owned()),
            preview: true,
        }
    }

    fn titles(picker: &ListPicker) -> Vec<&str> {
        picker.items().iter().map(|i| i.title.as_str()).collect()
    }

    fn step(form: StepForm) -> (Step, ListPicker) {
        Step::new(
            CommandId::new("theme.choose").unwrap(),
            "Theme",
            form,
            Some("th".into()),
            None,
        )
    }

    #[test]
    fn a_list_step_reports_every_move_of_the_highlight() {
        let (mut step, mut picker) = step(themes());
        assert_eq!(picker.prompt(), Some("Theme"));
        assert_eq!(titles(&picker), ["Catppuccin Latte", "Dracula", "Nord"]);
        assert_eq!(picker.selected(), Some(1), "the current value");

        let moved = picker.navigate(PaletteKey::Next);
        assert_eq!(
            step.outcome(moved, &picker),
            StepOutcome::Moved("nord".into())
        );
        let moved = picker.navigate(PaletteKey::Next);
        assert_eq!(
            step.outcome(moved, &picker),
            StepOutcome::Moved("catppuccin-latte".into())
        );
        let accepted = picker.navigate(PaletteKey::Accept);
        assert_eq!(
            step.outcome(accepted, &picker),
            StepOutcome::Confirmed("catppuccin-latte".into())
        );
        let back = picker.navigate(PaletteKey::Back);
        assert_eq!(step.outcome(back, &picker), StepOutcome::Back);
    }

    #[test]
    fn typing_in_a_list_step_filters_it_and_moves_to_the_best_match() {
        let (mut step, mut picker) = step(themes());
        picker.insert_text("nrd");
        assert_eq!(step.sync(&mut picker), StepOutcome::Moved("nord".into()));
        assert_eq!(titles(&picker), ["Nord"]);
        // Same query: nothing to do.
        assert_eq!(step.sync(&mut picker), StepOutcome::None);
        // Nothing matches: no move, and the last highlight stays.
        picker.insert_text("zzz");
        assert_eq!(step.sync(&mut picker), StepOutcome::None);
        assert!(picker.items().is_empty());
    }

    #[test]
    fn a_list_step_without_preview_reports_only_the_choice() {
        let (mut step, mut picker) = step(StepForm::List {
            items: vec![StepItem::new("a", "1"), StepItem::new("b", "2")],
            current: None,
            preview: false,
        });
        assert_eq!(picker.selected(), Some(0));
        let moved = picker.navigate(PaletteKey::Next);
        assert_eq!(step.outcome(moved, &picker), StepOutcome::None);
        let accepted = picker.navigate(PaletteKey::Accept);
        assert_eq!(
            step.outcome(accepted, &picker),
            StepOutcome::Confirmed("2".into())
        );
    }

    #[test]
    fn a_text_step_starts_with_its_text_and_enter_confirms_what_is_typed() {
        let (mut step, mut picker) = step(StepForm::Text {
            initial: "build".into(),
        });
        assert!(!step.is_list());
        assert_eq!(picker.query(), "build");
        picker.insert_text("-2");
        assert_eq!(step.sync(&mut picker), StepOutcome::None);
        let enter = picker.navigate(PaletteKey::Accept);
        assert_eq!(
            step.outcome(enter, &picker),
            StepOutcome::Confirmed("build-2".into())
        );
        step.set_error(Some("Too long.".into()), &mut picker);
        assert_eq!(picker.prompt(), Some("Theme — Too long."));
        assert_eq!(picker.query(), "build-2", "the field keeps its text");
    }
}
