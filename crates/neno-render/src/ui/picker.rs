//! The list picker: an optional search field above a list of items in
//! groups. The command palette, the host picker, the Theme picker and the
//! new-tab menu (without the search field) are all this widget. It doesn't
//! search by itself: on [`PickerOutcome::QueryChanged`] the Client runs its
//! search (`neno_commands::search`, say) and calls
//! [`ListPicker::set_items`] with the hits.

use neno_commands::{Modifiers, NamedKey, PaletteKey};

use crate::frame::{Frame, Rect};

use super::colours::WidgetColours;
use super::input::KeyInput;
use super::metrics::{line, px};
use super::paint::{self, Corners, TextStyle, UiPainter};
use super::parts::{alert_dot, centre, text_field};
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

    /// Changes the prompt line (a value step saying why its value can't
    /// be used).
    pub fn set_prompt(&mut self, prompt: impl Into<String>) {
        self.prompt = Some(prompt.into());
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

/// Where a picker opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerPlacement {
    /// Centred near the top of the area: the command palette and the
    /// host picker.
    Top,
    /// A menu dropping down below a button (the new-tab menu).
    Below(Rect),
}

/// What is at a point of a picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerHit {
    /// The search field.
    Search,
    /// An item, by index.
    Item(usize),
    /// Elsewhere on the picker.
    Inside,
    /// Outside the picker.
    Outside,
}

/// Where a picker's parts are, in physical pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerLayout {
    rect: Rect,
    prompt: Option<Rect>,
    search: Option<Rect>,
    rows: Vec<(PickerRow, Rect)>,
    empty: Option<Rect>,
    scrollbar: Option<Rect>,
}

impl PickerLayout {
    /// The picker's box.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// The search field's box (where the IME's candidate window goes).
    pub fn search(&self) -> Option<Rect> {
        self.search
    }

    /// The visible rows and their boxes.
    pub fn rows(&self) -> &[(PickerRow, Rect)] {
        &self.rows
    }

    /// What is at `(x, y)`.
    pub fn hit(&self, x: f64, y: f64) -> PickerHit {
        if !self.rect.contains(x, y) {
            return PickerHit::Outside;
        }
        if self.search.is_some_and(|r| r.contains(x, y)) {
            return PickerHit::Search;
        }
        for (row, rect) in &self.rows {
            if let PickerRow::Item(i) = row
                && rect.contains(x, y)
            {
                return PickerHit::Item(*i);
            }
        }
        PickerHit::Inside
    }
}

impl ListPicker {
    /// The item under the pointer, drawn highlighted.
    pub fn set_hovered(&mut self, item: Option<usize>) {
        self.hovered = item;
    }

    /// Lays the picker out in `area` (the window below the title bar).
    pub fn layout(
        &self,
        painter: &mut UiPainter,
        area: Rect,
        placement: PickerPlacement,
    ) -> PickerLayout {
        let scale = painter.scale();
        let p = |lp: f64| px(lp, scale);
        let line = painter.line_height();
        let margin = p(16.0);
        let width = match placement {
            PickerPlacement::Top => p(600.0),
            PickerPlacement::Below(_) => p(300.0),
        }
        .min(area.width.saturating_sub(2 * margin).max(p(120.0)));
        let pad = p(8.0);
        let inner = width.saturating_sub(2 * pad);
        let row_h = p(28.0);
        let header_h = p(26.0);

        let visible = self.visible_rows();
        let show_empty =
            self.items.is_empty() && !self.query().is_empty() && !self.empty_text.is_empty();
        let mut height = 2 * pad;
        if self.prompt.is_some() {
            height += line + p(8.0);
        }
        if self.search.is_some() {
            height += p(34.0);
            if !visible.is_empty() || show_empty {
                height += p(6.0);
            }
        }
        for row in &visible {
            height += match row {
                PickerRow::Header(_) => header_h,
                PickerRow::Item(_) => row_h,
            };
        }
        if show_empty {
            height += row_h;
        }
        let (x, y) = match placement {
            PickerPlacement::Top => (
                area.x + area.width.saturating_sub(width) / 2,
                area.y + p(10.0),
            ),
            PickerPlacement::Below(anchor) => {
                let right = area.x + area.width;
                let x = anchor
                    .x
                    .min(right.saturating_sub(width + p(4.0)))
                    .max(area.x);
                (x, anchor.y + anchor.height + p(2.0))
            }
        };
        let height = height.min((area.y + area.height).saturating_sub(y));
        let rect = Rect::new(x, y, width, height);

        let left = x + pad;
        let mut top = y + pad;
        let prompt = self.prompt.as_ref().map(|_| {
            let r = Rect::new(left + p(2.0), top, inner, line);
            top += line + p(8.0);
            r
        });
        let search = self.search.as_ref().map(|_| {
            let r = Rect::new(left, top, inner, p(34.0));
            top += p(34.0) + p(6.0);
            r
        });
        let list_top = top;
        let mut rows = Vec::with_capacity(visible.len());
        for row in visible {
            let h = match row {
                PickerRow::Header(_) => header_h,
                PickerRow::Item(_) => row_h,
            };
            rows.push((row, Rect::new(left, top, inner, h)));
            top += h;
        }
        let empty = show_empty.then(|| Rect::new(left, top, inner, row_h));
        let total = self.rows().len();
        let scrollbar = (total > self.max_rows && !rows.is_empty()).then(|| {
            let track = top - list_top;
            let thumb = (u64::from(track) * self.max_rows as u64 / total as u64) as u32;
            let offset = (u64::from(track) * self.scroll() as u64 / total as u64) as u32;
            Rect::new(
                x + width - pad / 2 - p(3.0),
                list_top + offset,
                p(3.0),
                thumb.max(p(12.0)),
            )
        });
        PickerLayout {
            rect,
            prompt,
            search,
            rows,
            empty,
            scrollbar,
        }
    }

    /// Draws the picker.
    pub fn draw(
        &self,
        painter: &mut UiPainter,
        frame: &mut Frame,
        layout: &PickerLayout,
        c: &WidgetColours,
    ) {
        let scale = painter.scale();
        let p = |lp: f64| px(lp, scale);
        let clip = layout
            .rect
            .intersect(Rect::new(0, 0, frame.width(), frame.height()));
        let radius = p(10.0);
        paint::round_rect(frame, layout.rect, radius, Corners::All, c.dialog, clip);
        paint::round_rect_outline(
            frame,
            layout.rect,
            radius,
            line(scale),
            c.dialog_border,
            clip,
        );
        if let (Some(rect), Some(prompt)) = (layout.prompt, &self.prompt) {
            painter.text_in(frame, rect, prompt, TextStyle::plain(c.dialog_dim), clip);
        }
        if let (Some(rect), Some(field)) = (layout.search, &self.search) {
            text_field(painter, frame, rect, field, true, c, clip);
        }
        let dots = self.items.iter().any(|i| i.alert);
        for (row, rect) in &layout.rows {
            match row {
                PickerRow::Header(group) => {
                    let r = Rect::new(
                        rect.x + p(10.0),
                        rect.y + p(4.0),
                        rect.width.saturating_sub(p(20.0)),
                        rect.height - p(4.0),
                    );
                    painter.text_in(frame, r, group, TextStyle::bold(c.dialog_dim), clip);
                }
                PickerRow::Item(i) => {
                    self.draw_item(painter, frame, *i, *rect, dots, c, clip);
                }
            }
        }
        if let Some(rect) = layout.empty {
            let r = Rect::new(
                rect.x + p(10.0),
                rect.y,
                rect.width.saturating_sub(p(20.0)),
                rect.height,
            );
            painter.text_in(
                frame,
                r,
                &self.empty_text,
                TextStyle::plain(c.dialog_dim),
                clip,
            );
        }
        if let Some(bar) = layout.scrollbar {
            paint::round_rect(
                frame,
                bar,
                bar.width / 2,
                Corners::All,
                c.dialog_border,
                clip,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_item(
        &self,
        painter: &mut UiPainter,
        frame: &mut Frame,
        index: usize,
        rect: Rect,
        dots: bool,
        c: &WidgetColours,
        clip: Rect,
    ) {
        let scale = painter.scale();
        let p = |lp: f64| px(lp, scale);
        let item = &self.items[index];
        let selected = self.selected == Some(index);
        if selected {
            paint::round_rect(frame, rect, p(5.0), Corners::All, c.selection, clip);
            // A bar on the left, so the selection shows even in Themes whose
            // selection colour is close to the dialog's.
            let bar = Rect::new(
                rect.x,
                rect.y + p(6.0),
                p(3.0),
                rect.height.saturating_sub(p(12.0)),
            );
            paint::round_rect(
                frame,
                bar,
                bar.width / 2,
                Corners::All,
                c.selection_text,
                clip,
            );
        } else if self.hovered == Some(index) {
            paint::round_rect(frame, rect, p(5.0), Corners::All, c.hover, clip);
        }
        let (text, dim) = if selected {
            (c.selection_text, c.selection_dim)
        } else if self.hovered == Some(index) {
            (c.hover_text, c.hover_dim)
        } else {
            (c.dialog_text, c.dialog_dim)
        };
        let mut x = rect.x + p(10.0);
        if dots {
            if item.alert {
                let (_, cy) = centre(rect);
                alert_dot(painter, frame, x as f32 + 3.5 * scale as f32, cy, c, clip);
            }
            x += p(14.0);
        }
        let right = rect.x + rect.width - p(10.0);
        let mut title_end = right;
        if let Some(detail) = &item.detail {
            let w = painter.text_width(detail, false).min(rect.width / 2);
            let r = Rect::new(right - w, rect.y, w, rect.height);
            painter.text_in(frame, r, detail, TextStyle::plain(dim), clip);
            title_end = r.x.saturating_sub(p(16.0));
        }
        let style = TextStyle {
            color: if item.disabled { dim } else { text },
            bold: false,
            marked: &item.marked,
        };
        let r = Rect::new(x, rect.y, title_end.saturating_sub(x), rect.height);
        painter.text_in(frame, r, &item.title, style, clip);
    }
}
