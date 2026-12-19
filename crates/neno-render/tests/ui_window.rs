//! The window's input routing (Seam 2's glue): synthetic keys, text and
//! pointer events go into a `WindowUi`, and what comes out is what the
//! Client acts on: a command to run, bytes for the terminal, a window
//! operation for the platform layer, or a widget's outcome.

use std::time::Duration;

use neno_commands::{
    CommandId, Key, KeyBindings, KeyEvent, KeysTable, Modifiers, NamedKey, Registry, ids,
};
use neno_render::Fonts;
use neno_render::ui::{
    Banner, BannerKind, CursorShape, Dialog, DialogButton, DialogField, GroupId, ImeRequest,
    KeyInput, KeyResult, ListPicker, PickerItem, PickerOutcome, PickerPlacement, PointerButton,
    PointerEvent, PointerResult, ResizeDirection, TabGroup, TabItem, TextField, TextPurpose, Toast,
    UiAction, WindowUi,
};
use neno_theme::default_theme;

const W: u32 = 1000;
const H: u32 = 600;

fn window() -> WindowUi {
    let mut ui = WindowUi::new(Fonts::embedded(), 1.0, default_theme().chrome(), "devbox");
    ui.set_size(W, H);
    ui.title_bar_mut()
        .set_tabs(vec![TabItem::new(10, "build"), TabItem::new(11, "logs")]);
    ui.title_bar_mut().set_active(Some(10));
    ui
}

fn bindings() -> KeyBindings {
    KeyBindings::defaults(&Registry::builtin())
}

fn key(modifiers: Modifiers, key: Key) -> KeyInput {
    KeyInput::key(modifiers, key)
}

fn named(k: NamedKey) -> KeyInput {
    key(Modifiers::NONE, Key::Named(k))
}

fn ctrl_shift(c: char) -> KeyInput {
    key(Modifiers::CTRL | Modifiers::SHIFT, Key::Char(c))
}

fn command(id: &str) -> KeyResult {
    KeyResult::Command(CommandId::new(id).unwrap())
}

fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
}

fn press(ui: &mut WindowUi, x: f64, y: f64, t: u64) -> PointerResult {
    ui.pointer(PointerEvent::Pressed {
        x,
        y,
        button: PointerButton::Left,
        time: ms(t),
    })
}

fn release(ui: &mut WindowUi, x: f64, y: f64) -> PointerResult {
    ui.pointer(PointerEvent::Released {
        x,
        y,
        button: PointerButton::Left,
    })
}

fn click(ui: &mut WindowUi, x: f64, y: f64, t: u64) -> Vec<PointerResult> {
    vec![press(ui, x, y, t), release(ui, x, y)]
}

fn handled(action: UiAction) -> PointerResult {
    PointerResult::Handled(Some(action))
}

fn palette() -> ListPicker {
    let mut picker = ListPicker::with_search("Search");
    picker.set_items(vec![PickerItem::new("New tab"), PickerItem::new("Theme…")]);
    picker
}

fn password_dialog() -> Dialog {
    Dialog::new("Password for devbox")
        .with_field(DialogField::new("Password", TextField::secret()))
        .with_button(DialogButton::new("cancel", "Cancel").as_cancel())
        .with_button(DialogButton::new("log-in", "Log in").as_default())
}

// Keys --------------------------------------------------------------------

#[test]
fn with_nothing_open_bound_keys_run_commands_and_the_rest_reach_the_terminal() {
    let mut ui = window();
    let b = bindings();
    assert_eq!(ui.key(&KeyInput::typed('a'), &b), KeyResult::Terminal);
    let ctrl_p = key(Modifiers::CTRL, Key::Char('p'));
    assert_eq!(
        ui.key(&ctrl_p, &b),
        KeyResult::Terminal,
        "Ctrl+P is the shell's"
    );
    assert_eq!(ui.key(&ctrl_shift('t'), &b), command(ids::TAB_NEW));
    assert_eq!(ui.key(&ctrl_shift('p'), &b), command(ids::PALETTE_OPEN));

    // With the palette bound to Ctrl+P, Ctrl+P opens it.
    let registry = Registry::builtin();
    let mut rebound = KeyBindings::defaults(&registry);
    let table = KeysTable::new().bind(ids::PALETTE_OPEN, ["Ctrl+P"]);
    assert!(rebound.apply(&registry, &table).is_empty());
    assert_eq!(ui.key(&ctrl_p, &rebound), command(ids::PALETTE_OPEN));
    // Typed text and IME commits are the terminal's too.
    assert!(!ui.text("é"));
    assert!(!ui.preedit("に", None));
}

#[test]
fn nothing_typed_into_the_open_palette_reaches_the_terminal() {
    let mut ui = window();
    let b = bindings();
    ui.open_picker(palette(), PickerPlacement::Top);
    let picker = |r: PickerOutcome| KeyResult::Handled(Some(UiAction::Picker(r)));
    assert_eq!(
        ui.key(&KeyInput::typed('t'), &b),
        picker(PickerOutcome::QueryChanged)
    );
    for input in [
        key(Modifiers::CTRL, Key::Char('a')),
        key(Modifiers::ALT, Key::Char('x')),
        named(NamedKey::F(5)),
        named(NamedKey::Insert),
    ] {
        assert_eq!(ui.key(&input, &b), KeyResult::Handled(None), "{input:?}");
    }
    assert_eq!(
        ui.key(&named(NamedKey::Down), &b),
        picker(PickerOutcome::Selected(1))
    );
    assert_eq!(
        ui.key(&key(Modifiers::CTRL, Key::Char('p')), &b),
        picker(PickerOutcome::Selected(0))
    );
    // Bound commands still run while the palette is open.
    assert_eq!(ui.key(&ctrl_shift('t'), &b), command(ids::TAB_NEW));
    assert!(ui.text("日本"));
    assert_eq!(ui.picker().unwrap().query(), "t日本");
    assert_eq!(
        ui.key(&named(NamedKey::Enter), &b),
        picker(PickerOutcome::Accepted(0))
    );
    assert_eq!(
        ui.key(&named(NamedKey::Escape), &b),
        picker(PickerOutcome::Cancelled)
    );
    assert!(ui.close_overlay());
    assert_eq!(ui.key(&KeyInput::typed('t'), &b), KeyResult::Terminal);
}

#[test]
fn a_dialog_takes_every_key_but_paste() {
    let mut ui = window();
    let b = bindings();
    ui.open_dialog(password_dialog());
    assert_eq!(ui.key(&ctrl_shift('t'), &b), KeyResult::Handled(None));
    assert_eq!(ui.key(&ctrl_shift('p'), &b), KeyResult::Handled(None));
    assert_eq!(ui.key(&KeyInput::typed('x'), &b), KeyResult::Handled(None));
    assert_eq!(ui.key(&ctrl_shift('v'), &b), KeyResult::Paste);
    assert_eq!(
        ui.key(&key(Modifiers::CTRL, Key::Char('v')), &b),
        KeyResult::Paste
    );
    assert!(ui.text("yz"));
    assert_eq!(ui.dialog().unwrap().field_text(0), Some("xyz"));
    assert_eq!(
        ui.key(&named(NamedKey::Enter), &b),
        KeyResult::Handled(Some(UiAction::DialogPressed("log-in")))
    );
    assert_eq!(
        ui.key(&named(NamedKey::Escape), &b),
        KeyResult::Handled(Some(UiAction::DialogPressed("cancel")))
    );
}

#[test]
fn the_ime_is_asked_for_only_where_a_field_has_focus() {
    let mut ui = window();
    assert_eq!(ui.ime(), None, "the terminal handles its own IME");
    ui.open_picker(palette(), PickerPlacement::Top);
    let Some(ImeRequest { area, purpose }) = ui.ime() else {
        panic!("the palette's search field wants the IME");
    };
    assert_eq!(purpose, TextPurpose::Normal);
    assert!(area.y >= 38 && area.width > 0);
    ui.close_overlay();
    ui.open_dialog(password_dialog());
    assert_eq!(ui.ime().map(|r| r.purpose), Some(TextPurpose::Password));
    ui.key(&named(NamedKey::Tab), &bindings());
    assert_eq!(ui.ime(), None, "a button has focus");
}

// Pointer: the title bar ---------------------------------------------------

#[test]
fn window_buttons_act_when_released_over_them() {
    let mut ui = window();
    // Close is the right-most 40 px, 4 px from the edge.
    assert_eq!(press(&mut ui, 980.0, 19.0, 0), PointerResult::Handled(None));
    assert_eq!(
        release(&mut ui, 980.0, 19.0),
        handled(UiAction::CloseWindow)
    );
    // Released elsewhere: nothing.
    press(&mut ui, 980.0, 19.0, 1000);
    assert_eq!(release(&mut ui, 900.0, 19.0), PointerResult::Handled(None));
    assert_eq!(
        click(&mut ui, 940.0, 19.0, 2000)[1],
        handled(UiAction::ToggleMaximize)
    );
    assert_eq!(
        click(&mut ui, 900.0, 19.0, 3000)[1],
        handled(UiAction::Minimize)
    );
}

#[test]
fn dragging_the_drag_area_moves_the_window_and_double_clicking_maximises() {
    let mut ui = window();
    let drag = ui.layout().title_bar.drag_area();
    let (x, y) = (f64::from(drag.x + 40), 20.0);
    assert_eq!(press(&mut ui, x, y, 0), PointerResult::Handled(None));
    assert_eq!(
        ui.pointer(PointerEvent::Moved { x: x + 2.0, y }),
        PointerResult::Handled(None),
        "within the drag threshold"
    );
    assert_eq!(
        ui.pointer(PointerEvent::Moved { x: x + 8.0, y }),
        handled(UiAction::StartMove)
    );
    release(&mut ui, x + 8.0, y);

    click(&mut ui, x, y, 5000);
    assert_eq!(
        press(&mut ui, x + 1.0, y, 5300),
        handled(UiAction::ToggleMaximize)
    );
    release(&mut ui, x, y);
    // Too slow for a double-click.
    click(&mut ui, x, y, 9000);
    assert_eq!(press(&mut ui, x, y, 9700), PointerResult::Handled(None));
}

#[test]
fn tabs_activate_on_press_rename_on_double_click_and_close_with_the_middle_button() {
    let mut ui = window();
    let tab = ui.layout().title_bar.tabs()[1].clone();
    let (x, y) = (f64::from(tab.rect.x + 20), 25.0);
    assert_eq!(press(&mut ui, x, y, 0), handled(UiAction::ActivateTab(11)));
    release(&mut ui, x, y);
    assert_eq!(press(&mut ui, x, y, 200), handled(UiAction::RenameTab(11)));
    release(&mut ui, x, y);

    let middle = |t: u64| PointerEvent::Pressed {
        x,
        y,
        button: PointerButton::Middle,
        time: ms(t),
    };
    ui.pointer(middle(5000));
    let up = PointerEvent::Released {
        x,
        y,
        button: PointerButton::Middle,
    };
    assert_eq!(ui.pointer(up), handled(UiAction::CloseTab(11)));

    let (cx, cy) = (
        f64::from(tab.close.x + tab.close.width / 2),
        f64::from(tab.close.y + tab.close.height / 2),
    );
    assert_eq!(
        click(&mut ui, cx, cy, 8000)[1],
        handled(UiAction::CloseTab(11))
    );

    // Dragging a Tab moves the window, as the drag area does.
    press(&mut ui, x, y, 12000);
    assert_eq!(
        ui.pointer(PointerEvent::Moved { x: x + 30.0, y }),
        handled(UiAction::StartMove)
    );
    release(&mut ui, x + 30.0, y);
}

#[test]
fn the_right_button_opens_the_window_menu_and_the_menu_button_the_new_tab_menu() {
    let mut ui = window();
    let right = PointerEvent::Pressed {
        x: 700.0,
        y: 20.0,
        button: PointerButton::Right,
        time: ms(0),
    };
    assert_eq!(
        ui.pointer(right),
        handled(UiAction::ShowWindowMenu { x: 700.0, y: 20.0 })
    );
    let layout = ui.layout().title_bar;
    let menu = layout.new_tab_menu();
    let (mx, my) = (f64::from(menu.x + 5), f64::from(menu.y + 5));
    assert_eq!(
        click(&mut ui, mx, my, 1000)[1],
        handled(UiAction::OpenNewTabMenu(menu))
    );
    let new_tab = layout.tabs().last().unwrap().rect;
    let nx = f64::from(new_tab.x + new_tab.width + 10);
    assert_eq!(click(&mut ui, nx, my, 2000)[1], handled(UiAction::NewTab));
}

#[test]
fn a_host_groups_plus_opens_a_new_tab_on_that_host() {
    let mut ui = window();
    ui.title_bar_mut()
        .set_groups(vec![TabGroup::new(7, "devbox"), TabGroup::new(8, "lab")]);
    ui.title_bar_mut().set_tabs(vec![
        TabItem::new(10, "build").in_group(7),
        TabItem::new(11, "logs").in_group(8),
    ]);
    let layout = ui.layout().title_bar;
    let plus = layout.groups()[1].new_tab;
    let (x, y) = (f64::from(plus.x + 3), f64::from(plus.y + 5));
    assert_eq!(
        click(&mut ui, x, y, 1000)[1],
        handled(UiAction::NewTabIn(GroupId(8)))
    );
    // The header itself is for dragging the window, as the space beside
    // the Tabs is.
    let header = layout.groups()[0].rect;
    let (x, y) = (f64::from(header.x + 5), f64::from(header.y + 5));
    press(&mut ui, x, y, 5000);
    assert_eq!(
        ui.pointer(PointerEvent::Moved { x: x + 30.0, y }),
        handled(UiAction::StartMove)
    );
    release(&mut ui, x + 30.0, y);
}

#[test]
fn the_window_edges_resize_unless_maximised() {
    let mut ui = window();
    let cases = [
        ((1.0, 300.0), ResizeDirection::West),
        ((999.0, 300.0), ResizeDirection::East),
        ((500.0, 599.0), ResizeDirection::South),
        ((500.0, 1.0), ResizeDirection::North),
        ((2.0, 2.0), ResizeDirection::NorthWest),
        ((998.0, 598.0), ResizeDirection::SouthEast),
        ((5.0, 590.0), ResizeDirection::SouthWest),
        ((995.0, 3.0), ResizeDirection::NorthEast),
    ];
    for ((x, y), dir) in cases {
        assert_eq!(ui.cursor_at(x, y), CursorShape::Resize(dir), "{x},{y}");
        assert_eq!(press(&mut ui, x, y, 0), handled(UiAction::StartResize(dir)));
        release(&mut ui, x, y);
    }
    ui.title_bar_mut().set_maximized(true);
    assert_eq!(press(&mut ui, 1.0, 300.0, 5000), PointerResult::Terminal);
}

#[test]
fn a_press_on_the_terminal_keeps_going_to_the_terminal_until_released() {
    let mut ui = window();
    assert_eq!(press(&mut ui, 300.0, 300.0, 0), PointerResult::Terminal);
    assert_eq!(
        ui.pointer(PointerEvent::Moved { x: 980.0, y: 19.0 }),
        PointerResult::Terminal,
        "a selection drag over the title bar"
    );
    assert_eq!(release(&mut ui, 980.0, 19.0), PointerResult::Terminal);
    assert_eq!(
        ui.pointer(PointerEvent::Moved { x: 980.0, y: 19.0 }),
        PointerResult::Handled(None)
    );
}

// Pointer: overlays, banners and toasts -----------------------------------

#[test]
fn dialog_buttons_are_clicked_and_the_rest_of_the_window_is_blocked() {
    let mut ui = window();
    ui.open_dialog(password_dialog());
    let layout = ui.layout();
    let overlay = layout.overlay.clone().unwrap();
    let dialog = overlay.dialog().unwrap();
    let button = dialog.button(1).unwrap();
    let (bx, by) = (f64::from(button.x + 5), f64::from(button.y + 5));
    assert_eq!(
        click(&mut ui, bx, by, 0)[1],
        handled(UiAction::DialogPressed("log-in"))
    );
    // The terminal and the Tabs are blocked; the window buttons aren't.
    assert_eq!(
        click(&mut ui, 300.0, 590.0, 1000)[0],
        PointerResult::Handled(None)
    );
    let tab = layout.title_bar.tabs()[1].rect;
    assert_eq!(
        click(&mut ui, f64::from(tab.x + 20), 25.0, 2000)[0],
        PointerResult::Handled(None)
    );
    assert_eq!(
        click(&mut ui, 980.0, 19.0, 3000)[1],
        handled(UiAction::CloseWindow)
    );
    // Clicking the field focuses it.
    ui.key(&named(NamedKey::Tab), &bindings());
    let field = dialog.field(0).unwrap();
    click(
        &mut ui,
        f64::from(field.x + 5),
        f64::from(field.y + 5),
        4000,
    );
    assert!(ui.ime().is_some());
    assert_eq!(
        ui.cursor_at(f64::from(field.x + 5), f64::from(field.y + 5)),
        CursorShape::Text
    );
}

#[test]
fn picker_items_are_accepted_by_a_click_and_a_click_outside_cancels() {
    let mut ui = window();
    ui.open_picker(palette(), PickerPlacement::Top);
    let overlay = ui.layout().overlay.unwrap();
    let rows = overlay.picker().unwrap().rows().to_vec();
    let row = rows[1].1;
    let (rx, ry) = (f64::from(row.x + 10), f64::from(row.y + 5));
    ui.pointer(PointerEvent::Moved { x: rx, y: ry });
    assert!(ui.is_dirty());
    assert_eq!(
        click(&mut ui, rx, ry, 0)[1],
        handled(UiAction::Picker(PickerOutcome::Accepted(1)))
    );
    assert_eq!(
        press(&mut ui, 500.0, 590.0, 1000),
        handled(UiAction::Picker(PickerOutcome::Cancelled))
    );
}

#[test]
fn banner_and_toast_buttons_report_their_ids() {
    let mut ui = window();
    let before = ui.terminal_area();
    ui.show_banner(
        Banner::new(7, BannerKind::Control, "Controlled from laptop")
            .with_action("take-control", "Take back")
            .dismissible(),
    );
    let after = ui.terminal_area();
    assert_eq!(
        after.y,
        before.y + 32,
        "the terminal moves down by one banner"
    );
    assert_eq!(after.height, before.height - 32);
    let layout = ui.layout();
    let banner = &layout.banners[0];
    let r = banner.rect();
    // The close box is at the right end, the button left of it.
    let (y, close_x) = (f64::from(r.y + r.height / 2), f64::from(r.x + r.width - 20));
    assert_eq!(
        click(&mut ui, close_x, y, 0)[1],
        handled(UiAction::BannerDismissed(7))
    );
    let mut x = close_x;
    while x > 0.0 && banner.hit(x, y) != Some(neno_render::ui::NoticeHit::Action("take-control")) {
        x -= 4.0;
    }
    assert_eq!(
        click(&mut ui, x, y, 1000)[1],
        handled(UiAction::BannerAction {
            id: 7,
            action: "take-control"
        })
    );
    ui.remove_banner(7);
    assert_eq!(ui.terminal_area(), before);

    ui.toasts_mut().show(
        Toast::new(3, "Uploading")
            .with_progress(0.5)
            .with_action("cancel", "Cancel"),
    );
    let toast = ui.layout().toasts[0].clone();
    let t = toast.rect();
    let mut x = f64::from(t.x + t.width - 1);
    let ty = f64::from(t.y + 20);
    while toast.hit(x, ty) != Some(neno_render::ui::NoticeHit::Action("cancel")) {
        x -= 2.0;
    }
    assert_eq!(
        click(&mut ui, x, ty, 2000)[1],
        handled(UiAction::ToastAction {
            id: 3,
            action: "cancel"
        })
    );
}

#[test]
fn the_terminal_area_is_below_the_title_bar_at_every_scale() {
    let mut ui = window();
    let area = ui.terminal_area();
    assert_eq!(
        (area.x, area.y, area.width, area.height),
        (0, 38, W, H - 38)
    );
    ui.set_scale(2.0);
    ui.set_size(2 * W, 2 * H);
    let area = ui.terminal_area();
    assert_eq!((area.y, area.height), (76, 2 * H - 76));
}

#[test]
fn hovering_marks_the_window_for_redrawing_and_drawing_clears_it() {
    let mut ui = window();
    let mut frame = neno_render::Frame::new(W, H);
    ui.draw(&mut frame);
    assert!(!ui.is_dirty());
    ui.pointer(PointerEvent::Moved { x: 980.0, y: 19.0 });
    assert!(ui.is_dirty(), "the close button lights up");
    ui.draw(&mut frame);
    ui.pointer(PointerEvent::Moved { x: 981.0, y: 19.0 });
    assert!(!ui.is_dirty(), "still over the same button");
    ui.pointer(PointerEvent::Left);
    assert!(ui.is_dirty());
}

#[test]
fn the_wheel_scrolls_overflowing_tabs() {
    let mut ui = window();
    ui.title_bar_mut()
        .set_tabs((0..30).map(|i| TabItem::new(i, format!("t{i}"))).collect());
    ui.title_bar_mut().set_active(Some(0));
    assert_eq!(ui.layout().title_bar.tabs()[0].id, 0);
    ui.pointer(PointerEvent::Scrolled {
        x: 200.0,
        y: 25.0,
        lines: -2.0,
    });
    assert_eq!(ui.layout().title_bar.tabs()[0].id, 2);
    let _ = KeyEvent::new(Modifiers::NONE, Key::Char('x'));
}
