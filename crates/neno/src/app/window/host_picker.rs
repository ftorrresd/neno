//! The host picker inside a Window (`host.choose`, Ctrl+Shift+H): an
//! overlay like the palette, with its "Add host" form. A Host chosen in it
//! gets a Tab on a new Session in this Window: the app opens the Host's
//! Connection if it isn't open ([`WindowRequest::OpenTabOn`]) and answers
//! with [`Window::open_tab_on`].

use neno_render::ui::UiAction;

use super::super::host_picker::{HostPicker, PickerNext};
use super::super::surface::Surface;
use super::{Window, WindowRequest};

impl Window {
    /// Opens the host picker over the Window, in place of any menu, the
    /// palette or a dialog (which is asked again later).
    pub(super) fn open_host_picker(&mut self, surface: &mut dyn Surface) {
        self.set_dialog_aside();
        self.menu = None;
        self.close_palette(surface);
        let picker = HostPicker::open(self.host_choices.clone(), self.view.ui_mut());
        self.host_picker = Some(picker);
        surface.request_redraw();
    }

    /// The Hosts the picker offers changed: an open picker shows them.
    pub(super) fn host_choices_changed(&mut self) {
        let choices = self.host_choices.clone();
        if let Some(picker) = &mut self.host_picker {
            picker.set_choices(choices, self.view.ui_mut());
        }
    }

    /// What the host picker does with what the widgets ask, if it is open
    /// and it is the picker's: `false` if it isn't.
    pub(super) fn host_picker_action(
        &mut self,
        action: &UiAction,
        surface: &mut dyn Surface,
    ) -> bool {
        let Some(picker) = &mut self.host_picker else {
            return false;
        };
        let Some(next) = picker.action(action, self.view.ui_mut()) else {
            return false;
        };
        surface.request_redraw();
        match next {
            PickerNext::Open => {}
            PickerNext::Close => self.close_host_picker(surface),
            PickerNext::Quit => {
                self.close_host_picker(surface);
                self.requests.push(WindowRequest::Quit);
            }
            PickerNext::Connect(host) => {
                self.close_host_picker(surface);
                self.requests.push(WindowRequest::OpenTabOn(host));
            }
        }
        true
    }

    /// After typing into the picker's field: its list follows the query.
    /// Closed by something else meanwhile, it is forgotten.
    pub(super) fn sync_host_picker(&mut self) {
        let Some(picker) = &mut self.host_picker else {
            return;
        };
        let ui = self.view.ui_mut();
        if ui.picker().is_none() && ui.dialog().is_none() {
            self.host_picker = None;
            return;
        }
        picker.sync(ui);
    }

    fn close_host_picker(&mut self, surface: &mut dyn Surface) {
        if self.host_picker.take().is_some() {
            self.view.ui_mut().close_overlay();
            self.view.invalidate();
            surface.request_redraw();
        }
    }
}
