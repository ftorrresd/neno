//! The list picker behind the command palette, the host picker, the Theme
//! picker and the new-tab menu, driven by synthetic keys.

use neno_commands::{Key, Modifiers, NamedKey, PaletteKey};
use neno_render::ui::{KeyInput, ListPicker, PickerItem, PickerOutcome, PickerRow};

fn named(key: NamedKey) -> KeyInput {
    KeyInput::key(Modifiers::NONE, Key::Named(key))
}

fn ctrl(c: char) -> KeyInput {
    KeyInput::key(Modifiers::CTRL, Key::Char(c))
}

fn items(n: usize) -> Vec<PickerItem> {
    (0..n)
        .map(|i| PickerItem::new(format!("item {i}")))
        .collect()
}

fn palette() -> ListPicker {
    let mut picker = ListPicker::with_search("Search commands");
    picker.set_items(vec![
        PickerItem::new("New tab")
            .with_detail("Ctrl+Shift+T")
            .in_group("Commands"),
        PickerItem::new("Rename session")
            .with_detail("Host not connected")
            .disabled(true)
            .in_group("Commands"),
        PickerItem::new("Theme…").in_group("Commands"),
        PickerItem::new("build").in_group("Tabs"),
    ]);
    picker
}

#[test]
fn typing_edits_the_query_and_says_so() {
    let mut picker = palette();
    assert_eq!(
        picker.key(&KeyInput::typed('r')),
        PickerOutcome::QueryChanged
    );
    assert_eq!(
        picker.key(&KeyInput::typed('e')),
        PickerOutcome::QueryChanged
    );
    assert_eq!(picker.query(), "re");
    assert_eq!(picker.key(&named(NamedKey::Left)), PickerOutcome::None);
    assert_eq!(
        picker.key(&named(NamedKey::Backspace)),
        PickerOutcome::QueryChanged
    );
    assert_eq!(picker.query(), "e");
    assert!(picker.insert_text("n"));
    assert_eq!(picker.query(), "ne");
}

#[test]
fn the_palette_keys_move_the_selection_and_wrap_around() {
    let mut picker = palette();
    assert_eq!(picker.selected(), Some(0));
    assert_eq!(
        picker.key(&named(NamedKey::Down)),
        PickerOutcome::Selected(1)
    );
    assert_eq!(picker.key(&ctrl('n')), PickerOutcome::Selected(2));
    assert_eq!(
        picker.key(&named(NamedKey::Tab)),
        PickerOutcome::Selected(3)
    );
    assert_eq!(
        picker.key(&named(NamedKey::Down)),
        PickerOutcome::Selected(0)
    );
    assert_eq!(picker.key(&named(NamedKey::Up)), PickerOutcome::Selected(3));
    assert_eq!(picker.key(&ctrl('p')), PickerOutcome::Selected(2));
    let shift_tab = KeyInput::key(Modifiers::SHIFT, Key::Named(NamedKey::Tab));
    assert_eq!(picker.key(&shift_tab), PickerOutcome::Selected(1));
    // The same moves when key routing already classified the key.
    assert_eq!(
        picker.navigate(PaletteKey::Next),
        PickerOutcome::Selected(2)
    );
    assert_eq!(
        picker.navigate(PaletteKey::Previous),
        PickerOutcome::Selected(1)
    );
}

#[test]
fn enter_accepts_the_selected_item_unless_it_is_disabled() {
    let mut picker = palette();
    assert_eq!(
        picker.key(&named(NamedKey::Enter)),
        PickerOutcome::Accepted(0)
    );
    picker.set_selected(1);
    assert_eq!(picker.key(&named(NamedKey::Enter)), PickerOutcome::None);
    assert_eq!(picker.navigate(PaletteKey::Accept), PickerOutcome::None);
    picker.set_selected(3);
    assert_eq!(
        picker.navigate(PaletteKey::Accept),
        PickerOutcome::Accepted(3)
    );
}

#[test]
fn escape_cancels() {
    let mut picker = palette();
    assert_eq!(
        picker.key(&named(NamedKey::Escape)),
        PickerOutcome::Cancelled
    );
    assert_eq!(picker.navigate(PaletteKey::Back), PickerOutcome::Cancelled);
}

#[test]
fn new_items_select_the_first_one_and_an_empty_list_submits_the_text() {
    let mut picker = palette();
    picker.set_selected(3);
    picker.set_items(items(2));
    assert_eq!(picker.selected(), Some(0));
    picker.set_items(Vec::new());
    assert_eq!(picker.selected(), None);
    assert_eq!(picker.key(&named(NamedKey::Down)), PickerOutcome::None);
    // A value step with only a text field: Enter submits what was typed.
    picker.insert_text("/var/log/syslog");
    assert_eq!(
        picker.key(&named(NamedKey::Enter)),
        PickerOutcome::Submitted
    );
    assert_eq!(picker.query(), "/var/log/syslog");
}

#[test]
fn the_selected_item_stays_in_view() {
    let mut picker = ListPicker::with_search("");
    picker.set_max_rows(10);
    picker.set_items(items(30));
    for _ in 0..12 {
        picker.key(&named(NamedKey::Down));
    }
    let rows = picker.visible_rows();
    assert_eq!(rows.len(), 10);
    assert!(rows.contains(&PickerRow::Item(12)), "{rows:?}");
    assert_eq!(rows.last(), Some(&PickerRow::Item(12)));
    // Page Down moves a page and stops at the end.
    assert_eq!(
        picker.key(&named(NamedKey::PageDown)),
        PickerOutcome::Selected(21)
    );
    assert_eq!(
        picker.key(&named(NamedKey::PageDown)),
        PickerOutcome::Selected(29)
    );
    assert_eq!(picker.key(&named(NamedKey::PageDown)), PickerOutcome::None);
    assert_eq!(
        picker.key(&named(NamedKey::PageUp)),
        PickerOutcome::Selected(20)
    );
    // Wrapping to the top shows the top.
    picker.set_selected(29);
    picker.key(&named(NamedKey::Down));
    assert_eq!(picker.visible_rows()[0], PickerRow::Item(0));
    // The wheel scrolls without moving the selection.
    picker.scroll_rows(5);
    assert_eq!(picker.visible_rows()[0], PickerRow::Item(5));
    assert_eq!(picker.selected(), Some(0));
}

#[test]
fn groups_get_a_header_row_when_the_group_changes() {
    let picker = palette();
    assert_eq!(
        picker.visible_rows(),
        [
            PickerRow::Header("Commands".to_owned()),
            PickerRow::Item(0),
            PickerRow::Item(1),
            PickerRow::Item(2),
            PickerRow::Header("Tabs".to_owned()),
            PickerRow::Item(3),
        ]
    );
}

#[test]
fn a_menu_has_no_search_field_and_ignores_typing() {
    let mut menu = ListPicker::menu();
    menu.set_items(vec![
        PickerItem::new("build (detached)").with_alert(true),
        PickerItem::new("logs (interrupted)"),
        PickerItem::new("New session"),
    ]);
    assert!(!menu.has_search());
    assert_eq!(menu.key(&KeyInput::typed('x')), PickerOutcome::None);
    assert!(!menu.insert_text("x"));
    assert_eq!(menu.key(&named(NamedKey::End)), PickerOutcome::Selected(2));
    assert_eq!(menu.key(&named(NamedKey::Home)), PickerOutcome::Selected(0));
    assert_eq!(
        menu.key(&named(NamedKey::Enter)),
        PickerOutcome::Accepted(0)
    );
}

#[test]
fn a_prompt_and_a_preselected_item_suit_the_theme_picker() {
    let mut picker = ListPicker::with_search("Theme").with_prompt("Theme…");
    picker.set_items(items(5));
    picker.set_selected(3);
    assert_eq!(picker.prompt(), Some("Theme…"));
    assert_eq!(picker.selected(), Some(3));
    // Moving reports each item, which the Theme picker previews.
    assert_eq!(
        picker.key(&named(NamedKey::Down)),
        PickerOutcome::Selected(4)
    );
}
