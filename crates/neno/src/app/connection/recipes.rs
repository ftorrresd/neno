//! A Recipe's part on this window's Host (ADR 0017): the Client hands each
//! Host window its Tabs ([`Connection::open_recipe`]); the window finds or
//! creates their Sessions once its Host is connected, then opens a Tab for
//! each, in Recipe order after the Tabs already open, and shows the Tab to
//! focus.
//!
//! - **Waiting.** A part handed over while the Host isn't connected yet
//!   waits for it (the window shows its connection state meanwhile), and
//!   a window opened for a Recipe opens no new Session of its own. Closing
//!   the window drops its parts, and stops one under way.
//! - **Reuse.** The Host finds the Session that records the Recipe and
//!   Tab (`HostLink::open_recipe_session`, under the Host's lock), or
//!   creates one. A Session whose Tab is open here already gets no second
//!   Tab; any other is attached in a new Tab, which Recovers it if it is
//!   Interrupted.
//! - **No commands.** The Sessions are created without the Tabs' commands:
//!   running them comes with their approval (recipes 06).
//!
//! "Open recipe…" (`recipe.choose`) lists the Recipes in the palette's
//! value step, and `recipe.open.<name>` opens one; both ask the app
//! ([`WindowRequest::OpenRecipe`]), which opens or focuses every Host's
//! window the Recipe uses.

use std::path::PathBuf;

use neno_client_core::bridge::{NewSession, RecipeLink, SessionSummary};
use neno_client_core::config::{Config, RecipeTab};
use neno_client_core::connection::ConnectionState;
use neno_client_core::recipes::HostTabs;
use neno_render::ui::{Banner, BannerKind};
use tokio::task::AbortHandle;

use super::super::core::{HostLink, Message};
use super::super::surface::Surface;
use super::tabs::Start;
use super::value_step::StepItem;
use super::{Connection, Link, WindowRequest};

/// A Recipe's part on the window's Host: waiting for the Host, or under
/// way.
pub(super) struct RecipePart {
    number: u64,
    recipe: String,
    tabs: Vec<RecipeTab>,
    /// The Tab to show at the end, if it is on this Host.
    focus: Option<String>,
    /// The task finding or creating the Sessions, once the Host is
    /// connected.
    task: Option<AbortHandle>,
}

/// The Recipes "Open recipe…" lists: each name, with the Hosts it uses.
pub(super) fn recipe_items(config: &Config) -> Vec<StepItem> {
    config
        .recipes
        .iter()
        .map(|recipe| {
            let mut hosts: Vec<&str> = Vec::new();
            for tab in &recipe.tabs {
                if !hosts.contains(&tab.host.as_str()) {
                    hosts.push(&tab.host);
                }
            }
            let mut item = StepItem::new(&recipe.name, &recipe.name);
            item.detail = Some(hosts.join(", "));
            item
        })
        .collect()
}

/// How often a Tab is tried again after the link dropped midway.
const ATTEMPTS: u32 = 5;

/// Finds or creates a Tab's Session. When the link drops midway, it
/// waits until the Host's Connection is back and tries again (opening is
/// idempotent); `Err` once it gives up or the Connection is disconnected.
async fn open_session(link: &HostLink, new: &NewSession) -> Result<SessionSummary, String> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let error = match link.open_recipe_session(new).await {
            Ok(found) => return Ok(found.session),
            Err(error) => error,
        };
        let connection = link.connection();
        if attempt >= ATTEMPTS || connection.state() == ConnectionState::Connected {
            return Err(error);
        }
        let mut states = connection.states();
        let state = states
            .wait_for(|state| {
                matches!(
                    state,
                    ConnectionState::Connected | ConnectionState::Disconnected
                )
            })
            .await
            .map(|state| state.clone())
            .unwrap_or(ConnectionState::Disconnected);
        if state != ConnectionState::Connected {
            return Err(error);
        }
    }
}

impl Connection {
    /// Opens `recipe`'s Tabs on this window's Host (`tabs`, from
    /// [`neno_client_core::recipes::RecipePlan`]), once the Host is
    /// connected, and shows `focus` (the Tab named so, if it is on this
    /// Host), else the first of them. Commands aren't run.
    pub fn open_recipe(&mut self, recipe: &str, tabs: &HostTabs, focus: Option<&str>) {
        let number = self.next_part;
        self.next_part += 1;
        self.recipe_parts.push(RecipePart {
            number,
            recipe: recipe.to_owned(),
            tabs: tabs.tabs.clone(),
            focus: focus.map(str::to_owned),
            task: None,
        });
        if matches!(self.link, Link::Connected(_)) {
            self.start_recipe_parts();
        }
    }

    /// The Recipes whose part on this Host hasn't finished: waiting for
    /// the Host to connect, or under way.
    pub fn recipes_waiting(&self) -> Vec<&str> {
        self.recipe_parts
            .iter()
            .map(|part| part.recipe.as_str())
            .collect()
    }

    /// Whether a Recipe's part waits for the Host, so that connecting
    /// opens its Tabs instead of a new Session.
    pub(super) fn has_recipe_parts(&self) -> bool {
        !self.recipe_parts.is_empty()
    }

    /// Starts every part that waited for the Host: it is connected.
    pub(super) fn start_recipe_parts(&mut self) {
        let Link::Connected(link) = &self.link else {
            return;
        };
        for part in &mut self.recipe_parts {
            if part.task.is_some() {
                continue;
            }
            let link = link.clone();
            let inbox = self.inbox.clone();
            let (cols, rows) = (self.grid.cols, self.grid.rows);
            let number = part.number;
            let recipe = part.recipe.clone();
            let tabs = part.tabs.clone();
            let task = self.core.runtime.spawn(async move {
                let mut sessions = Vec::new();
                let mut error = None;
                for tab in tabs {
                    let new = NewSession {
                        cols,
                        rows,
                        name: Some(tab.name.clone()),
                        directory: tab.directory.as_ref().map(PathBuf::from),
                        // Running them needs the user's approval
                        // (recipes 06).
                        commands: Vec::new(),
                        recipe: Some(RecipeLink {
                            recipe: recipe.clone(),
                            tab: tab.name.clone(),
                        }),
                    };
                    match open_session(&link, &new).await {
                        Ok(found) => sessions.push(found),
                        Err(message) => {
                            error = Some(format!("the Tab {}: {message}", tab.name));
                            break;
                        }
                    }
                }
                inbox.post(Message::RecipeSessions {
                    part: number,
                    sessions,
                    error,
                });
            });
            part.task = Some(task.abort_handle());
        }
    }

    /// A part found or created its Tabs' Sessions: each gets a Tab, in
    /// Recipe order, unless one shows it already, and the Tab to focus is
    /// shown.
    pub(super) fn recipe_sessions(
        &mut self,
        number: u64,
        sessions: Vec<SessionSummary>,
        error: Option<String>,
        surface: &mut dyn Surface,
    ) {
        let Some(index) = self.recipe_parts.iter().position(|p| p.number == number) else {
            return;
        };
        let part = self.recipe_parts.remove(index);
        let mut opened: Vec<(String, u64)> = Vec::new();
        for (tab, session) in part.tabs.iter().zip(&sessions) {
            let shown = self
                .tabs
                .iter()
                .find(|t| t.session_id() == Some(session.session_id.as_str()))
                .map(|t| t.id);
            let id = match shown {
                Some(id) => Some(id),
                None => self.open_tab(
                    Start::Attach {
                        session_id: session.session_id.clone(),
                        name: session.name.clone(),
                    },
                    surface,
                ),
            };
            if let Some(id) = id {
                opened.push((tab.name.clone(), id));
            }
        }
        let focus = part
            .focus
            .as_ref()
            .and_then(|name| opened.iter().find(|(tab, _)| tab == name))
            .or(opened.first());
        if let Some(&(_, id)) = focus {
            self.activate(id, surface);
        }
        if part.focus.is_some() {
            surface.focus();
        }
        if let Some(error) = error {
            let what = format!(
                "Recipe {} couldn't open all its Tabs on {}",
                part.recipe, self.host.name
            );
            if self.tabs.is_empty() {
                self.show_failure(&what, &error, surface);
            } else {
                eprintln!("neno: {what}: {error}");
                let id = self.next_banner;
                self.next_banner += 1;
                self.show_banner(
                    Banner::new(id, BannerKind::Warning, format!("{what}: {error}")).dismissible(),
                    surface,
                );
            }
        }
    }

    /// Opens the Recipe called `name` (the app does: it may use other
    /// Hosts' windows).
    pub(super) fn request_recipe(&mut self, name: &str) {
        self.requests
            .push(WindowRequest::OpenRecipe(name.to_owned()));
    }

    /// Stops the parts under way: the window is closing.
    pub(super) fn cancel_recipe_parts(&mut self) {
        for part in self.recipe_parts.drain(..) {
            if let Some(task) = part.task {
                task.abort();
            }
        }
    }
}
