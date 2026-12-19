//! The window's dialog: one owner for what the dialog on screen asks.
//!
//! [`Window::dialog`] holds the purpose of the dialog on screen, and
//! nothing else does: every dialog opens through
//! [`Window::open_dialog`], and its buttons, Escape and closing all go
//! through [`Window::dialog_answered`], which hands the answer to the
//! purpose's own handler. So a dialog's purpose can't outlive it and
//! answer a later dialog's buttons.
//!
//! One dialog shows at a time. The login comes first: a dialog that opens
//! while the login asks something waits until it has its answer, and a
//! login question pushes aside the dialog on screen. A dialog pushed aside
//! (by the login, or by a menu or the palette) is asked again once nothing
//! is open, not lost and not answered: the login's questions go back to
//! the front of their queue, an overwrite question to the Transfers',
//! a Recipe's approval is asked again while its part waits, and the
//! others wait in [`Window::deferred`]. A rename dialog isn't kept:
//! the user can start it again. A changed host key's dialog isn't either:
//! its banner opens it again.

use neno_render::ui::Dialog;

use super::super::surface::Surface;
use super::Window;
use super::drops::DropQuestion;
use super::login::Asking;
use super::run_again::RunAgain;
use super::terminate::WindowDialog;

/// What the dialog on screen asks, and so where its answer goes.
pub(super) enum OpenDialog {
    /// A question of the login, or a changed host key (`login.rs`).
    Login(Asking),
    /// The new name of Tab `0`'s Session (`tabs.rs`).
    Rename(u64),
    /// Terminate's confirmation, the config file's location, an Update,
    /// Move or lost Sessions, or an overwrite question.
    Window(WindowDialog),
    /// Whether to Drop folders or very large files (`drops.rs`).
    Drop(DropQuestion),
    /// Whether to run the commands of the Recipe part `0` (`recipes.rs`).
    Approval(u64),
    /// Whether to run a Recipe Tab's commands again (`run_again.rs`).
    RunAgain(RunAgain),
}

impl Window {
    /// Opens `dialog`, which asks `purpose`, in place of any menu or the
    /// palette and of any dialog, which is asked again later (see the
    /// module docs). While the login asks something, `dialog` waits
    /// instead.
    pub(super) fn open_dialog(
        &mut self,
        purpose: OpenDialog,
        dialog: Dialog,
        surface: &mut dyn Surface,
    ) {
        if matches!(self.dialog, Some(OpenDialog::Login(_)))
            && !matches!(purpose, OpenDialog::Login(_))
        {
            self.set_aside(purpose, Some(dialog));
            return;
        }
        self.set_dialog_aside();
        self.menu = None;
        self.host_picker = None;
        self.close_palette(surface);
        self.view.ui_mut().close_overlay();
        self.view.ui_mut().open_dialog(dialog);
        self.dialog = Some(purpose);
        surface.request_redraw();
    }

    /// The dialog on screen makes way for something else (a menu, the
    /// palette, another dialog): it is asked again once nothing is open.
    pub(super) fn set_dialog_aside(&mut self) {
        let Some(purpose) = self.dialog.take() else {
            return;
        };
        let dialog = self.view.ui_mut().take_dialog();
        self.set_aside(purpose, dialog);
    }

    /// Keeps a dialog that can't show now, to ask it later.
    fn set_aside(&mut self, purpose: OpenDialog, dialog: Option<Dialog>) {
        match (purpose, dialog) {
            (OpenDialog::Login(Asking::Prompt(prompt)), _) => self.waiting.push_front(*prompt),
            (OpenDialog::Window(WindowDialog::Overwrite(transfer)), _) => {
                self.transfers.asking.push_front(transfer);
            }
            // Asked again while its part waits; the user starts these
            // again, or the banner does.
            (
                OpenDialog::Approval(_)
                | OpenDialog::Rename(_)
                | OpenDialog::Login(Asking::ChangedKey(..)),
                _,
            ) => {}
            (purpose, Some(dialog)) => self.deferred.push_back((purpose, dialog)),
            (_, None) => {}
        }
    }

    /// The dialog on screen was answered: `button` pressed, or `None` for
    /// Escape or closing it without an answer, which is each dialog's
    /// cancel. The dialog's handler closes it (or keeps it open, with an
    /// error); then the next waiting dialog, if any, shows.
    pub(super) fn dialog_answered(&mut self, button: Option<&str>, surface: &mut dyn Surface) {
        let Some(purpose) = self.dialog.take() else {
            // Not one of ours: nothing waits for its answer.
            self.view.ui_mut().close_overlay();
            surface.request_redraw();
            self.show_next_dialog(surface);
            return;
        };
        match purpose {
            OpenDialog::Login(asking) => self.login_answered(asking, button),
            OpenDialog::Rename(tab) => self.rename_answered(tab, button, surface),
            OpenDialog::Window(dialog) => {
                self.close_dialog_overlay(surface);
                self.window_dialog_answered(dialog, button.unwrap_or(""), surface);
            }
            OpenDialog::Drop(question) => {
                self.close_dialog_overlay(surface);
                self.drop_question_answered(question, button);
            }
            OpenDialog::Approval(part) => {
                self.close_dialog_overlay(surface);
                self.approval_answered(part, button, surface);
            }
            OpenDialog::RunAgain(run) => {
                self.close_dialog_overlay(surface);
                self.run_again_answered(run, button, surface);
            }
        }
        self.view.invalidate();
        surface.request_redraw();
        self.show_next_dialog(surface);
    }

    /// Takes the dialog off the screen (its purpose already taken).
    pub(super) fn close_dialog_overlay(&mut self, surface: &mut dyn Surface) {
        if self.view.ui().dialog().is_some() {
            self.view.ui_mut().close_overlay();
        }
        surface.request_redraw();
    }

    /// Closes the dialog on screen if `gone` says its purpose went (its
    /// Tab closed, its question was given up). The next dialog shows when
    /// the window has handled what it was doing
    /// ([`Window::show_next_dialog`]).
    pub(super) fn close_dialog_if(
        &mut self,
        gone: impl FnOnce(&OpenDialog) -> bool,
        surface: &mut dyn Surface,
    ) {
        if self.dialog.as_ref().is_some_and(gone) {
            self.dialog = None;
            self.close_dialog_overlay(surface);
        }
    }

    /// Shows the dialog that waits longest, by kind: the login's questions
    /// first, then dialogs pushed aside, a Recipe's approval, and the
    /// Transfers' overwrite questions. Nothing while something is open.
    pub(super) fn show_next_dialog(&mut self, surface: &mut dyn Surface) {
        if self.dialog.is_some() || self.view.ui().overlay().is_some() {
            return;
        }
        while let Some(prompt) = self.waiting.pop_front() {
            if self.show_prompt(prompt, surface) {
                return;
            }
        }
        if let Some((purpose, dialog)) = self.deferred.pop_front() {
            self.open_dialog(purpose, dialog, surface);
            return;
        }
        self.show_approval(surface);
        if self.dialog.is_none() {
            self.ask_next_question(surface);
        }
    }
}
