//! The list picker: an optional search field above a list of items in
//! groups. The command palette, the host picker, the Theme picker and the
//! new-tab menu (without the search field) are all this widget. It doesn't
//! search by itself: on [`PickerOutcome::QueryChanged`] the Client runs its
//! search (`neno_commands::search`, say) and calls
//! [`ListPicker::set_items`] with the hits.

use neno_commands::{Modifiers, NamedKey, PaletteKey};

use super::input::KeyInput;
use super::text_field::{FieldOutcome, TextField};

/// One entry in the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PickerItem {
    /// The main text.
    pub title: String,
    /// Right-aligned secondary text: a command's key, the reason it is
    /// disabled, a Session's state.
    pub detail: Option<String>,
    /// Items with a group get a header row when the group changes.
    pub group: Option<String>,
    /// Byte offsets into `title` of the characters the query matched,
    /// drawn in bold.
    pub marked: Vec<usize>,
    /// A disabled item is shown dimmed and can't be accepted.
    pub disabled: bool,
    /// Shows the Alert marker (a detached Session that raised an Alert).
    pub alert: bool,
}

impl PickerItem {
    /// An enabled item.
    pub fn new(title: impl Into<String>) -> PickerItem {
        PickerItem {
            title: title.into(),
            ..PickerItem::default()
        }
    }

    /// The same item with right-aligned secondary text.
    pub fn with_detail(mut self, detail: impl Into<String>) -> PickerItem {
        self.detail = Some(detail.into());
        self
    }

    /// The same item in a group.
    pub fn in_group(mut self, group: impl Into<String>) -> PickerItem {
        self.group = Some(group.into());
        self
    }

    /// The same item with matched characters (byte offsets into the
    /// title, as `neno_commands::Hit::positions` gives them).
    pub fn with_marked(mut self, marked: Vec<usize>) -> PickerItem {
        self.marked = marked;
        self
    }

    /// The same item, disabled or not.
    pub fn disabled(mut self, disabled: bool) -> PickerItem {
        self.disabled = disabled;
        self
    }

    /// The same item with or without the Alert marker.
    pub fn with_alert(mut self, alert: bool) -> PickerItem {
        self.alert = alert;
        self
    }
}

/// One row of the list as drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerRow {
    /// A group's header.
    Header(String),
    /// An item, by index.
    Item(usize),
}

/// What a key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerOutcome {
    /// Nothing for the Client to do (the picker may have changed).
    None,
    /// The search text changed: search again and call `set_items`.
    QueryChanged,
    /// The selection moved to this item (the Theme picker previews it).
    Selected(usize),
    /// Enter (or a click) on an enabled item.
    Accepted(usize),
    /// Enter with no items: the search field's text is the value (a text
    /// value step such as Rename).
    Submitted,
    /// Escape (or a click outside): close, or go back a step.
    Cancelled,
}

/// The list picker's state.
#[derive(Debug)]
pub struct ListPicker {
    search: Option<TextField>,
    prompt: Option<String>,
    empty_text: String,
    items: Vec<PickerItem>,
    selected: Option<usize>,
    /// The first visible row.
    scroll: usize,
    max_rows: usize,
    pub(crate) hovered: Option<usize>,
}

impl ListPicker {
    /// The rows shown at most before the list scrolls.
    pub const DEFAULT_ROWS: usize = 10;

    /// A picker with a search field showing `placeholder` while empty.
    pub fn with_search(placeholder: impl Into<String>) -> ListPicker {
        ListPicker {
            search: Some(TextField::new().with_placeholder(placeholder)),
            ..ListPicker::menu()
        }
    }

    /// A menu: a list without a search field.
    pub fn menu() -> ListPicker {
        ListPicker {
            search: None,
            prompt: None,
            empty_text: "No matches".to_owned(),
            items: Vec::new(),
            selected: None,
            scroll: 0,
            max_rows: ListPicker::DEFAULT_ROWS,
            hovered: None,
        }
    }

    /// The same picker with a prompt line above the search field (a value
    /// step's question: "Theme…", "Remote path").
    pub fn with_prompt(mut self, prompt: impl Into<String>) -> ListPicker {
        self.prompt = Some(prompt.into());
        self
    }

    /// The prompt line.
    pub fn prompt(&self) -> Option<&str> {
        self.prompt.as_deref()
    }

    /// Whether there is a search field.
    pub fn has_search(&self) -> bool {
        self.search.is_some()
    }

    /// The search field.
    pub fn search(&self) -> Option<&TextField> {
        self.search.as_ref()
    }

    /// The search field, to prefill it (Rename fills in the current name).
    pub fn search_mut(&mut self) -> Option<&mut TextField> {
        self.search.as_mut()
    }

    /// The search text ("" for a menu).
    pub fn query(&self) -> &str {
        self.search.as_ref().map_or("", TextField::text)
    }

    /// The text shown when a search found nothing (an empty list under a
    /// non-empty query).
    pub fn empty_text(&self) -> &str {
        &self.empty_text
    }

    /// Changes the text shown when nothing matches.
    pub fn set_empty_text(&mut self, text: impl Into<String>) {
        self.empty_text = text.into();
    }

    /// The items.
    pub fn items(&self) -> &[PickerItem] {
        &self.items
    }

    /// Replaces the items and selects the first.
    pub fn set_items(&mut self, items: Vec<PickerItem>) {
        self.items = items;
        self.selected = (!self.items.is_empty()).then_some(0);
        self.scroll = 0;
        self.hovered = None;
    }

    /// The selected item.
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Selects an item (the current Theme, when the Theme picker opens)
    /// and scrolls it into view.
    pub fn set_selected(&mut self, index: usize) {
        if index < self.items.len() {
            self.selected = Some(index);
            self.scroll_to_selected();
        }
    }

    /// The most rows shown at once (headers count).
    pub fn max_rows(&self) -> usize {
        self.max_rows
    }

    /// Sets the most rows shown at once (at least one).
    pub fn set_max_rows(&mut self, rows: usize) {
        self.max_rows = rows.max(1);
        self.scroll_to_selected();
    }

    /// The rows in view, top to bottom.
    pub fn visible_rows(&self) -> Vec<PickerRow> {
        let rows = self.rows();
        let start = self.scroll.min(rows.len());
        rows[start..(start + self.max_rows).min(rows.len())].to_vec()
    }

    /// Scrolls the list by `rows` (positive: towards the end) without
    /// moving the selection.
    pub fn scroll_rows(&mut self, rows: isize) {
        let total = self.rows().len();
        let max = total.saturating_sub(self.max_rows);
        self.scroll = (self.scroll as isize + rows).clamp(0, max as isize) as usize;
    }

    /// Handles a key: the palette keys first (Up/Down, Ctrl+P/Ctrl+N,
    /// Shift+Tab/Tab, Enter, Esc), then Page Up/Down, then the search
    /// field's own keys (a menu uses Home and End instead).
    pub fn key(&mut self, input: &KeyInput) -> PickerOutcome {
        if let Some(event) = &input.event
            && let Some(key) = PaletteKey::from_event(event)
        {
            return self.navigate(key);
        }
        match input.named() {
            Some((Modifiers::NONE, NamedKey::PageDown)) => {
                return self.page(1);
            }
            Some((Modifiers::NONE, NamedKey::PageUp)) => {
                return self.page(-1);
            }
            Some((Modifiers::NONE, NamedKey::Home)) if self.search.is_none() => {
                return self.select(0);
            }
            Some((Modifiers::NONE, NamedKey::End)) if self.search.is_none() => {
                return self.select(self.items.len().saturating_sub(1));
            }
            _ => {}
        }
        match self.search.as_mut().map(|field| field.key(input)) {
            Some(FieldOutcome::Edited) => PickerOutcome::QueryChanged,
            _ => PickerOutcome::None,
        }
    }

    /// Applies one of the palette's own keys, as `KeyBindings::route`
    /// reports them.
    pub fn navigate(&mut self, key: PaletteKey) -> PickerOutcome {
        let n = self.items.len();
        match key {
            PaletteKey::Next | PaletteKey::Previous => {
                let Some(at) = self.selected else {
                    return PickerOutcome::None;
                };
                let next = if key == PaletteKey::Next {
                    (at + 1) % n
                } else {
                    (at + n - 1) % n
                };
                self.select(next)
            }
            PaletteKey::Accept => match self.selected {
                Some(i) => self.accept(i),
                None if self.search.is_some() => PickerOutcome::Submitted,
                None => PickerOutcome::None,
            },
            PaletteKey::Back => PickerOutcome::Cancelled,
        }
    }

    /// Accepts item `index` (a click): [`PickerOutcome::Accepted`] unless
    /// it is disabled.
    pub fn accept(&mut self, index: usize) -> PickerOutcome {
        match self.items.get(index) {
            Some(item) if !item.disabled => {
                self.selected = Some(index);
                PickerOutcome::Accepted(index)
            }
            _ => PickerOutcome::None,
        }
    }

    /// Inserts committed text (an IME commit or a paste) into the search
    /// field. `false` for a menu.
    pub fn insert_text(&mut self, text: &str) -> bool {
        match self.search.as_mut() {
            Some(field) => {
                field.insert_text(text);
                true
            }
            None => false,
        }
    }

    /// Shows the IME's composition in the search field. `false` for a
    /// menu.
    pub fn set_preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) -> bool {
        match self.search.as_mut() {
            Some(field) => {
                field.set_preedit(text, cursor);
                true
            }
            None => false,
        }
    }

    fn page(&mut self, direction: isize) -> PickerOutcome {
        let Some(at) = self.selected else {
            return PickerOutcome::None;
        };
        let step = self.max_rows.saturating_sub(1).max(1) as isize;
        let last = self.items.len() as isize - 1;
        let to = (at as isize + direction * step).clamp(0, last) as usize;
        self.select(to)
    }

    fn select(&mut self, index: usize) -> PickerOutcome {
        if index >= self.items.len() || self.selected == Some(index) {
            return PickerOutcome::None;
        }
        self.selected = Some(index);
        self.scroll_to_selected();
        PickerOutcome::Selected(index)
    }

    /// Every row: items, with a header before each change of group.
    pub(crate) fn rows(&self) -> Vec<PickerRow> {
        let mut rows = Vec::with_capacity(self.items.len());
        let mut group: Option<&str> = None;
        for (i, item) in self.items.iter().enumerate() {
            if let Some(g) = item.group.as_deref()
                && group != Some(g)
            {
                rows.push(PickerRow::Header(g.to_owned()));
            }
            group = item.group.as_deref();
            rows.push(PickerRow::Item(i));
        }
        rows
    }

    pub(crate) fn scroll(&self) -> usize {
        self.scroll
    }

    fn scroll_to_selected(&mut self) {
        let Some(selected) = self.selected else {
            return;
        };
        let rows = self.rows();
        let Some(row) = rows.iter().position(|r| *r == PickerRow::Item(selected)) else {
            return;
        };
        // Show a group's header with its first item.
        let top = if row > 0 && matches!(rows[row - 1], PickerRow::Header(_)) {
            row - 1
        } else {
            row
        };
        if top < self.scroll {
            self.scroll = top;
        } else if row >= self.scroll + self.max_rows {
            self.scroll = row + 1 - self.max_rows;
        }
    }
}
