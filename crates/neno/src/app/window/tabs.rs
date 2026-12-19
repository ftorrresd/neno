//! A window's Tabs: opening one on a new Session or on a Session from the
//! new-tab menu, switching, closing (which Detaches), Tabs closing when
//! their Session Ends, and renaming a Tab's Session on the Host.
//!
//! Each Host's Tabs stay together in the Tab row, in the order the Hosts
//! first appeared, under a header with the Host's name and its
//! Connection's state ([`Window::show_tabs`]); a new Tab joins its Host's
//! group. A Tab opened on a Host that isn't reached yet (chosen in the
//! host picker while it connects or logs in) shows where its Connection
//! is, and starts its Session once the Host is reached
//! ([`Window::host_reached`]).

use std::collections::HashSet;
use std::rc::Rc;

use neno_client_core::connection::ConnectionState;

use neno_client_core::bridge::SessionSummary;
use neno_client_core::bridge::{AttachOptions, AttachedSession, NewSession, SessionState};
use neno_client_core::releases::{Availability, MoveOffer};
use neno_commands::ids;
use neno_proto::MAX_SESSION_NAME_LEN;
use neno_render::Rect;
use neno_render::ui::{
    Banner, BannerKind, Dialog, DialogButton, DialogField, ListPicker, PickerItem, PickerOutcome,
    PickerPlacement, TabGroup, TabItem, TextField,
};

use super::super::core::Message;
use super::super::host_connection::HostConnection;
use super::super::surface::Surface;
use super::super::tab::Tab;
use super::dialogs::OpenDialog;
use super::login::{state_notice, status};
use super::{Next, Window, WindowHost};

/// The rename dialog's buttons.
const RENAME: &str = "rename";
const CANCEL: &str = "cancel";

/// How a Tab gets its Session.
#[derive(Clone)]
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

impl Window {
    /// Opens a Tab on a new Session of the current Tab's Host and shows
    /// it.
    pub(super) fn open_new_tab(&mut self, surface: &mut dyn Surface) {
        let connection = self.current().clone();
        let _ = self.open_tab_with(connection, Start::New, surface);
    }

    /// Opens a Tab on a new Session of `connection`'s Host and shows it,
    /// in that Host's group (a new one, after the others, for a Host the
    /// Window doesn't show yet). While the Host isn't reached, the Tab
    /// says where its Connection is and starts its Session once it is.
    pub(crate) fn open_tab_on(
        &mut self,
        connection: Rc<HostConnection>,
        surface: &mut dyn Surface,
    ) {
        let waits = connection.link().is_none() && !Rc::ptr_eq(&connection, &self.connection);
        if !waits {
            let _ = self.open_tab_with(connection, Start::New, surface);
            return;
        }
        let state = connection.state();
        self.window_host(&connection).state = state.clone();
        let id = self.add_tab(&connection, None, None, String::new(), surface);
        self.unstarted.push((id, Start::New));
        self.host_state(&connection, state, surface);
    }

    /// Opens a Tab on the current Tab's Host, at the end of its group,
    /// and shows it. Its Session starts or attaches on the client core.
    /// `None` while the Host isn't connected.
    pub(super) fn open_tab(&mut self, start: Start, surface: &mut dyn Surface) -> Option<u64> {
        let connection = self.current().clone();
        self.open_tab_with(connection, start, surface)
    }

    /// Opens a Tab on `connection`'s Host as [`Window::open_tab`] does.
    fn open_tab_with(
        &mut self,
        connection: Rc<HostConnection>,
        start: Start,
        surface: &mut dyn Surface,
    ) -> Option<u64> {
        connection.link()?;
        let host = &connection.display_name();
        let (session_id, name, notice) = match &start {
            Start::New => (None, None, format!("Starting a new Session on {host}…")),
            Start::Attach { session_id, name } => (
                Some(session_id.clone()),
                name.clone(),
                format!("Attaching the Session on {host}…"),
            ),
        };
        let id = self.add_tab(&connection, session_id, name, notice, surface);
        self.start_tab(id, &connection, start);
        Some(id)
    }

    /// Puts a Tab on `connection`'s Host at the end of the Host's group
    /// and shows it.
    fn add_tab(
        &mut self,
        connection: &Rc<HostConnection>,
        session_id: Option<String>,
        name: Option<String>,
        notice: String,
        surface: &mut dyn Surface,
    ) -> u64 {
        self.window_host(connection);
        let id = self.next_tab;
        self.next_tab += 1;
        let tab = Tab::new(id, connection.clone(), session_id, name, notice);
        let after = (self.tabs.iter())
            .rposition(|t| Rc::ptr_eq(t.connection(), connection))
            .map_or(self.tabs.len(), |last| last + 1);
        self.tabs.insert(after, tab);
        self.activate(id, surface);
        id
    }

    /// Starts or attaches Tab `id`'s Session on the client core.
    fn start_tab(&mut self, id: u64, connection: &Rc<HostConnection>, start: Start) {
        let Some(link) = connection.link() else {
            return;
        };
        let host = connection.name().to_owned();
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
            inbox.post(Message::Attached {
                tab: id,
                host,
                result,
            });
        });
    }

    /// The Window's entry for `connection`'s Host: a new group after the
    /// others if it had none. An entry for an earlier Connection to the
    /// same Host (closed meanwhile) takes the new one.
    pub(super) fn window_host(&mut self, connection: &Rc<HostConnection>) -> &mut WindowHost {
        let index = match (self.shown_hosts.iter())
            .position(|h| h.connection.name() == connection.name())
        {
            Some(index) => {
                let entry = &mut self.shown_hosts[index];
                if !Rc::ptr_eq(&entry.connection, connection) {
                    entry.connection = connection.clone();
                    entry.state = connection.state();
                }
                index
            }
            None => {
                let group = self.next_group;
                self.next_group += 1;
                self.shown_hosts.push(WindowHost {
                    group,
                    connection: connection.clone(),
                    state: connection.state(),
                });
                self.shown_hosts.len() - 1
            }
        };
        &mut self.shown_hosts[index]
    }

    /// Where `connection`'s Connection is, as the Window last heard.
    pub(super) fn state_of(&self, connection: &Rc<HostConnection>) -> ConnectionState {
        if Rc::ptr_eq(connection, &self.connection) {
            return self.state.clone();
        }
        (self.shown_hosts.iter())
            .find(|h| Rc::ptr_eq(&h.connection, connection))
            .map_or(ConnectionState::Connecting, |h| h.state.clone())
    }

    /// A Host the Window shows besides its own is somewhere new: its
    /// group's header says so, and so do its Tabs waiting for it; once it
    /// is reached, they start their Sessions.
    pub(super) fn host_state(
        &mut self,
        connection: &Rc<HostConnection>,
        state: ConnectionState,
        surface: &mut dyn Surface,
    ) {
        self.window_host(connection).state = state.clone();
        self.host_banner(connection, &state, surface);
        if state == ConnectionState::Connected {
            self.host_reached(connection, surface);
        }
        let notice = state_notice(&connection.display_name(), &state, "");
        let waiting: Vec<u64> = (self.unstarted.iter()).map(|(id, _)| *id).collect();
        for tab in &mut self.tabs {
            if waiting.contains(&tab.id) && Rc::ptr_eq(tab.connection(), connection) {
                tab.notice = notice.clone();
            }
        }
        self.show_notice();
        self.view.invalidate();
        self.show_tabs();
        surface.request_redraw();
    }

    /// `connection`'s Host is reached: its Tabs waiting for it start their
    /// Sessions.
    pub(super) fn host_reached(
        &mut self,
        connection: &Rc<HostConnection>,
        _surface: &mut dyn Surface,
    ) {
        let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.unstarted)
            .into_iter()
            .partition(|(id, _)| {
                (self.tabs.iter()).any(|t| t.id == *id && Rc::ptr_eq(t.connection(), connection))
            });
        self.unstarted = waiting;
        let host = connection.display_name();
        for (id, start) in ready {
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                tab.notice = match start {
                    Start::New => format!("Starting a new Session on {host}…"),
                    Start::Attach { .. } => format!("Attaching the Session on {host}…"),
                };
            }
            self.start_tab(id, connection, start);
        }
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
        host: &str,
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
            // Its Tab is gone: leave the Session detached (a Host the
            // Window no longer shows sees it go with its Connection).
            None => {
                let connection = (self.shown_hosts.iter())
                    .find(|h| h.connection.name() == host)
                    .map(|h| h.connection.clone());
                if let Some(connection) = connection {
                    self.detach_later(&connection, session);
                }
            }
        }
    }

    /// A Tab's Session couldn't be started or attached: the Tab goes, and
    /// the window says why.
    pub(super) fn attach_failed(&mut self, tab: u64, error: &str, surface: &mut dyn Surface) {
        let Some(index) = self.tabs.iter().position(|t| t.id == tab) else {
            return;
        };
        let host = self.tabs[index].connection().display_name();
        let what = match self.tabs[index].session_id() {
            Some(_) => format!("Could not attach {} on {host}", self.tabs[index].label()),
            None => format!("Could not start a Session on {host}"),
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
        let id = self.next_banner_id();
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
            self.show_title(surface);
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
            let connection = tab.connection().clone();
            self.detach_later(&connection, session);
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
        let tab = self.tabs.remove(index);
        self.unstarted.retain(|(waiting, _)| *waiting != id);
        self.close_dialog_if(
            |open| matches!(open, OpenDialog::Rename(tab) if *tab == id),
            surface,
        );
        self.host_left(tab.connection(), surface);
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

    /// A Tab of `connection`'s Host went: with no other Tab of it left,
    /// the Host's group goes, and so does its banner (the Window's own
    /// Host stays for its notice).
    fn host_left(&mut self, connection: &Rc<HostConnection>, surface: &mut dyn Surface) {
        let shown = (self.tabs.iter()).any(|t| Rc::ptr_eq(t.connection(), connection));
        if shown || Rc::ptr_eq(connection, &self.connection) {
            return;
        }
        if let Some(index) =
            (self.shown_hosts.iter()).position(|h| Rc::ptr_eq(&h.connection, connection))
        {
            let host = self.shown_hosts.remove(index);
            self.remove_banner(super::login::host_banner_id(host.group), surface);
        }
    }

    /// Puts the Tabs in the title bar under their Hosts' headers: their
    /// labels, Alert markers, and the active one. The Tab the user is
    /// looking at loses its marker.
    pub(super) fn show_tabs(&mut self) {
        self.clear_seen_alert();
        let group_of = |connection: &Rc<HostConnection>| {
            (self.shown_hosts.iter())
                .find(|h| Rc::ptr_eq(&h.connection, connection))
                .map(|h| h.group)
        };
        let items: Vec<TabItem> = self
            .tabs
            .iter()
            .map(|tab| {
                let item = TabItem::new(tab.id, tab.label())
                    .with_alert(tab.alert)
                    .with_read_only(tab.read_only());
                match group_of(tab.connection()) {
                    Some(group) => item.in_group(group),
                    None => item,
                }
            })
            .collect();
        let groups: Vec<TabGroup> = (self.shown_hosts.iter())
            .map(|host| {
                let state = self.state_of(&host.connection);
                TabGroup::new(host.group, host.connection.display_name())
                    .with_status(status(&state).map(str::to_owned))
            })
            .collect();
        let bar = self.view.ui().title_bar();
        let (same_tabs, same_active) = (bar.tabs() == items, bar.active() == self.active);
        if bar.groups() != groups {
            self.view.ui_mut().title_bar_mut().set_groups(groups);
        }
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
                tab.connection().display_name()
            ))
            .with_field(DialogField::new("Name:", field))
            .with_button(DialogButton::new(CANCEL, "Cancel").as_cancel())
            .with_button(DialogButton::new(RENAME, "Rename").as_default());
        self.open_dialog(OpenDialog::Rename(id), dialog, surface);
    }

    /// A button of the open dialog.
    pub(super) fn dialog_pressed(&mut self, button: &str, surface: &mut dyn Surface) {
        self.dialog_answered(Some(button), surface);
    }

    /// The open dialog was cancelled (Escape): as its cancel button.
    pub(super) fn dialog_cancelled(&mut self, surface: &mut dyn Surface) {
        self.dialog_answered(None, surface);
    }

    /// The rename dialog of Tab `id` was answered.
    pub(super) fn rename_answered(
        &mut self,
        id: u64,
        button: Option<&str>,
        surface: &mut dyn Surface,
    ) {
        if button == Some(RENAME) {
            self.rename(id, surface);
        } else {
            self.close_dialog_overlay(surface);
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
                // It stays open to try again.
                self.dialog = Some(OpenDialog::Rename(id));
                surface.request_redraw();
            }
            Ok(()) => self.close_dialog_overlay(surface),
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
        if let Some(link) = self.current().link() {
            entries.push(Entry::Note);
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
        self.close_palette(surface);
        self.host_picker = None;
        self.set_dialog_aside();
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
    /// [`Window::detached_sessions`]). Those this neno can't attach
    /// say why (their Release is too new, or too old) and can't be picked;
    /// one on an older Release is followed by its Move.
    fn detached(&self, sessions: &[SessionSummary]) -> Vec<Entry> {
        let link = self.current().link();
        let link = link.as_ref();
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
