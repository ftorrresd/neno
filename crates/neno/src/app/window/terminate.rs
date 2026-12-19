//! Ending a Session on purpose ("Terminate session"), and showing where the
//! config file is ("Show config file location").
//!
//! Terminating asks the Host first whether the Tab's shell waits at its
//! prompt (its shell integration reported one and nothing it started has
//! the terminal; `SessionSummary::at_prompt`). If it does, the Session is
//! terminated at once; otherwise, a program may still be running in it,
//! or the Host can't tell (a shell without an integration, an older
//! `neno-server`), and a dialog asks first. The Tab closes when its
//! Session Ends, as for any Session that Ends.

use std::path::PathBuf;

use neno_platform::Clipboard;
use neno_render::ui::{Banner, BannerKind, Dialog, DialogButton};

use super::super::core::Message;
use super::super::surface::Surface;
use super::Window;
use super::dialogs::OpenDialog;

/// The confirmation's buttons.
const TERMINATE: &str = "terminate";
const CANCEL: &str = "cancel";
/// The config file dialog's buttons.
const COPY_PATH: &str = "copy-path";
const CLOSE: &str = "close";

/// A dialog this module opened, and what its buttons act on.
pub(super) enum WindowDialog {
    /// Asks whether to terminate Tab `tab`'s Session `session_id`.
    Terminate { tab: u64, session_id: String },
    /// Shows the config file's path.
    ConfigPath(PathBuf),
    /// An Update, a Move or lost Sessions (`releases.rs`).
    Release(super::releases::Asking),
    /// Whether to replace a Transfer's existing destination
    /// (`transfers.rs`).
    Overwrite(neno_client_core::transfer::TransferId),
}

impl Window {
    /// "Terminate session" for Tab `id`: ends its Session at once when its
    /// shell waits at its prompt, else after asking.
    pub(super) fn terminate(&mut self, id: u64) {
        let Some((session_id, link)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == id)
            .and_then(|tab| Some((tab.session_id()?.to_owned(), tab.connection().link())))
        else {
            // Its Session hasn't started yet.
            return;
        };
        let Some(link) = link else {
            return;
        };
        let inbox = self.inbox.clone();
        self.core.runtime.spawn(async move {
            let result = link.list_sessions().await.map(|sessions| {
                sessions
                    .iter()
                    .find(|session| session.session_id == session_id)
                    .is_some_and(|session| session.at_prompt)
            });
            inbox.post(Message::TerminateChecked {
                tab: id,
                session_id,
                result,
            });
        });
    }

    /// The Host said whether Tab `tab`'s shell waits at its prompt.
    pub(super) fn terminate_checked(
        &mut self,
        tab: u64,
        session_id: String,
        result: Result<bool, String>,
        surface: &mut dyn Surface,
    ) {
        let Some(label) = self
            .tabs
            .iter()
            .find(|t| t.id == tab && t.session_id() == Some(session_id.as_str()))
            .map(|t| t.label())
        else {
            // The Tab went meanwhile.
            return;
        };
        let doubt = match result {
            Ok(true) => {
                self.end_session(tab, session_id);
                return;
            }
            Ok(false) => format!("A program is still running in “{label}”, or neno can't tell."),
            Err(error) => format!(
                "neno couldn't ask {} whether a program is still running in “{label}”: {error}",
                self.tab_host_name(tab)
            ),
        };
        let dialog = Dialog::new("Terminate session?")
            .with_body(format!(
                "{doubt}\nTerminating the Session ends every program in it and its shell; its \
                 screen and scrollback are gone for good. Closing the Tab instead keeps it \
                 running on {}.",
                self.tab_host_name(tab)
            ))
            .with_button(DialogButton::new(CANCEL, "Cancel").as_cancel())
            .with_button(DialogButton::new(TERMINATE, "Terminate").as_default());
        self.open_window_dialog(WindowDialog::Terminate { tab, session_id }, dialog, surface);
    }

    /// What the user sees for the Host of Tab `tab` (else the current
    /// one's).
    fn tab_host_name(&self, tab: u64) -> String {
        (self.tabs.iter())
            .find(|t| t.id == tab)
            .map_or(self.current(), |t| t.connection())
            .display_name()
    }

    /// Terminates Tab `tab`'s Session on the Host. Its Tab closes when the
    /// Session Ends.
    fn end_session(&mut self, tab: u64, session_id: String) {
        // The Tab's Host; the Session goes even if its Tab closed while
        // the question was open.
        let connection = (self.tabs.iter())
            .find(|t| t.id == tab)
            .map_or(self.current(), |t| t.connection());
        let Some(link) = connection.link() else {
            return;
        };
        let inbox = self.inbox.clone();
        self.core.runtime.spawn(async move {
            let result = link.terminate_session(&session_id).await;
            inbox.post(Message::Terminated { tab, result });
        });
    }

    /// Terminating Tab `tab`'s Session finished.
    pub(super) fn terminated(
        &mut self,
        tab: u64,
        result: Result<(), String>,
        surface: &mut dyn Surface,
    ) {
        let Err(error) = result else {
            return;
        };
        let label = self
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .map_or_else(|| "the Session".to_owned(), |t| format!("“{}”", t.label()));
        let what = format!("Could not terminate {label} on {}", self.tab_host_name(tab));
        eprintln!("neno: {what}: {error}");
        let id = self.next_banner_id();
        self.show_banner(
            Banner::new(id, BannerKind::Warning, format!("{what}: {error}")).dismissible(),
            surface,
        );
    }

    /// "Show config file location": a dialog with the config file's path,
    /// whose default button copies it.
    pub(super) fn show_config_path(&mut self, surface: &mut dyn Surface) {
        let Some(path) = self
            .config_path
            .clone()
            .or_else(neno_client_core::config::default_path)
        else {
            let dialog = Dialog::new("Config file")
                .with_body(
                    "neno can't tell where its config file is: neither XDG_CONFIG_HOME nor \
                     HOME is set.",
                )
                .with_button(DialogButton::new(CLOSE, "Close").as_cancel());
            self.open_window_dialog(WindowDialog::ConfigPath(PathBuf::new()), dialog, surface);
            return;
        };
        let mut body = "neno reads its settings from this file and applies them when it is \
                        saved. `neno config check` checks it."
            .to_owned();
        if !path.exists() {
            body.push_str("\nIt doesn't exist yet: neno uses its defaults until you create it.");
        }
        let dialog = Dialog::new("Config file")
            .with_body(body)
            .with_detail(path.to_string_lossy())
            .with_button(DialogButton::new(CLOSE, "Close").as_cancel())
            .with_button(DialogButton::new(COPY_PATH, "Copy path").as_default());
        self.open_window_dialog(WindowDialog::ConfigPath(path), dialog, surface);
    }

    /// Opens `dialog` in place of any other dialog or menu.
    pub(super) fn open_window_dialog(
        &mut self,
        purpose: WindowDialog,
        dialog: Dialog,
        surface: &mut dyn Surface,
    ) {
        self.open_dialog(OpenDialog::Window(purpose), dialog, surface);
    }

    /// A button of a dialog this module opened (`""`: cancelled), once
    /// it is closed.
    pub(super) fn window_dialog_answered(
        &mut self,
        dialog: WindowDialog,
        button: &str,
        surface: &mut dyn Surface,
    ) {
        match (dialog, button) {
            (WindowDialog::Terminate { tab, session_id }, TERMINATE) => {
                self.end_session(tab, session_id);
            }
            (WindowDialog::ConfigPath(path), COPY_PATH) => {
                surface.set_clipboard(Clipboard::Standard, path.to_string_lossy().into_owned());
            }
            (WindowDialog::Release(asking), button) => {
                self.release_dialog_pressed(asking, button, surface);
            }
            (WindowDialog::Overwrite(transfer), button) => {
                self.transfer_question_answered(transfer, button, surface);
            }
            _ => {}
        }
    }
}
