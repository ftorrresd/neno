//! The window's part of the Workspace: what it keeps of its Tabs
//! ([`Connection::saved`]), and its Tabs coming back when neno starts.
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
use super::super::surface::Surface;
use super::tabs::Start;
use super::{Connection, Link};

/// The Tabs a restored window brings back once its Host is reached.
pub(super) struct Restore {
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
            active: saved.active_tab.min(sessions.len() - 1),
            sessions,
        })
    }
}

impl Connection {
    /// What the Workspace keeps of this window: the Host, the Sessions its
    /// Tabs show (left to right), and the one shown. A Tab whose new
    /// Session hasn't started yet isn't kept. Tabs still to be restored
    /// count, so a Host that can't be reached keeps them for next time.
    pub fn saved(&self) -> SavedConnection {
        let mut tabs = Vec::new();
        let mut active_tab = 0;
        if let Some(restore) = &self.restore {
            tabs.extend(restore.sessions.iter().map(|session| SavedTab {
                session: session.clone(),
            }));
            active_tab = restore.active;
        }
        for tab in &self.tabs {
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
            host: self.host.name.clone(),
            tabs,
            active_tab,
        }
    }

    /// How many Tabs show an attached Session.
    pub fn attached_tabs(&self) -> usize {
        self.tabs.iter().filter(|tab| tab.is_attached()).count()
    }

    /// The Host is reached for the first time (a reconnect isn't): a
    /// Recipe's parts waiting for it open their Tabs; a restored window
    /// asks which of its Sessions are still there; any other without a
    /// Tab (or a Recipe's) opens one on a new Session. A restored Host
    /// that can't be reached at start keeps its Tabs to restore until its
    /// Connection gets through.
    ///
    /// An Update to decide about is asked first (ticket 30), except in a
    /// window opened for a Recipe, whose Tabs start at once.
    pub(super) fn reached(&mut self, surface: &mut dyn Surface) {
        if self.has_recipe_parts() {
            self.report_lost_sessions();
        } else if self.ask_about_update(surface) {
            return;
        }
        self.start_sessions(surface);
    }

    /// Starts the window's first Sessions: a Recipe's parts, the restored
    /// Tabs, else a new Session.
    pub(super) fn start_sessions(&mut self, surface: &mut dyn Surface) {
        if self.has_recipe_parts() {
            self.start_recipe_parts();
        }
        if self.restore.is_none() {
            if self.tabs.is_empty() && !self.has_recipe_parts() {
                self.open_new_tab(surface);
            }
            return;
        }
        let Link::Connected(link) = &self.link else {
            return;
        };
        let link = link.clone();
        let inbox = self.inbox.clone();
        self.notice = format!("Restoring the Tabs on {}…", self.host.name);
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
                    self.host.name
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
            let id = self.open_tab(Start::Attach { session_id, name }, surface);
            if index <= restore.active || active.is_none() {
                active = id;
            }
        }
        // A Tab the user opened meanwhile stays shown; a Recipe's part
        // opens Tabs of its own.
        match shown.or(active) {
            Some(id) => self.activate(id, surface),
            None if self.has_recipe_parts() => {}
            None => self.open_new_tab(surface),
        }
    }
}
