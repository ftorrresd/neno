//! neno's own title bar and the widgets around the terminal (ADR 0015):
//! pointer events on them, what they ask the window to do (move, resize,
//! the window menu, minimise, maximise, close; switch, close, rename and
//! open Tabs; the new-tab menu), keys while a dialog or menu is open,
//! banners, and where the input method composes.

use neno_platform::{Clipboard, ScrollDelta};
use neno_render::ui::{
    Banner, BannerKind, KeyInput, KeyResult, PointerEvent, PointerResult, TextPurpose, UiAction,
};
use neno_vt::Mods;

use super::super::surface::Surface;
use super::super::tab::Tab;
use super::{Next, Window, login, releases};

/// The banner saying the config file as saved isn't in effect.
const CONFIG_BANNER: u64 = 1;
/// The Control bar: another Client holds Control of the active Tab's
/// Session.
const TAB_BANNER: u64 = 2;
/// The Control bar's button.
const TAKE_BACK: &str = "take-back";
/// Banners for failures (a Tab whose Session couldn't attach) are
/// numbered from here.
pub(super) const FIRST_FAILURE_BANNER: u64 = 100;

impl Window {
    /// Handles a pointer event (physical pixels from the window's top-left
    /// corner): the title bar, banners and any open dialog or menu take
    /// it first; what they leave is the terminal's.
    pub(super) fn pointer(
        &mut self,
        event: PointerEvent,
        mods: Mods,
        scroll: Option<ScrollDelta>,
        surface: &mut dyn Surface,
    ) -> Next {
        let result = self.view.ui_mut().pointer(event);
        if let PointerEvent::Moved { x, y } = event {
            let shape = self.view.ui_mut().cursor_at(x, y);
            if self.cursor != Some(shape) {
                self.cursor = Some(shape);
                surface.set_cursor(shape);
            }
        }
        let next = match result {
            PointerResult::Handled(Some(action)) => self.ui_action(action, surface),
            PointerResult::Handled(None) => Next::Open,
            // Selection and mouse reports, in the terminal area's
            // coordinates.
            PointerResult::Terminal => {
                let area = self.view.ui().terminal_area();
                let event = in_area(event, f64::from(area.x), f64::from(area.y));
                self.terminal_pointer(event, mods, scroll, surface);
                Next::Open
            }
        };
        if self.view.ui().is_dirty() {
            surface.request_redraw();
        }
        self.sync_ime(surface);
        next
    }

    /// Does what the widgets ask.
    fn ui_action(&mut self, action: UiAction, surface: &mut dyn Surface) -> Next {
        if self.host_picker_action(&action, surface) {
            return Next::Open;
        }
        match action {
            UiAction::StartMove => surface.drag_window(),
            UiAction::StartResize(direction) => surface.drag_resize_window(direction),
            UiAction::ShowWindowMenu { x, y } => surface.show_window_menu(x, y),
            UiAction::Minimize => surface.minimize(),
            UiAction::ToggleMaximize => {
                let maximized = surface.is_maximized();
                surface.set_maximized(!maximized);
            }
            UiAction::CloseWindow => return Next::Close,
            UiAction::ActivateTab(id) => self.activate(id, surface),
            UiAction::CloseTab(id) => return self.close_tab(id, surface),
            UiAction::RenameTab(id) => self.start_rename(id, surface),
            UiAction::NewTab => self.open_new_tab(surface),
            UiAction::NewTabIn(group) => {
                let host = self.shown_hosts.iter().find(|h| h.group == group);
                if let Some(connection) = host.map(|h| h.connection.clone()) {
                    self.open_tab_on(connection, surface);
                }
            }
            UiAction::OpenNewTabMenu(below) => self.open_new_tab_menu(below, surface),
            UiAction::DialogPressed(button) => {
                self.dialog_pressed(button, surface);
                if self.close_requested {
                    return Next::Close;
                }
            }
            UiAction::DialogCancelled => {
                self.dialog_cancelled(surface);
                if self.close_requested {
                    return Next::Close;
                }
            }
            UiAction::Picker(outcome) if self.palette.is_some() => {
                return self.palette_outcome(outcome, surface);
            }
            UiAction::Picker(outcome) => self.menu_outcome(outcome, surface),
            UiAction::BannerDismissed(id) => self.remove_banner(id, surface),
            UiAction::ToastDismissed(id) => {
                if !self.transfer_toast_dismissed(id) {
                    self.view.ui_mut().toasts_mut().dismiss(id);
                }
                self.sync_transfers(surface);
            }
            UiAction::BannerAction {
                id: TAB_BANNER,
                action: TAKE_BACK,
            } => self.take_control(surface),
            UiAction::BannerAction {
                id: releases::LOGOUT_BANNER,
                action: releases::DETAILS,
            } => self.show_lost_sessions(surface),
            UiAction::BannerAction {
                id: login::CONNECTION_BANNER,
                action,
            } => self.connection_banner_action(action, surface),
            UiAction::BannerAction { id, action } => match login::host_banner_group(id) {
                Some(group) => self.host_banner_action(group, action, surface),
                None => {
                    self.drop_banner_action(id, action, surface);
                }
            },
            UiAction::ToastAction { id, action } => {
                self.transfer_toast_action(id, action);
                self.sync_transfers(surface);
            }
        }
        surface.request_redraw();
        Next::Open
    }

    /// A key while a dialog or menu is open: it takes every key, except
    /// that keys bound to commands still run them in a menu. The key's
    /// release stays with the window too.
    pub(super) fn overlay_key(
        &mut self,
        key: &neno_vt::KeyEvent,
        surface: &mut dyn Surface,
    ) -> Next {
        if key.action == neno_vt::KeyAction::Release {
            self.router.released(key);
            return Next::Open;
        }
        self.router.keep(key);
        let Some(input) = KeyInput::from_vt(key) else {
            return Next::Open;
        };
        let result = self.view.ui_mut().key(&input, self.commands.bindings());
        surface.request_redraw();
        match result {
            KeyResult::Handled(Some(action)) => self.ui_action(action, surface),
            KeyResult::Command(id) => self.run_command(&id, surface),
            KeyResult::Paste => {
                self.field_paste = Some(Clipboard::Standard);
                surface.read_clipboard(Clipboard::Standard);
                Next::Open
            }
            KeyResult::Handled(None) | KeyResult::Terminal => Next::Open,
        }
    }

    /// Text from a clipboard for a paste into the open dialog's or menu's
    /// field: `false` if no such paste waits for it.
    pub(super) fn paste_into_field(
        &mut self,
        clipboard: Clipboard,
        text: Option<&str>,
        surface: &mut dyn Surface,
    ) -> bool {
        if self.field_paste != Some(clipboard) {
            return false;
        }
        self.field_paste = None;
        // One line: a name, a search.
        let text = text.unwrap_or_default().lines().next().unwrap_or_default();
        if self.view.ui_mut().text(text) {
            surface.request_redraw();
        }
        true
    }

    /// A banner ID of its own, for a banner that more of its kind may
    /// join (failures, finished Transfers): from [`FIRST_FAILURE_BANNER`]
    /// up.
    pub(super) fn next_banner_id(&mut self) -> u64 {
        let id = self.next_banner;
        self.next_banner += 1;
        id
    }

    /// Shows a banner below the title bar (the terminal makes room).
    pub(super) fn show_banner(&mut self, banner: Banner, surface: &mut dyn Surface) {
        self.view.ui_mut().show_banner(banner);
        self.resized(surface.size(), surface);
    }

    pub(super) fn remove_banner(&mut self, id: u64, surface: &mut dyn Surface) {
        self.drop_banner_gone(id);
        if self
            .view
            .ui()
            .banners()
            .iter()
            .any(|banner| banner.id == id)
        {
            self.view.ui_mut().remove_banner(id);
            self.resized(surface.size(), surface);
        }
    }

    /// Takes Control of the active Tab's Session back from the Client that
    /// holds it; its bar goes once the worker says so.
    pub(super) fn take_control(&mut self, surface: &mut dyn Surface) {
        if let Some(tab) = self.active_tab_mut() {
            tab.take_control();
        }
        surface.request_redraw();
    }

    /// Shows the Control bar while another computer holds Control of the
    /// active Tab's Session, or takes it down. (While the link is down,
    /// the Connection's banner says so instead.)
    pub(super) fn sync_tab_bar(&mut self, surface: &mut dyn Surface) {
        let wanted = self
            .active_tab()
            .and_then(Tab::controlled_from)
            .map(|holder| {
                Banner::new(
                    TAB_BANNER,
                    BannerKind::Control,
                    format!("Controlled from {holder}"),
                )
                .with_action(TAKE_BACK, "Take back")
            });
        let shown = self
            .view
            .ui()
            .banners()
            .iter()
            .find(|banner| banner.id == TAB_BANNER);
        if shown == wanted.as_ref() {
            return;
        }
        match wanted {
            Some(banner) => self.show_banner(banner, surface),
            None => self.remove_banner(TAB_BANNER, surface),
        }
    }

    /// Shows or takes down the banner saying why the config file, or else
    /// a Theme file, as saved isn't in effect, or else what the config
    /// file in effect warns about.
    pub(super) fn show_config_problem(&mut self, surface: &mut dyn Surface) {
        let text = match (
            &self.config_problem,
            &self.theme_problem,
            &self.config_warning,
        ) {
            (Some(problem), _, _) => Some(format!("The config file isn't applied: {problem}")),
            (None, Some(problem), _) => Some(format!("The Theme file isn't applied: {problem}")),
            (None, None, Some(warning)) => Some(format!("The config file: {warning}")),
            (None, None, None) => None,
        };
        match text {
            Some(text) => self.show_banner(
                Banner::new(CONFIG_BANNER, BannerKind::Warning, text).dismissible(),
                surface,
            ),
            None => self.remove_banner(CONFIG_BANNER, surface),
        }
    }

    /// Points the input method at the focused text field, or back at the
    /// terminal's cursor; turns it off for a password field.
    pub(super) fn sync_ime(&mut self, surface: &mut dyn Surface) {
        let field = self.view.ui_mut().ime();
        if field == self.ime_field {
            return;
        }
        match field {
            Some(field) if field.purpose == TextPurpose::Password => surface.disable_ime(),
            Some(field) => {
                let area = field.area;
                let cursor = (area.x, area.y, area.width, area.height);
                if self
                    .ime_field
                    .is_some_and(|f| f.purpose == TextPurpose::Password)
                {
                    surface.enable_ime(cursor);
                } else {
                    surface.set_ime_cursor(cursor);
                }
            }
            None => {
                let cursor = self
                    .view
                    .cursor_cell()
                    .unwrap_or_else(|| self.view.first_cell());
                surface.enable_ime(cursor);
            }
        }
        self.ime_field = field;
    }
}

/// `event` with its position moved by `(-dx, -dy)`.
fn in_area(event: PointerEvent, dx: f64, dy: f64) -> PointerEvent {
    match event {
        PointerEvent::Moved { x, y } => PointerEvent::Moved {
            x: x - dx,
            y: y - dy,
        },
        PointerEvent::Pressed { x, y, button, time } => PointerEvent::Pressed {
            x: x - dx,
            y: y - dy,
            button,
            time,
        },
        PointerEvent::Released { x, y, button } => PointerEvent::Released {
            x: x - dx,
            y: y - dy,
            button,
        },
        PointerEvent::Scrolled { x, y, lines } => PointerEvent::Scrolled {
            x: x - dx,
            y: y - dy,
            lines,
        },
        PointerEvent::Left => PointerEvent::Left,
    }
}
