//! The window's part of the Workspace: what it keeps of its Tabs
//! ([`Window::saved`]), and its Tabs coming back when neno starts. The
//! Workspace holds one Host per window for now: a window keeps its first
//! group's Host's Tabs (ticket 03 keeps the rest).
//!
//! A restored window attaches every Tab it had as soon as its Host is
//! reached. Attaching an Interrupted Session Recovers it (the bridge does,
//! and the worker puts its banner on the screen), so only the Sessions the
//! Workspace's Tabs show are Recovered at launch; the Host's other
//! Interrupted Sessions stay Interrupted until something attaches them
//! (the new-tab menu). A Session that Ended while neno was closed isn't
//! on the Host's list any more, so its Tab doesn't come back.

use std::collections::HashMap;

use neno_client_core::bridge::SessionSummary;
use neno_client_core::workspace::{SavedConnection, SavedTab};

use super::super::core::Message;
use super::super::host_connection::HostName;
use super::super::surface::Surface;
use super::Window;
use super::tabs::Start;

/// The Tabs a restored window brings back once its Host is reached.
pub(super) struct Restore {
    /// Their Host.
    pub host: HostName,
    /// Their Sessions, left to right.
    sessions: Vec<String>,
    /// Which was shown, as an index into `sessions`.
    active: usize,
}

impl Restore {
    /// What `saved` restores; `None` without Tabs.
    pub(super) fn of(saved: &SavedConnection) -> Option<Restore> {
        let mut sessions: Vec<String> = Vec::new();
        for tab in &saved.tabs {
            if !tab.session.is_empty() && !sessions.contains(&tab.session) {
                sessions.push(tab.session.clone());
            }
        }
        (!sessions.is_empty()).then(|| Restore {
            host: HostName::new(saved.host.clone()),
            active: saved.active_tab.min(sessions.len() - 1),
            sessions,
        })
    }
}

impl Window {
    /// What the Workspace keeps of this window: its first group's Host
    /// (see the module docs), the Sessions that Host's Tabs show (left to
    /// right), and the one shown. A Tab whose new Session hasn't started
    /// yet isn't kept. Tabs still to be restored count, so a Host that
    /// can't be reached keeps them for next time.
    pub fn saved(&self) -> SavedConnection {
        let host = self.first_host().connection.name().clone();
        let mut tabs = Vec::new();
        let mut active_tab = 0;
        if let Some(restore) = self.restore.as_ref().filter(|r| r.host == host) {
            tabs.extend(restore.sessions.iter().map(|session| SavedTab {
                session: session.clone(),
            }));
            active_tab = restore.active;
        }
        for tab in (self.tabs.iter()).filter(|t| *t.connection().name() == host) {
            let Some(session) = tab.session_id() else {
                continue;
            };
            if Some(tab.id) == self.active {
                active_tab = tabs.len();
            }
            tabs.push(SavedTab {
                session: session.to_owned(),
            });
        }
        SavedConnection {
            host: host.to_string(),
            tabs,
            active_tab,
        }
    }

    /// How many Tabs show an attached Session.
    pub fn attached_tabs(&self) -> usize {
        self.tabs.iter().filter(|tab| tab.is_attached()).count()
    }

    /// The Host the window opened on (`opening`) is reached for the first
    /// time (a reconnect isn't): a Recipe's parts waiting for it open
    /// their Tabs; a restored window asks which of its Sessions are still
    /// there; any other without a Tab of the Host (or a Recipe's) opens
    /// one on a new Session. A restored Host that can't be reached at
    /// start keeps its Tabs to restore until its Connection gets through.
    ///
    /// An Update to decide about is asked first, except in a
    /// window opened for a Recipe, whose Tabs start at once.
    pub(super) fn reached(&mut self, surface: &mut dyn Surface) {
        let recipe = (self.opening.as_ref()).is_some_and(|name| self.has_recipe_part_on(name));
        if recipe {
            self.report_lost_sessions();
        } else if self.ask_about_update(surface) {
            return;
        }
        self.start_sessions(surface);
    }

    /// Starts the window's first Sessions on the Host it opened on: a
    /// Recipe's parts, the restored Tabs, else a new Session.
    pub(super) fn start_sessions(&mut self, surface: &mut dyn Surface) {
        let Some(name) = self.opening.take() else {
            return;
        };
        let Some(connection) = self.shown_host(&name).map(|h| h.connection.clone()) else {
            return;
        };
        self.start_recipe_parts();
        if self.restore.is_none() {
            let shown = (self.tabs.iter()).any(|t| *t.connection().name() == name);
            if !shown && !self.has_recipe_part_on(&name) {
                let _ = self.open_tab_with(connection, Start::New, surface);
            }
            return;
        }
        let Some(link) = connection.link() else {
            return;
        };
        let inbox = self.inbox.clone();
        self.notice = format!("Restoring the Tabs on {}…", connection.display_name());
        self.show_notice();
        surface.request_redraw();
        self.core.runtime.spawn(async move {
            let result = link.list_sessions().await;
            inbox.post(Message::Restorable(result));
        });
    }

    /// The Host's Sessions came: the restored Tabs whose Session is there
    /// attach now, the one that was shown is shown again. With none left,
    /// the window starts a new Session. If the Sessions couldn't be
    /// listed, every Tab tries to attach (and says why it can't).
    pub(super) fn restore_tabs(
        &mut self,
        listed: Result<Vec<SessionSummary>, String>,
        surface: &mut dyn Surface,
    ) {
        let Some(restore) = self.restore.take() else {
            return;
        };
        let Some(connection) = self.shown_host(&restore.host).map(|h| h.connection.clone()) else {
            return;
        };
        let names: Option<HashMap<String, Option<String>>> = match listed {
            Ok(sessions) => Some(
                sessions
                    .into_iter()
                    .map(|session| (session.session_id, session.name))
                    .collect(),
            ),
            Err(error) => {
                eprintln!(
                    "neno: {}: cannot list the Sessions to restore: {error}",
                    connection.display_name()
                );
                None
            }
        };
        let shown = self.active;
        let mut active = None;
        for (index, session_id) in restore.sessions.into_iter().enumerate() {
            let name = match &names {
                // Ended while neno was closed.
                Some(names) if !names.contains_key(&session_id) => continue,
                Some(names) => names[&session_id].clone(),
                None => None,
            };
            let start = Start::Attach { session_id, name };
            let id = self.open_tab_with(connection.clone(), start, surface);
            if index <= restore.active || active.is_none() {
                active = id;
            }
        }
        // A Tab the user opened meanwhile stays shown; a Recipe's part
        // opens Tabs of its own.
        match shown.or(active) {
            Some(id) => self.activate(id, surface),
            None if self.has_recipe_part_on(connection.name()) => {}
            None => {
                let _ = self.open_tab_with(connection, Start::New, surface);
            }
        }
    }
}
