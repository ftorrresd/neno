//! A window's Tabs: opening one on a new Session or on a Session from the
//! new-tab menu, switching, closing (which Detaches), Tabs closing when
//! their Session Ends, and renaming a Tab's Session on the Host.

use std::collections::HashSet;

use neno_client_core::bridge::SessionSummary;
use neno_client_core::bridge::{AttachOptions, AttachedSession, NewSession, SessionState};
use neno_client_core::releases::{Availability, MoveOffer};
use neno_commands::ids;
use neno_proto::MAX_SESSION_NAME_LEN;
use neno_render::Rect;
use neno_render::ui::{
    Banner, BannerKind, Dialog, DialogButton, DialogField, ListPicker, PickerItem, PickerOutcome,
    PickerPlacement, TabItem, TextField,
};

use super::super::core::Message;
use super::super::surface::Surface;
use super::super::tab::Tab;
use super::{Connection, Link, Next, WindowDialog};

/// The rename dialog's buttons.
const RENAME: &str = "rename";
const CANCEL: &str = "cancel";

/// How a Tab gets its Session.
pub(super) enum Start {
    /// A new Session.
    New,
    /// One of the Host's Sessions: a detached one, or an Interrupted one,
    /// which attaching Recovers.
    Attach {
        session_id: String,
        name: Option<String>,
    },
}

/// The open new-tab menu: the Host's detached and Interrupted Sessions,
/// then "New session". Its rows are `entries`, in order.
pub(super) struct NewTabMenu {
    /// Which menu this is (a Session list for an older one is dropped).
    number: u64,
    entries: Vec<Entry>,
}

/// A row of the new-tab menu.
enum Entry {
    /// The Session list hasn't come yet, or couldn't be had.
    Note,
    /// A Session to attach.
    Session {
        session_id: String,
        name: Option<String>,
        /// Its row: its name, else its working directory.
        title: String,
        interrupted: bool,
        /// Why this neno can't attach it (its Release), if it can't.
        unavailable: Option<String>,
        /// It raised an Alert while detached.
        alert: bool,
    },
    /// Move the Session above onto the Release new Sessions use.
    Move(MoveOffer),
    /// A new Session.
    New,
}

impl Connection {
    /// Opens a Tab on a new Session and shows it.
    pub(super) fn open_new_tab(&mut self, surface: &mut dyn Surface) {
        let _ = self.open_tab(Start::New, surface);
    }

    /// Opens a Tab, at the end of the strip, and shows it. Its Session
    /// starts or attaches on the client core. `None` while the Host isn't
    /// connected.
    pub(super) fn open_tab(&mut self, start: Start, surface: &mut dyn Surface) -> Option<u64> {
        let Link::Connected(link) = &self.link else {
            return None;
        };
        let link = link.clone();
        let id = self.next_tab;
        self.next_tab += 1;
        let host = &self.host.name;
        let tab = match &start {
            Start::New => Tab::new(id, None, None, format!("Starting a new Session on {host}…")),
            Start::Attach { session_id, name } => Tab::new(
                id,
                Some(session_id.clone()),
                name.clone(),
                format!("Attaching the Session on {host}…"),
            ),
        };
        self.tabs.push(tab);
        self.activate(id, surface);

        let grid = self.grid;
        let options = self.attach_options();
        let inbox = self.inbox.clone();
        self.core.runtime.spawn(async move {
            let result = async {
                let session_id = match start {
                    Start::New => {
                        let new = NewSession {
                            cols: grid.cols,
                            rows: grid.rows,
                            ..NewSession::default()
                        };
                        link.create_session(&new).await?.session_id
                    }
                    Start::Attach { session_id, .. } => session_id,
                };
                link.attach(&session_id, options).await
            }
            .await
            .map(Box::new);
            inbox.post(Message::Attached { tab: id, result });
        });
        Some(id)
    }

    /// How the window's Tabs attach their Sessions: at the window's grid,
    /// with its presentation facts, waking it on activity.
    pub(super) fn attach_options(&self) -> AttachOptions {
        AttachOptions {
            cols: self.grid.cols,
            rows: self.grid.rows,
            presentation: Some(self.presentation()),
            on_activity: Some(self.inbox.wake()),
        }
    }

    /// A Tab's Session is attached.
    pub(super) fn attached(
        &mut self,
        tab: u64,
        session: Box<AttachedSession>,
        surface: &mut dyn Surface,
    ) {
        let (grid, colors) = (self.grid, self.colors.clone());
        match self.tabs.iter_mut().find(|t| t.id == tab) {
            Some(found) => {
                found.adopt(session, grid, &colors);
                if self.active == Some(tab) {
                    self.view.invalidate();
                }
                self.show_tabs();
                surface.request_redraw();
            }
            // Its Tab is gone: leave the Session detached.
            None => self.detach_later(session),
        }
    }

    /// A Tab's Session couldn't be started or attached: the Tab goes, and
    /// the window says why.
    pub(super) fn attach_failed(&mut self, tab: u64, error: &str, surface: &mut dyn Surface) {
        let Some(index) = self.tabs.iter().position(|t| t.id == tab) else {
            return;
        };
        let what = match self.tabs[index].session_id() {
            Some(_) => format!(
                "Could not attach {} on {}",
                self.tabs[index].label(),
                self.host.name
            ),
            None => format!("Could not start a Session on {}", self.host.name),
        };
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            // Nothing else to show: the window stays open to say why.
            self.active = None;
            self.show_tabs();
            self.show_failure(&what, error, surface);
            return;
        }
        if self.active == Some(tab) {
            let next = self.tabs[index.min(self.tabs.len() - 1)].id;
            self.activate(next, surface);
        }
        self.show_tabs();
        eprintln!("neno: {what}: {error}");
        let id = self.next_banner;
        self.next_banner += 1;
        self.show_banner(
            Banner::new(id, BannerKind::Warning, format!("{what}: {error}")).dismissible(),
            surface,
        );
    }

    /// Shows the Tab `id`.
    pub(super) fn activate(&mut self, id: u64, surface: &mut dyn Surface) {
        if self.active != Some(id) {
            self.active = Some(id);
            self.view.invalidate();
            self.show_notice();
        }
        self.show_tabs();
        surface.request_redraw();
    }

    /// Shows the Tab `step` places right (negative: left) of the active
    /// one, going round at the ends.
    pub(super) fn cycle_tabs(&mut self, step: isize, surface: &mut dyn Surface) {
        let Some(index) = self.tabs.iter().position(|t| Some(t.id) == self.active) else {
            return;
        };
        let count = self.tabs.len() as isize;
        let next = (index as isize + step).rem_euclid(count) as usize;
        let id = self.tabs[next].id;
        self.activate(id, surface);
    }

    /// Closes a Tab: its Session is detached and keeps running on the
    /// Host. Closing the last Tab closes the window.
    pub(super) fn close_tab(&mut self, id: u64, surface: &mut dyn Surface) -> Next {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return Next::Open;
        };
        if let Some(session) = tab.take_session() {
            self.detach_later(session);
        }
        self.remove_tab(id, surface)
    }

    /// Takes a Tab out of the strip (its Session detached or Ended). The
    /// Tab that takes its place is shown; with none left, the window
    /// closes.
    pub(super) fn remove_tab(&mut self, id: u64, surface: &mut dyn Surface) -> Next {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return Next::Open;
        };
        self.tabs.remove(index);
        if self.renaming == Some(id) {
            self.renaming = None;
            self.view.ui_mut().close_overlay();
        }
        if self.tabs.is_empty() {
            self.active = None;
            return Next::Close;
        }
        if self.active == Some(id) {
            let next = self.tabs[index.min(self.tabs.len() - 1)].id;
            self.activate(next, surface);
        } else {
            self.show_tabs();
        }
        surface.request_redraw();
        Next::Open
    }

    /// Puts the Tabs in the title bar: their labels, Alert markers, and
    /// the active one. The Tab the user is looking at loses its marker.
    pub(super) fn show_tabs(&mut self) {
        self.clear_seen_alert();
        let items: Vec<TabItem> = self
            .tabs
            .iter()
            .map(|tab| {
                TabItem::new(tab.id, tab.label())
                    .with_alert(tab.alert)
                    .with_read_only(tab.read_only())
            })
            .collect();
        let bar = self.view.ui().title_bar();
        let (same_tabs, same_active) = (bar.tabs() == items, bar.active() == self.active);
        if !same_tabs {
            self.view.ui_mut().title_bar_mut().set_tabs(items);
        }
        if !same_active || !same_tabs {
            let active = self.active;
            self.view.ui_mut().title_bar_mut().set_active(active);
        }
    }

    // Renaming --------------------------------------------------------------

    /// Asks for a new name for a Tab's Session in a dialog (a
    /// double-click on the Tab; the rename command asks in the palette's
    /// box instead).
    pub(super) fn start_rename(&mut self, id: u64, surface: &mut dyn Surface) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return;
        };
        if !tab.is_attached() {
            return;
        }
        let mut field = TextField::new().with_placeholder(tab.title().unwrap_or("No name"));
        field.set_text(tab.name().unwrap_or(""));
        let dialog = Dialog::new("Rename session")
            .with_body(format!(
                "The name is kept on {}, so every computer shows it. Leave it empty to \
                 show the terminal's title instead.",
                self.host.name
            ))
            .with_field(DialogField::new("Name:", field))
            .with_button(DialogButton::new(CANCEL, "Cancel").as_cancel())
            .with_button(DialogButton::new(RENAME, "Rename").as_default());
        self.menu = None;
        self.close_palette(surface);
        self.displace_window_dialog();
        self.renaming = Some(id);
        self.view.ui_mut().open_dialog(dialog);
        surface.request_redraw();
    }

    /// A button of the open dialog.
    pub(super) fn dialog_pressed(&mut self, button: &str, surface: &mut dyn Surface) {
        if self.login_dialog_pressed(Some(button), surface)
            || self.approval_pressed(Some(button), surface)
            || self.run_again_pressed(Some(button), surface)
            || self.drop_question_answered(button, surface)
        {
            return;
        }
        if self.dialog.is_some() {
            self.window_dialog_pressed(button, surface);
            return;
        }
        match (self.renaming, button) {
            (Some(id), RENAME) => self.rename(id, surface),
            _ => self.close_dialog(surface),
        }
    }

    /// The open dialog was cancelled (Escape): as its cancel button.
    pub(super) fn dialog_cancelled(&mut self, surface: &mut dyn Surface) {
        // Declining an Update is an answer too, and so is not copying a
        // Transfer over an existing file.
        if matches!(
            self.dialog,
            Some(WindowDialog::Release(_) | WindowDialog::Overwrite(_))
        ) {
            self.window_dialog_pressed("", surface);
        } else {
            self.close_dialog(surface);
        }
    }

    pub(super) fn close_dialog(&mut self, surface: &mut dyn Surface) {
        if self.login_dialog_pressed(None, surface)
            || self.approval_pressed(None, surface)
            || self.run_again_pressed(None, surface)
        {
            return;
        }
        self.renaming = None;
        self.drops.question = None;
        let closed = self.dialog.take();
        self.view.ui_mut().close_overlay();
        surface.request_redraw();
        // An overwrite question closed without an answer: the file isn't
        // copied.
        if let Some(WindowDialog::Overwrite(transfer)) = closed {
            self.transfer_question_answered(transfer, "", surface);
        }
    }

    /// Renames the Tab's Session to what the rename dialog says. The Tab
    /// shows the new name when the Host confirms it.
    fn rename(&mut self, id: u64, surface: &mut dyn Surface) {
        let name = self
            .view
            .ui()
            .dialog()
            .and_then(|dialog| dialog.field_text(0))
            .unwrap_or_default()
            .to_owned();
        match self.rename_session(id, &name) {
            Err(error) => {
                if let Some(dialog) = self.view.ui_mut().dialog_mut() {
                    dialog.set_error(Some(error));
                }
                surface.request_redraw();
            }
            Ok(()) => self.close_dialog(surface),
        }
    }

    /// Renames the Tab's Session on the Host, so every Client shows the
    /// name; an empty name shows the terminal's title instead. The Tab
    /// shows the new name when the Host confirms it. The error says why
    /// it can't, for the user.
    pub(super) fn rename_session(&mut self, id: u64, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.len() > MAX_SESSION_NAME_LEN {
            return Err(format!(
                "A name is at most {MAX_SESSION_NAME_LEN} bytes long."
            ));
        }
        match self
            .tabs
            .iter_mut()
            .find(|t| t.id == id)
            .and_then(Tab::attached)
        {
            Some(session) => session.rename(name).map_err(|e| e.to_string()),
            None => Err("The Session isn't attached now.".to_owned()),
        }
    }

    // The new-tab menu -----------------------------------------------------

    /// Opens the new-tab menu below `below` (its button): "New session",
    /// and above it the Host's detached and Interrupted Sessions once
    /// they are listed.
    pub(super) fn open_new_tab_menu(&mut self, below: Rect, surface: &mut dyn Surface) {
        self.menus += 1;
        let number = self.menus;
        let mut entries = Vec::new();
        if let Link::Connected(link) = &self.link {
            entries.push(Entry::Note);
            let link = link.clone();
            let inbox = self.inbox.clone();
            self.core.runtime.spawn(async move {
                let result = link.list_sessions().await;
                inbox.post(Message::Sessions {
                    menu: number,
                    result,
                });
            });
        }
        entries.push(Entry::New);
        let mut picker = ListPicker::menu();
        picker.set_items(self.menu_items(&entries, Some("Looking for detached sessions…")));
        picker.set_selected(entries.len() - 1);
        self.renaming = None;
        self.close_palette(surface);
        self.displace_window_dialog();
        self.menu = Some(NewTabMenu { number, entries });
        self.view
            .ui_mut()
            .open_picker(picker, PickerPlacement::Below(below));
        surface.request_redraw();
    }

    /// The Host's Sessions came, for the new-tab menu opened `number`th.
    pub(super) fn listed(
        &mut self,
        number: u64,
        result: Result<Vec<SessionSummary>, String>,
        surface: &mut dyn Surface,
    ) {
        if self.menu.as_ref().is_none_or(|menu| menu.number != number) {
            return;
        }
        let (mut entries, note) = match result {
            Ok(sessions) => (self.detached(&sessions), None),
            Err(error) => (
                vec![Entry::Note],
                Some(format!("Could not list the sessions: {error}")),
            ),
        };
        entries.push(Entry::New);
        let items = self.menu_items(&entries, note.as_deref());
        let selected = entries.len() - 1;
        if let Some(picker) = self.view.ui_mut().picker_mut() {
            picker.set_items(items);
            picker.set_selected(selected);
        }
        if let Some(menu) = &mut self.menu {
            menu.entries = entries;
        }
        surface.request_redraw();
    }

    /// The Sessions the new-tab menu offers (see
    /// [`Connection::detached_sessions`]). Those this neno can't attach
    /// say why (their Release is too new, or too old) and can't be picked;
    /// one on an older Release is followed by its Move.
    fn detached(&self, sessions: &[SessionSummary]) -> Vec<Entry> {
        let link = match &self.link {
            Link::Connected(link) => Some(link),
            _ => None,
        };
        self.detached_sessions(sessions)
            .into_iter()
            .flat_map(|session| {
                let availability = link.map(|link| link.availability(&session.release_id));
                let interrupted = session.state == SessionState::Interrupted;
                // An Interrupted Session on an older Release is Recovered
                // onto the newest one when attached.
                let unavailable = availability
                    .filter(|a| !a.is_attachable())
                    .filter(|a| !(interrupted && matches!(a, Availability::BelowFloor { .. })))
                    .map(|a| match a {
                        Availability::BelowFloor { .. } => "too old for this neno".to_owned(),
                        other => other.to_string(),
                    });
                let entry = Entry::Session {
                    session_id: session.session_id.clone(),
                    name: session.name.clone(),
                    title: session_title(session),
                    interrupted,
                    unavailable,
                    alert: !session.alerts.is_empty(),
                };
                let offer = link.and_then(|link| link.move_offer(session));
                std::iter::once(entry).chain(offer.map(Entry::Move))
            })
            .collect()
    }

    /// The Sessions a window offers to attach (the new-tab menu, the
    /// command palette): detached (nobody attached) and Interrupted ones
    /// that no Tab of this window shows, oldest first (to the second;
    /// then by ID).
    pub(super) fn detached_sessions<'a>(
        &self,
        sessions: &'a [SessionSummary],
    ) -> Vec<&'a SessionSummary> {
        let shown: HashSet<&str> = self.tabs.iter().filter_map(Tab::session_id).collect();
        let mut sessions: Vec<&SessionSummary> = sessions.iter().collect();
        sessions.sort_by(|a, b| (a.created_at, &a.session_id).cmp(&(b.created_at, &b.session_id)));
        sessions
            .into_iter()
            .filter(|session| !shown.contains(session.session_id.as_str()))
            .filter(|session| match session.state {
                SessionState::Interrupted => true,
                // An older Host doesn't say how many are attached.
                SessionState::Running => session.attachers.is_none_or(|n| n == 0),
                _ => false,
            })
            .collect()
    }

    /// Opens a Tab on one of the Host's Sessions: a detached one, or an
    /// Interrupted one, which attaching Recovers.
    pub(super) fn attach_in_new_tab(
        &mut self,
        session_id: String,
        name: Option<String>,
        surface: &mut dyn Surface,
    ) {
        self.open_tab(Start::Attach { session_id, name }, surface);
    }

    fn menu_items(&self, entries: &[Entry], note: Option<&str>) -> Vec<PickerItem> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Note => PickerItem::new(note.unwrap_or_default()).disabled(true),
                Entry::Session {
                    title,
                    interrupted,
                    unavailable,
                    alert,
                    ..
                } => match unavailable {
                    Some(why) => PickerItem::new(title.as_str())
                        .with_detail(why.as_str())
                        .disabled(true)
                        .with_alert(*alert),
                    None => PickerItem::new(title.as_str())
                        .with_detail(if *interrupted {
                            "interrupted"
                        } else {
                            "detached"
                        })
                        .with_alert(*alert),
                },
                Entry::Move(offer) => PickerItem::new(format!("  {}", offer.action()))
                    .with_detail(format!("from {}", offer.from)),
                Entry::New => {
                    let item = PickerItem::new("New session");
                    match self.commands.bindings().shown_key(ids::TAB_NEW) {
                        Some(key) => item.with_detail(key.to_string()),
                        None => item,
                    }
                }
            })
            .collect()
    }

    /// What the new-tab menu's user did.
    pub(super) fn menu_outcome(&mut self, outcome: PickerOutcome, surface: &mut dyn Surface) {
        match outcome {
            PickerOutcome::Accepted(index) => {
                let Some(menu) = self.menu.take() else {
                    return;
                };
                self.view.ui_mut().close_overlay();
                surface.request_redraw();
                match menu.entries.into_iter().nth(index) {
                    Some(Entry::New) => self.open_new_tab(surface),
                    Some(Entry::Move(offer)) => self.confirm_move(offer, None, surface),
                    Some(Entry::Session {
                        unavailable: Some(_),
                        ..
                    }) => {}
                    Some(Entry::Session {
                        session_id, name, ..
                    }) => {
                        let _ = self.open_tab(Start::Attach { session_id, name }, surface);
                    }
                    Some(Entry::Note) | None => {}
                }
            }
            PickerOutcome::Cancelled => {
                self.menu = None;
                self.view.ui_mut().close_overlay();
                surface.request_redraw();
            }
            _ => {}
        }
    }
}

/// How a Session is shown in a list: its name, else its working
/// directory.
pub(super) fn session_title(session: &SessionSummary) -> String {
    session
        .name
        .clone()
        .or_else(|| session.cwd.as_ref().map(|cwd| cwd.display().to_string()))
        .unwrap_or_else(|| format!("Session {}", session.session_id))
}
