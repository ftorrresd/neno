//! The Host's Releases in its window (ADR 0009): the Update prompt when the
//! Host runs an older `neno-server` than this neno's, "Update required"
//! when it runs one older than this neno supports, the "Update
//! neno-server" command, Moving a Session onto the newer Release (after a
//! confirmation, since its programs end), and the Sessions that were lost
//! while the Host kept running (a logout, say), with what the Host's
//! doctor finds about it.
//!
//! The decisions are the client core's ([`HostLink::decision`],
//! [`MoveOffer`]); this module asks the user and shows what happened.
//! Recovery runs no command again: the worker brings back the screen and
//! a fresh shell, nothing else.

use neno_client_core::diagnostics::LogoutReport;
use neno_client_core::releases::{MoveOffer, UpdateDecision};
use neno_render::ui::{Banner, BannerKind, Dialog, DialogButton};

use super::super::core::Message;
use super::super::host_connection::HostName;
use super::super::surface::Surface;
use super::super::tab::Tab;
use super::Window;
use super::terminate::WindowDialog;

/// The banner saying how an Update went.
pub(super) const UPDATE_BANNER: u64 = 30;
/// The banner saying Sessions were lost while the Host kept running.
pub(super) const LOGOUT_BANNER: u64 = 37;
/// The banner saying a Move failed.
pub(super) const MOVE_BANNER: u64 = 38;

/// The logout banner's button.
pub(super) const DETAILS: &str = "details";

// The release dialogs' buttons.
const UPDATE: &str = "update";
const NOT_NOW: &str = "not-now";
const NEVER: &str = "never";
const MOVE: &str = "move";
const CANCEL: &str = "cancel";
const CLOSE: &str = "close";

/// What the open dialog, if it is one of this module's, asks.
pub(super) enum Asking {
    /// Whether to Update the Host (`required`: it must be, to be used).
    Update { required: bool },
    /// Whether to Move a Session, ending its programs; `tab` shows it.
    Move { offer: MoveOffer, tab: Option<u64> },
    /// Nothing: the details of the Sessions lost at a logout.
    LogoutReport,
}

impl Window {
    /// The Host is reached for the first time: asks about an Update if
    /// there is one to decide, and returns `true` then (the window's first
    /// Sessions wait for the answer, so they land on the Release the user
    /// chose); else asks the Host for Sessions lost while it kept running.
    pub(super) fn ask_about_update(&mut self, surface: &mut dyn Surface) -> bool {
        let connection = self.opening_connection().clone();
        let Some(link) = connection.link() else {
            return false;
        };
        let host = connection.display_name();
        match link.decision() {
            UpdateDecision::Ask {
                installed,
                update_to,
            } => {
                self.notice = format!(
                    "{host} runs neno-server {installed}; this neno comes with {update_to}."
                );
                let dialog = Dialog::new(format!("Update neno-server on {host}?"))
                    .with_body(format!(
                        "{host} runs neno-server {installed}. Updating installs \
                         neno-server {update_to} next to it: running Sessions keep running \
                         on {installed}, and new Sessions start on {update_to}. If you \
                         don't Update, new Sessions on {host} stay on {installed} too; the \
                         \"Update neno-server\" command Updates it later."
                    ))
                    .with_button(DialogButton::new(NEVER, "Don't ask again for this Host"))
                    .with_button(DialogButton::new(NOT_NOW, "Not now").as_cancel())
                    .with_button(DialogButton::new(UPDATE, "Update").as_default());
                self.ask(Asking::Update { required: false }, dialog, surface);
            }
            UpdateDecision::Required {
                installed,
                update_to,
                oldest_supported,
            } => {
                self.notice = format!(
                    "Update required: {host} runs neno-server {installed}, older than this \
                     neno supports ({oldest_supported} or newer).\n\nRun \"Update \
                     neno-server\" from the command palette to install {update_to}."
                );
                let dialog = Dialog::new("Update required")
                    .with_body(format!(
                        "{host} runs neno-server {installed}, which is older than this neno \
                         supports ({oldest_supported} or newer). Update it to {update_to} to \
                         use {host}. Sessions running on {installed} keep running, but this \
                         neno can't attach them: they are listed in the new-tab menu, where \
                         they can Move to {update_to}, ending their programs."
                    ))
                    .with_button(DialogButton::new(NOT_NOW, "Not now").as_cancel())
                    .with_button(DialogButton::new(UPDATE, "Update neno-server").as_default());
                self.ask(Asking::Update { required: true }, dialog, surface);
            }
            UpdateDecision::UpToDate | UpdateDecision::Declined { .. } => {
                self.report_lost_sessions();
                return false;
            }
        }
        self.show_notice();
        self.view.invalidate();
        surface.request_redraw();
        true
    }

    /// The "Update neno-server" command: Updates the Host (the one the
    /// window opened on while its first Tabs wait for the answer, else the
    /// current Tab's) whether or not it was asked about.
    pub(super) fn update_release(&mut self, surface: &mut dyn Surface) {
        let connection = self.opening_connection().clone();
        let Some(link) = connection.link() else {
            return;
        };
        let host = connection.name().clone();
        let text = format!("Updating neno-server on {}…", connection.display_name());
        if self.tabs.is_empty() {
            self.notice = text.clone();
            self.show_notice();
            self.view.invalidate();
        }
        self.show_banner(Banner::new(UPDATE_BANNER, BannerKind::Info, text), surface);
        let inbox = self.inbox.clone();
        self.core.runtime.spawn(async move {
            let result = link.update().await;
            inbox.post(Message::Updated { host, result });
        });
    }

    /// Updating the Host called `name` finished.
    pub(super) fn updated(
        &mut self,
        name: &HostName,
        result: Result<String, String>,
        surface: &mut dyn Surface,
    ) {
        let host = self.host_display_name(name);
        let opening = self.opening.as_ref() == Some(name);
        match result {
            Ok(release) => {
                let banner = Banner::new(
                    UPDATE_BANNER,
                    BannerKind::Info,
                    format!(
                        "neno-server {release} is installed on {host}: new Sessions start on \
                         it, and Sessions on older Releases can Move to it."
                    ),
                )
                .dismissible();
                self.show_banner(banner, surface);
                // A Host that had to be Updated shows its first Tab now.
                if opening {
                    self.report_lost_sessions();
                    self.start_sessions(surface);
                }
            }
            Err(error) => {
                let what = format!("Could not update neno-server on {host}");
                if opening {
                    let link = self.shown_host(name).and_then(|h| h.connection.link());
                    let required = link.is_some_and(|link| {
                        matches!(link.decision(), UpdateDecision::Required { .. })
                    });
                    if required {
                        self.show_failure(&what, &error, surface);
                        return;
                    }
                }
                eprintln!("neno: {what}: {error}");
                let banner = Banner::new(
                    UPDATE_BANNER,
                    BannerKind::Warning,
                    format!("{what}: {error}"),
                )
                .dismissible();
                self.show_banner(banner, surface);
                // Asked at connect: new Sessions stay on the Host's Release.
                if opening {
                    self.report_lost_sessions();
                    self.start_sessions(surface);
                }
            }
        }
    }

    /// The Update dialog's answer: `Some(never_ask)` declines it.
    fn decline_update(&mut self, never_ask: bool, surface: &mut dyn Surface) {
        let connection = self.opening_connection().clone();
        if let Some(link) = connection.link() {
            let host = connection.display_name();
            self.core.runtime.spawn(async move {
                if let Err(error) = link.decline_update(never_ask).await {
                    eprintln!("neno: {host}: could not remember the answer: {error}");
                }
            });
        }
        self.report_lost_sessions();
        self.start_sessions(surface);
    }

    // Moves ------------------------------------------------------------------

    /// The Move to offer for the Session the Tab `tab` shows, if it runs
    /// on an older Release than the one new Sessions use.
    pub(super) fn tab_move_offer(&self, tab: &Tab) -> Option<MoveOffer> {
        let link = tab.connection().link()?;
        tab.session()?;
        link.known_move_offer(tab.session_id()?)
    }

    /// The Move command: asks to Move the active Tab's Session.
    pub(super) fn start_move_of_active_tab(&mut self, surface: &mut dyn Surface) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let id = tab.id;
        if let Some(offer) = self.tab_move_offer(tab) {
            self.confirm_move(offer, Some(id), surface);
        }
    }

    /// Asks whether to Move a Session (shown in `tab`, or picked from the
    /// new-tab menu): its programs end.
    pub(super) fn confirm_move(
        &mut self,
        offer: MoveOffer,
        tab: Option<u64>,
        surface: &mut dyn Surface,
    ) {
        let dialog = Dialog::new(offer.action())
            .with_body(offer.warning())
            .with_button(DialogButton::new(CANCEL, "Cancel").as_cancel())
            .with_button(DialogButton::new(MOVE, "Move").as_default());
        self.ask(Asking::Move { offer, tab }, dialog, surface);
    }

    /// Moves a Session, then shows it in its Tab (a new one if it came from
    /// the new-tab menu), attached on its new Release.
    fn move_session(&mut self, offer: MoveOffer, tab: Option<u64>, surface: &mut dyn Surface) {
        let existing = tab.and_then(|id| self.tabs.iter().find(|t| t.id == id));
        let connection = existing.map_or(self.current(), |t| t.connection()).clone();
        let Some(link) = connection.link() else {
            return;
        };
        let notice = format!(
            "Moving the Session to neno-server {}; its programs stop…",
            offer.to
        );
        let existing = tab.filter(|id| self.tabs.iter().any(|t| t.id == *id));
        let id = match existing {
            Some(id) => {
                let tab = self.tabs.iter_mut().find(|t| t.id == id).expect("the Tab");
                tab.notice = notice;
                if let Some(session) = tab.take_session() {
                    connection.detach_later(&self.core, session);
                }
                id
            }
            None => {
                let id = self.next_tab;
                self.next_tab += 1;
                self.tabs.push(Tab::new(
                    id,
                    connection.clone(),
                    Some(offer.session_id.clone()),
                    None,
                    notice,
                ));
                id
            }
        };
        self.activate(id, surface);
        self.view.invalidate();
        self.show_notice();
        surface.request_redraw();
        let options = self.attach_options();
        let inbox = self.inbox.clone();
        let host = connection.name().clone();
        self.core.runtime.spawn(async move {
            let session_id = offer.session_id.clone();
            if let Err(error) = link.move_session(offer.clone().confirm()).await {
                inbox.post(Message::MoveFailed { offer, error });
            }
            // Moved or not, the Tab shows the Session where it runs now.
            let result = link.attach(&session_id, options).await.map(Box::new);
            inbox.post(Message::Attached {
                tab: id,
                host,
                result,
            });
        });
    }

    /// A Move failed.
    pub(super) fn move_failed(
        &mut self,
        offer: &MoveOffer,
        error: &str,
        surface: &mut dyn Surface,
    ) {
        let what = format!("Could not move the Session to neno-server {}", offer.to);
        eprintln!("neno: {what}: {error}");
        let banner =
            Banner::new(MOVE_BANNER, BannerKind::Warning, format!("{what}: {error}")).dismissible();
        self.show_banner(banner, surface);
    }

    // Sessions lost at a logout ---------------------------------------------

    /// Asks the Host the window opened on which Sessions were lost while
    /// it kept running.
    pub(super) fn report_lost_sessions(&mut self) {
        let connection = self.opening_connection().clone();
        let Some(link) = connection.link() else {
            return;
        };
        let inbox = self.inbox.clone();
        let host = connection.display_name();
        self.core.runtime.spawn(async move {
            match link.logout_report().await {
                Ok(Some(report)) => inbox.post(Message::LogoutReport { host, report }),
                Ok(None) => {}
                Err(error) => eprintln!("neno: {host}: could not check for lost Sessions: {error}"),
            }
        });
    }

    /// Shows that Sessions on `host` were lost while it kept running.
    pub(super) fn lost_sessions(
        &mut self,
        host: String,
        report: LogoutReport,
        surface: &mut dyn Surface,
    ) {
        let lost = match report.sessions.len() {
            1 => format!("A Session on {host} stopped while the Host kept running"),
            n => format!("{n} Sessions on {host} stopped while the Host kept running"),
        };
        let why = match report.causes().next() {
            Some(cause) => format!(": {}", cause.summary),
            None => ", and its doctor found no host policy that explains it".to_owned(),
        };
        let banner = Banner::new(LOGOUT_BANNER, BannerKind::Warning, format!("{lost}{why}"))
            .with_action(DETAILS, "Details")
            .dismissible();
        self.logout_report = Some((host, report));
        self.show_banner(banner, surface);
    }

    /// The details of the Sessions lost while the Host kept running.
    pub(super) fn show_lost_sessions(&mut self, surface: &mut dyn Surface) {
        let Some((host, report)) = &self.logout_report else {
            return;
        };
        let names: Vec<String> = report
            .sessions
            .iter()
            .map(|session| match &session.name {
                Some(name) => format!("{name} ({})", session.session_id),
                None => format!("Session {}", session.session_id),
            })
            .collect();
        let mut body = format!(
            "These Sessions on {host} stopped while the Host kept running: {}. Attaching \
             one Recovers it: its screen, working directory and command history come back \
             with a new shell; nothing that ran in it is started again.",
            names.join(", ")
        );
        let causes: Vec<String> = report
            .causes()
            .map(|cause| format!("{}\n{}", cause.summary, cause.explanation))
            .collect();
        if causes.is_empty() {
            body.push_str(
                "\n\nneno-server doctor found no host policy that ends processes at logout.",
            );
        } else {
            body.push_str("\n\n");
            body.push_str(&causes.join("\n\n"));
        }
        let dialog = Dialog::new("Sessions stopped")
            .with_body(body)
            .with_button(DialogButton::new(CLOSE, "OK").as_default());
        self.ask(Asking::LogoutReport, dialog, surface);
    }

    // Dialogs ----------------------------------------------------------------

    fn ask(&mut self, asking: Asking, dialog: Dialog, surface: &mut dyn Surface) {
        self.open_window_dialog(WindowDialog::Release(asking), dialog, surface);
    }

    /// A button of one of this module's dialogs (`""`: it was cancelled),
    /// once it is closed.
    pub(super) fn release_dialog_pressed(
        &mut self,
        asking: Asking,
        button: &str,
        surface: &mut dyn Surface,
    ) {
        match (asking, button) {
            (Asking::Update { .. }, UPDATE) => self.update_release(surface),
            (Asking::Update { required: false }, NEVER) => self.decline_update(true, surface),
            (Asking::Update { required: false }, _) => self.decline_update(false, surface),
            (Asking::Update { required: true }, _) => {}
            (Asking::Move { offer, tab }, MOVE) => self.move_session(offer, tab, surface),
            (Asking::Move { .. } | Asking::LogoutReport, _) => {}
        }
    }
}
