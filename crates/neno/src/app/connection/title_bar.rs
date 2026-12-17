//! neno's own title bar and the widgets around the terminal (ADR 0015):
//! pointer events on them, what they ask the window to do (move, resize,
//! the window menu, minimise, maximise, close; switch, close, rename and
//! open Tabs; the new-tab menu), keys while a dialog or menu is open,
//! banners, and where the input method composes.

use neno_render::ui::{
    Banner, BannerKind, KeyInput, KeyResult, PointerEvent, PointerResult, TextPurpose, UiAction,
};

use super::super::surface::Surface;
use super::{Connection, Next};

/// The banner saying the config file as saved isn't in effect.
const CONFIG_BANNER: u64 = 1;
/// Banners for failures (a Tab whose Session couldn't attach) are
/// numbered from here.
pub(super) const FIRST_FAILURE_BANNER: u64 = 100;

impl Connection {
    /// Handles a pointer event (physical pixels from the window's top-left
    /// corner): the title bar, banners and any open dialog or menu take
    /// it first; what they leave is the terminal's.
    pub fn pointer(&mut self, event: PointerEvent, surface: &mut dyn Surface) -> Next {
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
            // Selection (ticket 24) and mouse reports (23) take it here, in
            // the terminal area's coordinates: subtract
            // `self.view.ui().terminal_area()`'s origin.
            PointerResult::Terminal => Next::Open,
        };
        if self.view.ui().is_dirty() {
            surface.request_redraw();
        }
        self.sync_ime(surface);
        next
    }

    /// Does what the widgets ask.
    fn ui_action(&mut self, action: UiAction, surface: &mut dyn Surface) -> Next {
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
            UiAction::OpenNewTabMenu(below) => self.open_new_tab_menu(below, surface),
            UiAction::DialogPressed(button) => self.dialog_pressed(button, surface),
            UiAction::DialogCancelled => self.close_dialog(surface),
            UiAction::Picker(outcome) => self.menu_outcome(outcome, surface),
            UiAction::BannerDismissed(id) => self.remove_banner(id, surface),
            UiAction::ToastDismissed(id) => {
                self.view.ui_mut().toasts_mut().dismiss(id);
            }
            // Banners and toasts with buttons come with later tickets
            // (reconnecting, Transfers).
            UiAction::BannerAction { .. } | UiAction::ToastAction { .. } => {}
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
            // Pasting into a field needs the clipboard (ticket 24).
            KeyResult::Handled(None) | KeyResult::Paste | KeyResult::Terminal => Next::Open,
        }
    }

    /// Shows a banner below the title bar (the terminal makes room).
    pub(super) fn show_banner(&mut self, banner: Banner, surface: &mut dyn Surface) {
        self.view.ui_mut().show_banner(banner);
        self.resized(surface.size(), surface);
    }

    fn remove_banner(&mut self, id: u64, surface: &mut dyn Surface) {
        if self.view.ui().banners().iter().any(|banner| banner.id == id) {
            self.view.ui_mut().remove_banner(id);
            self.resized(surface.size(), surface);
        }
    }

    /// Shows or takes down the banner saying why the config file as saved
    /// isn't in effect.
    pub(super) fn show_config_problem(&mut self, surface: &mut dyn Surface) {
        match self.config_problem.clone() {
            Some(problem) => self.show_banner(
                Banner::new(
                    CONFIG_BANNER,
                    BannerKind::Warning,
                    format!("The config file isn't applied: {problem}"),
                )
                .dismissible(),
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
                if self.ime_field.is_some_and(|f| f.purpose == TextPurpose::Password) {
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
