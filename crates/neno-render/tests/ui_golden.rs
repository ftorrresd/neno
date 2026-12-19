//! Golden images of the widget kit (spec, Seam 2): each widget drawn in
//! Tokyo Night (dark) and Catppuccin Latte (light), some at HiDPI scales
//! and in a deliberately low-contrast Theme, without a display server.
//! `cargo xtask golden --update` rewrites the PNGs after an intended
//! change; review them like code.

use std::path::Path;

use neno_commands::{Key, Modifiers, NamedKey, fuzzy_match};
use neno_render::ui::{
    Banner, BannerKind, Dialog, DialogButton, DialogField, GroupId, KeyInput, ListPicker,
    NoticeHit, PickerItem, PickerPlacement, TabGroup, TabItem, TextField, TitleBar, TitleBarHit,
    Toast, Toasts, UiPainter, WidgetColours,
};
use neno_render::ui::{PointerEvent, WindowUi};
use neno_render::{FontSettings, Fonts, Frame, Rect, TerminalRenderer, UiState, golden};
use neno_theme::{Theme, ThemeCatalogue, read_toml_theme};
use neno_vt::{DefaultColors, RenderState, Terminal};

const DARK: &str = "Tokyo Night";
const LIGHT: &str = "Catppuccin Latte";

fn theme(name: &str) -> Theme {
    ThemeCatalogue::bundled()
        .get(name)
        .expect("bundled Theme")
        .clone()
}

/// A frame filled with the Theme's terminal background.
fn canvas(theme: &Theme, width: u32, height: u32) -> Frame {
    let bg = theme.background();
    let pixel = u32::from(bg.r) << 16 | u32::from(bg.g) << 8 | u32::from(bg.b);
    Frame::from_pixels(width, height, vec![pixel; (width * height) as usize])
}

fn check(name: &str, frame: &Frame) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    if let Err(e) = golden::check(&dir, name, frame) {
        panic!("{e}");
    }
}

fn file_name(theme: &str) -> String {
    theme.to_lowercase().replace(' ', "_")
}

/// The title bar of a window `width` logical pixels wide, with a strip of
/// terminal below it.
fn title_bar_frame(theme: &Theme, bar: &TitleBar, width: u32, scale: f64) -> Frame {
    let mut painter = UiPainter::new(Fonts::embedded(), scale);
    let width = (f64::from(width) * scale).round() as u32;
    let layout = bar.layout(width, scale);
    let mut frame = canvas(theme, width, layout.height() + (12.0 * scale) as u32);
    let colours = WidgetColours::from_chrome(theme.chrome());
    bar.draw(&mut painter, &mut frame, &layout, &colours);
    frame
}

fn tabs_bar() -> TitleBar {
    let mut bar = TitleBar::new("devbox");
    bar.set_status(Some("Reconnecting…".to_owned()));
    bar.set_tabs(vec![
        TabItem::new(1, "build"),
        TabItem::new(2, "claude: refactor the parser").with_alert(true),
        TabItem::new(3, "~/src/neno"),
        TabItem::new(4, "logs").with_read_only(true),
    ]);
    bar.set_active(Some(3));
    bar.set_hovered(Some(TitleBarHit::TabClose(1)));
    bar
}

#[test]
fn title_bar_with_tabs() {
    for name in [DARK, LIGHT] {
        let frame = title_bar_frame(&theme(name), &tabs_bar(), 1280, 1.0);
        check(&format!("ui_title_bar_{}", file_name(name)), &frame);
    }
}

#[test]
fn title_bar_with_overflowing_tabs() {
    for name in [DARK, LIGHT] {
        let mut bar = TitleBar::new("build-server-with-a-long-name.example.com");
        bar.set_tabs(
            (0..14)
                .map(|i| TabItem::new(i, format!("session {i}")).with_alert(i == 1 || i == 12))
                .collect(),
        );
        bar.set_active(Some(6));
        bar.set_hovered(Some(TitleBarHit::Close));
        let frame = title_bar_frame(&theme(name), &bar, 760, 1.0);
        check(
            &format!("ui_title_bar_overflow_{}", file_name(name)),
            &frame,
        );
    }
}

#[test]
fn title_bar_maximized_and_unfocused() {
    let mut bar = tabs_bar();
    bar.set_hovered(None);
    bar.set_status(None);
    bar.set_maximized(true);
    bar.set_focused(false);
    let frame = title_bar_frame(&theme(DARK), &bar, 900, 1.0);
    check("ui_title_bar_unfocused_tokyo_night", &frame);
}

/// The title bar in the states a Host's window goes through,
/// stacked: no Tabs yet (connecting, or the first Session failed); one
/// Tab with the new-tab button hovered; two Tabs with the inactive one
/// hovered and the new-tab menu button pressed; maximised with the close
/// button pressed.
#[test]
fn title_bar_states() {
    for name in [DARK, LIGHT] {
        let theme = theme(name);
        let mut bars = Vec::new();

        bars.push(TitleBar::new("devbox"));

        let mut bar = TitleBar::new("devbox");
        bar.set_tabs(vec![TabItem::new(1, "~/src/neno")]);
        bar.set_active(Some(1));
        bar.set_hovered(Some(TitleBarHit::NewTab));
        bars.push(bar);

        let mut bar = TitleBar::new("devbox");
        bar.set_tabs(vec![
            TabItem::new(1, "~/src/neno"),
            TabItem::new(2, "release notes"),
        ]);
        bar.set_active(Some(1));
        bar.set_hovered(Some(TitleBarHit::Tab(2)));
        bar.set_pressed(Some(TitleBarHit::NewTabMenu));
        bars.push(bar);

        let mut bar = TitleBar::new("devbox");
        bar.set_tabs(vec![TabItem::new(1, "vim")]);
        bar.set_active(Some(1));
        bar.set_maximized(true);
        bar.set_hovered(Some(TitleBarHit::Close));
        bar.set_pressed(Some(TitleBarHit::Close));
        bars.push(bar);

        let frames: Vec<Frame> = bars
            .iter()
            .map(|bar| title_bar_frame(&theme, bar, 640, 1.0))
            .collect();
        let height = frames.iter().map(Frame::height).sum();
        let mut frame = canvas(&theme, 640, height);
        let mut y = 0;
        for part in &frames {
            frame.blit(part, 0, y);
            y += part.height();
        }
        check(&format!("ui_title_bar_states_{}", file_name(name)), &frame);
    }
}

/// Tabs of several Hosts in one Window, stacked: three Hosts (one
/// connecting with an Alert in a Tab, the "+" of another hovered), then a
/// lone Host's group, then overflowing groups.
#[test]
fn title_bar_with_host_groups() {
    for name in [DARK, LIGHT] {
        let theme = theme(name);
        let mut bars = Vec::new();

        let mut bar = TitleBar::new("desk (local)");
        bar.set_groups(vec![
            TabGroup::new(1, "desk (local)"),
            TabGroup::new(2, "lxplus").with_status(Some("logging in".to_owned())),
            TabGroup::new(3, "aite2"),
        ]);
        bar.set_tabs(vec![
            TabItem::new(1, "~/src/neno").in_group(1),
            TabItem::new(2, "build").in_group(1),
            TabItem::new(3, "Session").in_group(2).with_alert(true),
            TabItem::new(4, "logs").in_group(3).with_read_only(true),
        ]);
        bar.set_active(Some(2));
        bar.set_hovered(Some(TitleBarHit::GroupNewTab(GroupId(3))));
        bars.push(bar);

        let mut bar = TitleBar::new("devbox");
        bar.set_groups(vec![TabGroup::new(1, "devbox")]);
        bar.set_tabs(vec![
            TabItem::new(1, "~/src/neno").in_group(1),
            TabItem::new(2, "release notes").in_group(1),
        ]);
        bar.set_active(Some(1));
        bars.push(bar);

        let mut bar = TitleBar::new("devbox");
        bar.set_groups(vec![
            TabGroup::new(1, "devbox"),
            TabGroup::new(2, "build-server-with-a-long-name.example.com")
                .with_status(Some("reconnecting".to_owned())),
        ]);
        bar.set_tabs(
            (0..12)
                .map(|i| {
                    TabItem::new(i, format!("session {i}"))
                        .in_group(if i < 5 { 1 } else { 2 })
                        .with_alert(i == 11)
                })
                .collect(),
        );
        bar.set_active(Some(5));
        bars.push(bar);

        let frames: Vec<Frame> = bars
            .iter()
            .map(|bar| title_bar_frame(&theme, bar, 1400, 1.0))
            .collect();
        let height = frames.iter().map(Frame::height).sum();
        let mut frame = canvas(&theme, 1400, height);
        let mut y = 0;
        for part in &frames {
            frame.blit(part, 0, y);
            y += part.height();
        }
        check(&format!("ui_title_bar_groups_{}", file_name(name)), &frame);
    }
}

#[test]
fn title_bar_at_hidpi_scales() {
    let mut bar = tabs_bar();
    bar.set_hovered(Some(TitleBarHit::Maximize));
    for (scale, name) in [(1.5, "1_5"), (2.0, "2")] {
        let frame = title_bar_frame(&theme(DARK), &bar, 700, scale);
        check(&format!("ui_title_bar_scale_{name}"), &frame);
    }
}

/// A dialog centred in a `width × height` (logical) window.
fn dialog_frame(theme: &Theme, dialog: &Dialog, width: u32, height: u32, scale: f64) -> Frame {
    let mut painter = UiPainter::new(Fonts::embedded(), scale);
    let (w, h) = (
        (f64::from(width) * scale).round() as u32,
        (f64::from(height) * scale).round() as u32,
    );
    let mut frame = canvas(theme, w, h);
    let layout = dialog.layout(&mut painter, Rect::new(0, 0, w, h));
    let colours = WidgetColours::from_chrome(theme.chrome());
    dialog.draw(&mut painter, &mut frame, &layout, &colours);
    frame
}

fn password_dialog() -> Dialog {
    let mut dialog = Dialog::new("Password for neno-test@devbox")
        .with_body("devbox (192.168.1.20, port 22) asks for neno-test's password.")
        .with_field(DialogField::new("Password", TextField::secret()))
        .with_button(DialogButton::new("cancel", "Cancel").as_cancel())
        .with_button(DialogButton::new("log-in", "Log in").as_default());
    for c in "hunter2".chars() {
        dialog.key(&KeyInput::typed(c));
    }
    dialog.set_error(Some("Wrong password. Try again.".to_owned()));
    dialog
}

fn host_key_dialog() -> Dialog {
    let mut dialog = Dialog::new("The host key of devbox has changed")
        .with_body(
            "Someone could be intercepting the connection, or the Host was reinstalled. \
             neno won't connect until you trust the new key.\n\
             If you expected this, remove the old key with:",
        )
        .with_detail(
            "ssh-keygen -R devbox\n\
             ED25519 SHA256:2b3VvBZtV1Hb8Yo3rYTrR2NkaW5nLWEta2V5",
        )
        .with_button(DialogButton::new("trust", "Trust the new key"))
        .with_button(
            DialogButton::new("disconnect", "Disconnect")
                .as_cancel()
                .as_default(),
        );
    // Focus on the first button, as after Shift+Tab.
    dialog.key(&KeyInput::key(Modifiers::SHIFT, Key::Named(NamedKey::Tab)));
    dialog.set_hovered(Some(1));
    dialog
}

#[test]
fn password_dialog_with_an_error() {
    for name in [DARK, LIGHT] {
        let frame = dialog_frame(&theme(name), &password_dialog(), 560, 320, 1.0);
        check(&format!("ui_dialog_password_{}", file_name(name)), &frame);
    }
}

#[test]
fn host_key_dialog_with_a_detail_block() {
    for name in [DARK, LIGHT] {
        let frame = dialog_frame(&theme(name), &host_key_dialog(), 560, 340, 1.0);
        check(&format!("ui_dialog_host_key_{}", file_name(name)), &frame);
    }
}

#[test]
fn dialogs_at_hidpi_scales() {
    let mut dialog = Dialog::new("Rename session")
        .with_field(DialogField::new("Name", TextField::new()))
        .with_button(DialogButton::new("cancel", "Cancel").as_cancel())
        .with_button(DialogButton::new("rename", "Rename").as_default());
    dialog.field_mut(0).unwrap().set_text("build ");
    dialog
        .field_mut(0)
        .unwrap()
        .set_preedit("srv", Some((0, 2)));
    let frame = dialog_frame(&theme(DARK), &dialog, 400, 200, 2.0);
    check("ui_dialog_scale_2", &frame);
}

/// A picker in a `width × height` (logical) window area.
fn picker_frame(
    theme: &Theme,
    picker: &ListPicker,
    width: u32,
    height: u32,
    scale: f64,
    placement: PickerPlacement,
) -> Frame {
    let mut painter = UiPainter::new(Fonts::embedded(), scale);
    let (w, h) = (
        (f64::from(width) * scale).round() as u32,
        (f64::from(height) * scale).round() as u32,
    );
    let mut frame = canvas(theme, w, h);
    let layout = picker.layout(&mut painter, Rect::new(0, 0, w, h), placement);
    let colours = WidgetColours::from_chrome(theme.chrome());
    picker.draw(&mut painter, &mut frame, &layout, &colours);
    frame
}

/// An item whose matched characters are the query's fuzzy match.
fn hit(query: &str, title: &str) -> PickerItem {
    let marked = fuzzy_match(query, title).map_or(Vec::new(), |m| m.positions);
    PickerItem::new(title).with_marked(marked)
}

fn palette() -> ListPicker {
    let mut picker = ListPicker::with_search("Search commands, Tabs, Sessions and Hosts");
    for c in "re".chars() {
        picker.key(&KeyInput::typed(c));
    }
    picker.set_items(vec![
        hit("re", "Rename session").in_group("Commands"),
        hit("re", "Run recipe commands again")
            .with_detail("Host not connected")
            .disabled(true)
            .in_group("Commands"),
        hit("re", "Theme…")
            .with_detail("Ctrl+Shift+F2")
            .in_group("Commands"),
        hit("re", "Open recipe…").in_group("Commands"),
        hit("re", "refactor-parser")
            .with_detail("Tab")
            .in_group("Tabs"),
        hit("re", "release-notes")
            .with_detail("detached")
            .with_alert(true)
            .in_group("Sessions"),
    ]);
    picker.key(&KeyInput::key(Modifiers::NONE, Key::Named(NamedKey::Down)));
    picker.set_hovered(Some(3));
    picker
}

#[test]
fn command_palette_results() {
    for name in [DARK, LIGHT] {
        let frame = picker_frame(
            &theme(name),
            &palette(),
            680,
            420,
            1.0,
            PickerPlacement::Top,
        );
        check(&format!("ui_picker_palette_{}", file_name(name)), &frame);
    }
}

#[test]
fn new_tab_menu() {
    for name in [DARK, LIGHT] {
        let mut menu = ListPicker::menu();
        menu.set_items(vec![
            PickerItem::new("build")
                .with_detail("detached")
                .with_alert(true),
            PickerItem::new("logs").with_detail("interrupted"),
            PickerItem::new("New session").with_detail("Ctrl+Shift+T"),
        ]);
        menu.key(&KeyInput::key(Modifiers::NONE, Key::Named(NamedKey::End)));
        let anchor = Rect::new(240, 0, 22, 8);
        let frame = picker_frame(
            &theme(name),
            &menu,
            600,
            150,
            1.0,
            PickerPlacement::Below(anchor),
        );
        check(&format!("ui_picker_menu_{}", file_name(name)), &frame);
    }
}

#[test]
fn theme_picker_scrolled_at_hidpi() {
    let mut picker = ListPicker::with_search("Search Themes").with_prompt("Theme…");
    picker.set_max_rows(6);
    let catalogue = ThemeCatalogue::bundled();
    let names: Vec<PickerItem> = catalogue
        .themes()
        .take(12)
        .map(|t| PickerItem::new(t.name()))
        .collect();
    picker.set_items(names);
    picker.set_selected(8);
    let frame = picker_frame(&theme(DARK), &picker, 420, 330, 2.0, PickerPlacement::Top);
    check("ui_picker_theme_scale_2", &frame);
}

#[test]
fn palette_with_no_matches() {
    let mut picker = ListPicker::with_search("Search");
    picker.insert_text("zzqx");
    picker.set_items(Vec::new());
    let frame = picker_frame(&theme(LIGHT), &picker, 680, 140, 1.0, PickerPlacement::Top);
    check("ui_picker_no_matches_catppuccin_latte", &frame);
}

#[test]
fn banners_of_every_kind() {
    for name in [DARK, LIGHT] {
        let theme = theme(name);
        let mut painter = UiPainter::new(Fonts::embedded(), 1.0);
        let colours = WidgetColours::from_chrome(theme.chrome());
        let banners = [
            Banner::new(
                1,
                BannerKind::Warning,
                "Reconnecting to devbox… (attempt 3)",
            )
            .with_action("retry", "Retry now"),
            Banner::new(
                2,
                BannerKind::Control,
                "Controlled from laptop. This Tab is read-only.",
            )
            .with_action("take-control", "Take back"),
            Banner::new(
                3,
                BannerKind::Info,
                "The [keys] table has an error; the last good keys stay in effect.",
            )
            .with_action("show", "Show")
            .dismissible(),
        ];
        let h = Banner::height(1.0);
        let mut frame = canvas(&theme, 720, 3 * h + 8);
        for (i, banner) in banners.iter().enumerate() {
            let layout = banner.layout(&mut painter, Rect::new(0, i as u32 * h, 720, h));
            let hovered = (i == 2).then_some(NoticeHit::Dismiss);
            banner.draw(&mut painter, &mut frame, &layout, hovered, &colours);
        }
        check(&format!("ui_banners_{}", file_name(name)), &frame);
    }
}

#[test]
fn toasts_with_progress_and_a_button() {
    for name in [DARK, LIGHT] {
        let theme = theme(name);
        let mut painter = UiPainter::new(Fonts::embedded(), 1.0);
        let colours = WidgetColours::from_chrome(theme.chrome());
        let mut toasts = Toasts::new();
        toasts.show(Toast::new(1, "Copied 12 lines"));
        toasts.show(
            Toast::new(2, "Uploading dataset.tar.gz to ~/data")
                .with_progress(0.42)
                .with_action("cancel", "Cancel"),
        );
        toasts.show(Toast::new(
            3,
            "Dropped screenshot.png: /home/neno-test/.cache/neno/drops/screenshot.png",
        ));
        let mut frame = canvas(&theme, 420, 200);
        let layouts = toasts.layout(&mut painter, Rect::new(0, 0, 420, 200));
        toasts.draw(
            &mut painter,
            &mut frame,
            &layouts,
            Some((2, NoticeHit::Action("cancel"))),
            &colours,
        );
        check(&format!("ui_toasts_{}", file_name(name)), &frame);
    }
}

fn vt_rgb(c: neno_theme::Rgb) -> neno_vt::Rgb {
    neno_vt::Rgb::new(c.r, c.g, c.b)
}

/// A whole window: the terminal's frame copied below the title bar and a
/// banner, then the widgets drawn over it, a modal dialog dimming the
/// terminal.
#[test]
fn a_whole_window_with_a_dialog_over_the_terminal() {
    let theme = theme(DARK);
    let (w, h) = (720, 360);
    let mut ui = WindowUi::new(Fonts::embedded(), 1.0, theme.chrome(), "devbox");
    ui.set_size(w, h);
    ui.title_bar_mut().set_tabs(vec![
        TabItem::new(1, "build"),
        TabItem::new(2, "claude").with_alert(true),
    ]);
    ui.title_bar_mut().set_active(Some(1));
    ui.show_banner(
        Banner::new(1, BannerKind::Warning, "Reconnecting to devbox…")
            .with_action("retry", "Retry now"),
    );
    ui.open_dialog(
        Dialog::new("Verification code")
            .with_body("devbox asks for a one-time code (round 2 of 2).")
            .with_field(DialogField::new("Code:", TextField::new()))
            .with_button(DialogButton::new("cancel", "Cancel").as_cancel())
            .with_button(DialogButton::new("ok", "Continue").as_default()),
    );
    ui.pointer(PointerEvent::Moved { x: 690.0, y: 19.0 });

    let frame = window_frame(&theme, &mut ui, (w, h));
    check("ui_window_dialog_tokyo_night", &frame);
}

/// A whole `width × height` window: a terminal sized to the area the
/// widgets leave it, its frame copied there, then the widgets drawn over
/// it.
fn window_frame(theme: &Theme, ui: &mut WindowUi, (width, height): (u32, u32)) -> Frame {
    let area = ui.terminal_area();
    let mut renderer =
        TerminalRenderer::new(Fonts::embedded(), &FontSettings::default(), 1.0).unwrap();
    let grid = renderer.grid_size(area.width, area.height);
    let mut terminal = Terminal::new(grid.cols, grid.rows).unwrap();
    let mut palette = [neno_vt::Rgb::new(0, 0, 0); 256];
    for (i, c) in theme.palette().iter().enumerate() {
        palette[i] = vt_rgb(*c);
    }
    terminal
        .set_default_colors(&DefaultColors {
            foreground: vt_rgb(theme.foreground()),
            background: vt_rgb(theme.background()),
            cursor: Some(vt_rgb(theme.cursor())),
            palette: Some(palette),
        })
        .unwrap();
    terminal.write(b"\x1b[32mneno-test@devbox\x1b[0m:\x1b[34m~/src\x1b[0m$ cargo build --release\r\n   Compiling neno-render v0.1.0\r\n\x1b[1;32m    Finished\x1b[0m release in 41.2s\r\n$ ");
    let mut state = RenderState::new().unwrap();
    state.update(&mut terminal).unwrap();
    renderer.render(&UiState::new(area.width, area.height), &mut state);

    let mut frame = Frame::new(width, height);
    frame.blit(renderer.frame(), area.x, area.y);
    ui.draw(&mut frame);
    frame
}

/// A Host's window with three Tabs and the new-tab menu open under its
/// button: the Host's detached and Interrupted Sessions above "New
/// session".
#[test]
fn a_whole_window_with_the_new_tab_menu_open() {
    for name in [DARK, LIGHT] {
        let theme = theme(name);
        let (w, h) = (720, 300);
        let mut ui = WindowUi::new(Fonts::embedded(), 1.0, theme.chrome(), "devbox");
        ui.set_size(w, h);
        ui.title_bar_mut().set_tabs(vec![
            TabItem::new(1, "~/src/neno"),
            TabItem::new(2, "release notes"),
            TabItem::new(3, "htop"),
        ]);
        ui.title_bar_mut().set_active(Some(1));
        let below = ui.layout().title_bar.new_tab_menu();
        let mut menu = ListPicker::menu();
        menu.set_items(vec![
            PickerItem::new("build").with_detail("detached"),
            PickerItem::new("logs").with_detail("interrupted"),
            PickerItem::new("New session").with_detail("Ctrl+Shift+T"),
        ]);
        menu.set_selected(2);
        ui.open_picker(menu, PickerPlacement::Below(below));
        let frame = window_frame(&theme, &mut ui, (w, h));
        check(
            &format!("ui_window_new_tab_menu_{}", file_name(name)),
            &frame,
        );
    }
}

/// A Host's window renaming a Tab's Session: the dialog the app opens on a
/// double-click.
#[test]
fn a_whole_window_renaming_a_session() {
    let theme = theme(LIGHT);
    let (w, h) = (720, 360);
    let mut ui = WindowUi::new(Fonts::embedded(), 1.0, theme.chrome(), "devbox");
    ui.set_size(w, h);
    ui.title_bar_mut().set_tabs(vec![
        TabItem::new(1, "~/src/neno"),
        TabItem::new(2, "cargo build"),
    ]);
    ui.title_bar_mut().set_active(Some(1));
    let mut field = TextField::new().with_placeholder("~/src/neno");
    field.set_text("release notes");
    ui.open_dialog(
        Dialog::new("Rename session")
            .with_body(
                "The name is kept on devbox, so every computer shows it. Leave it empty to \
                 show the terminal's title instead.",
            )
            .with_field(DialogField::new("Name:", field))
            .with_button(DialogButton::new("cancel", "Cancel").as_cancel())
            .with_button(DialogButton::new("rename", "Rename").as_default()),
    );
    let frame = window_frame(&theme, &mut ui, (w, h));
    check("ui_window_rename_catppuccin_latte", &frame);
}

/// A Theme whose chrome would be unreadable as worked out: its text is
/// adjusted to 4.5:1.
#[test]
fn title_bar_and_banner_in_a_low_contrast_theme() {
    let theme = murky();
    let mut painter = UiPainter::new(Fonts::embedded(), 1.0);
    let colours = WidgetColours::from_chrome(theme.chrome());
    let bar = tabs_bar();
    let layout = bar.layout(1280, 1.0);
    let bh = Banner::height(1.0);
    let mut frame = canvas(&theme, 1280, layout.height() + 2 * bh + 8);
    bar.draw(&mut painter, &mut frame, &layout, &colours);
    for (i, banner) in [
        Banner::new(1, BannerKind::Warning, "Needs authentication")
            .with_action("sign-in", "Sign in"),
        Banner::new(2, BannerKind::Control, "Controlled from laptop")
            .with_action("take", "Take back"),
    ]
    .iter()
    .enumerate()
    {
        let rect = Rect::new(0, layout.height() + i as u32 * bh, 1280, bh);
        let l = banner.layout(&mut painter, rect);
        banner.draw(&mut painter, &mut frame, &l, None, &colours);
    }
    check("ui_low_contrast_theme", &frame);
}

/// A deliberately low-contrast Theme: grey on grey, with a dull yellow and
/// blue. Every chrome text colour worked out from it gets adjusted.
fn murky() -> Theme {
    read_toml_theme(
        "Murky",
        "background = \"#6b6b6b\"\nforeground = \"#7a7a7a\"\n\
         selection-background = \"#707070\"\n[palette]\n3 = \"#757060\"\n4 = \"#666a75\"\n",
    )
    .unwrap()
    .theme
}

/// The whole window's chrome in one picture per Theme:
/// the title bar and tab strip with the active Tab joining the terminal, an
/// Alerted Tab in the Theme's yellow, a hovered and a read-only Tab, the
/// read-only Control bar in the Theme's blue, and the command palette with
/// a selected and a hovered row.
#[test]
fn chrome_in_a_dark_a_light_and_a_low_contrast_theme() {
    for (theme, name) in [
        (theme(DARK), "ui_chrome_tokyo_night"),
        (theme(LIGHT), "ui_chrome_catppuccin_latte"),
        (murky(), "ui_chrome_low_contrast"),
    ] {
        // Wide enough that the palette leaves both ends of the Control bar
        // in view.
        let (w, h) = (1000, 440);
        let mut ui = WindowUi::new(Fonts::embedded(), 1.0, theme.chrome(), "devbox");
        ui.set_size(w, h);
        ui.title_bar_mut().set_tabs(vec![
            TabItem::new(1, "~/src/neno"),
            TabItem::new(2, "claude: refactor").with_alert(true),
            TabItem::new(3, "build"),
            TabItem::new(4, "logs").with_read_only(true),
        ]);
        ui.title_bar_mut().set_active(Some(1));
        ui.title_bar_mut().set_hovered(Some(TitleBarHit::Tab(3)));
        ui.show_banner(
            Banner::new(1, BannerKind::Control, "Controlled from laptop")
                .with_action("take", "Take back"),
        );
        ui.open_picker(palette(), PickerPlacement::Top);
        let frame = window_frame(&theme, &mut ui, (w, h));
        check(name, &frame);
    }
}
