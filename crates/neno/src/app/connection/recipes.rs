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
//! - **Approval.** A Session created now gets its Tab's commands only once
//!   the user approved them (ADR 0017). Once connected, a part whose Tabs
//!   have commands lists the Host's Sessions: if every Tab with commands
//!   has its Session already, nothing would run and nothing is asked.
//!   Otherwise, unless this exact Recipe content
//!   ([`approval_hash`]) was approved on this computer
//!   ([`RecipeApprovals`], in the Workspace state file), a dialog lists
//!   every Tab's Host, starting directory and commands: "Run" remembers the
//!   approval and creates the Sessions with their commands, "Open without
//!   running" creates them without, and "Cancel" opens nothing here. The
//!   answer goes to the app ([`WindowRequest::RecipeAnswered`]), which
//!   hands it to the other windows' parts of the same opening, so it is
//!   asked once. A window left with no Tab and nothing to wait for after
//!   "Cancel" closes. Tabs on another Host that run nothing don't wait for
//!   the answer.
//!
//! "Open recipe…" (`recipe.choose`) lists the Recipes in the palette's
//! value step, and `recipe.open.<name>` opens one; both ask the app
//! ([`WindowRequest::OpenRecipe`]), which opens or focuses every Host's
//! window the Recipe uses.

use std::path::PathBuf;
use std::sync::Arc;

use neno_client_core::bridge::{NewSession, RecipeLink, SessionSummary};
use neno_client_core::config::{Config, Recipe, RecipeTab};
use neno_client_core::connection::ConnectionState;
use neno_client_core::recipes::{HostTabs, approval_hash, recipe_session, runs_commands};
use neno_render::ui::{Banner, BannerKind, Dialog, DialogButton};
use tokio::task::AbortHandle;

use super::super::approvals::RecipeApprovals;

use super::super::core::{HostLink, Message};
use super::super::surface::Surface;
use super::tabs::Start;
use super::value_step::StepItem;
use super::{Connection, Link, WindowRequest};

/// The approval dialog's buttons.
const RUN: &str = "recipe-run";
const OPEN_WITHOUT_RUNNING: &str = "recipe-open-without-running";
const CANCEL: &str = "recipe-cancel";

/// The user's answer to a Recipe's approval dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeAnswer {
    /// Create the Sessions with their commands; the approval is
    /// remembered.
    Run,
    /// Create the Sessions without commands.
    OpenWithoutRunning,
    /// Open nothing.
    Cancel,
}

/// A Recipe's part on the window's Host: waiting for the Host, for the
/// user's approval, or under way.
pub(super) struct RecipePart {
    number: u64,
    /// The app's opening of the Recipe this part belongs to: one answer
    /// covers every part of it.
    opening: u64,
    /// The whole Recipe, as it was opened: what the dialog lists and the
    /// approval covers.
    recipe: Arc<Recipe>,
    hash: String,
    /// This Host's Tabs.
    tabs: Vec<RecipeTab>,
    /// The Tab to show at the end, if it is on this Host.
    focus: Option<String>,
    /// The user's answer, once given (here or in another window).
    answer: Option<RecipeAnswer>,
    stage: Stage,
}

/// Where a part is.
enum Stage {
    /// Waiting for the Host to connect.
    Waiting,
    /// Listing the Host's Sessions, to tell whether opening would run
    /// commands.
    Checking(AbortHandle),
    /// Waiting for the user's answer.
    Asking,
    /// Finding or creating the Sessions.
    Opening(AbortHandle),
}

impl Stage {
    fn abort(&self) {
        match self {
            Stage::Checking(task) | Stage::Opening(task) => task.abort(),
            Stage::Waiting | Stage::Asking => {}
        }
    }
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
    /// Host), else the first of them. Sessions created now run their
    /// commands only with the user's approval. `opening` numbers the app's
    /// opening of the Recipe, whose parts share one answer.
    pub fn open_recipe(
        &mut self,
        opening: u64,
        recipe: &Arc<Recipe>,
        tabs: &HostTabs,
        focus: Option<&str>,
    ) {
        let number = self.next_part;
        self.next_part += 1;
        self.recipe_parts.push(RecipePart {
            number,
            opening,
            recipe: recipe.clone(),
            hash: approval_hash(recipe),
            tabs: tabs.tabs.clone(),
            focus: focus.map(str::to_owned),
            answer: None,
            stage: Stage::Waiting,
        });
        if matches!(self.link, Link::Connected(_)) {
            self.start_recipe_parts();
        }
    }

    /// Keeps the approvals of Recipes' commands in `approvals`, shared
    /// with the other windows (the Workspace state file's), instead of
    /// this window's own.
    pub fn use_recipe_approvals(&mut self, approvals: RecipeApprovals) {
        self.approvals = approvals;
    }

    /// The Recipe whose approval dialog the window shows, if it shows one.
    pub fn approval_asked(&self) -> Option<&str> {
        let (number, _) = self.approving.as_ref()?;
        self.recipe_parts
            .iter()
            .find(|part| part.number == *number)
            .map(|part| part.recipe.name.as_str())
    }

    /// The Recipes whose part on this Host hasn't finished: waiting for
    /// the Host to connect, or under way.
    pub fn recipes_waiting(&self) -> Vec<&str> {
        self.recipe_parts
            .iter()
            .map(|part| part.recipe.name.as_str())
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
        let link = link.clone();
        let waiting: Vec<u64> = self
            .recipe_parts
            .iter()
            .filter(|part| matches!(part.stage, Stage::Waiting))
            .map(|part| part.number)
            .collect();
        for number in waiting {
            let Some(part) = self.recipe_parts.iter_mut().find(|p| p.number == number) else {
                continue;
            };
            let run = match part.answer {
                Some(answer) => Some(answer == RecipeAnswer::Run),
                // Nothing here would run.
                None if !runs_commands(part.tabs.iter()) => Some(false),
                None if self.approvals.is_approved(&part.recipe.name, &part.hash) => Some(true),
                None => None,
            };
            if let Some(run) = run {
                self.open_part(number, run);
                continue;
            }
            // Would a Session with commands be created?
            let inbox = self.inbox.clone();
            let recipe = part.recipe.name.clone();
            let tabs = part.tabs.clone();
            let link = link.clone();
            let task = self.core.runtime.spawn(async move {
                let result = link.list_sessions().await.map(|sessions| {
                    let created = tabs
                        .iter()
                        .filter(|tab| recipe_session(&sessions, &recipe, &tab.name).is_none());
                    runs_commands(created)
                });
                inbox.post(Message::RecipeChecked {
                    part: number,
                    // When the Host can't tell, ask.
                    runs_commands: result.unwrap_or(true),
                });
            });
            part.stage = Stage::Checking(task.abort_handle());
        }
    }

    /// A part found out whether opening it would run commands: it opens,
    /// or asks first.
    pub(super) fn recipe_checked(&mut self, number: u64, runs: bool, surface: &mut dyn Surface) {
        let Some(part) = self.recipe_parts.iter_mut().find(|p| p.number == number) else {
            return;
        };
        if !matches!(part.stage, Stage::Checking(_)) {
            return;
        }
        let run = match part.answer {
            Some(answer) => Some(answer == RecipeAnswer::Run),
            None if !runs => Some(false),
            None if self.approvals.is_approved(&part.recipe.name, &part.hash) => Some(true),
            None => None,
        };
        match run {
            Some(run) => self.open_part(number, run),
            None => {
                part.stage = Stage::Asking;
                self.show_approval(surface);
            }
        }
    }

    /// Finds or creates the part's Sessions, with their commands if `run`.
    fn open_part(&mut self, number: u64, run: bool) {
        let Link::Connected(link) = &self.link else {
            return;
        };
        let link = link.clone();
        let Some(part) = self.recipe_parts.iter_mut().find(|p| p.number == number) else {
            return;
        };
        let inbox = self.inbox.clone();
        let (cols, rows) = (self.grid.cols, self.grid.rows);
        let recipe = part.recipe.name.clone();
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
                    // Typed only in a Session created now, and only if
                    // the user approved them.
                    commands: if run {
                        tab.commands.clone()
                    } else {
                        Vec::new()
                    },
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
        part.stage = Stage::Opening(task.abort_handle());
    }

    /// Shows the approval dialog of the first part waiting for an answer,
    /// unless the window shows a dialog or menu already (it asks once that
    /// one closes).
    pub(super) fn show_approval(&mut self, surface: &mut dyn Surface) {
        if self.approving.is_some() && self.approval_on_screen() {
            return;
        }
        self.approving = None;
        if self.view.ui().overlay().is_some() {
            return;
        }
        let Some(part) = self
            .recipe_parts
            .iter()
            .find(|part| matches!(part.stage, Stage::Asking))
        else {
            return;
        };
        let dialog = approval_dialog(&part.recipe);
        self.approving = Some((part.number, dialog.title().to_owned()));
        self.displace_window_dialog();
        self.drops.question = None;
        self.view.ui_mut().open_dialog(dialog);
        surface.request_redraw();
    }

    /// Whether the dialog on screen is the approval dialog.
    fn approval_on_screen(&self) -> bool {
        let Some((_, title)) = &self.approving else {
            return false;
        };
        self.asking.is_none()
            && self.renaming.is_none()
            && self.view.ui().dialog().is_some_and(|d| d.title() == title)
    }

    /// A button of the approval dialog (`None`: it was dismissed). `false`
    /// if the dialog isn't the approval dialog.
    pub(super) fn approval_pressed(
        &mut self,
        button: Option<&str>,
        surface: &mut dyn Surface,
    ) -> bool {
        if !self.approval_on_screen() {
            return false;
        }
        let Some((number, _)) = self.approving.take() else {
            return false;
        };
        self.view.ui_mut().close_overlay();
        surface.request_redraw();
        let answer = match button {
            Some(RUN) => RecipeAnswer::Run,
            Some(OPEN_WITHOUT_RUNNING) => RecipeAnswer::OpenWithoutRunning,
            _ => RecipeAnswer::Cancel,
        };
        let Some(part) = self.recipe_parts.iter().find(|p| p.number == number) else {
            return true;
        };
        let opening = part.opening;
        if answer == RecipeAnswer::Run {
            self.approvals.approve(&part.recipe.name, &part.hash);
        }
        self.requests
            .push(WindowRequest::RecipeAnswered { opening, answer });
        self.recipe_answered(opening, answer, surface);
        true
    }

    /// The user answered the approval of the Recipe opened `opening`th
    /// (here or in another window): its parts here go on accordingly.
    /// Returns whether the window has nothing left to show: no Tab and no
    /// part, after "Cancel".
    pub fn recipe_answered(
        &mut self,
        opening: u64,
        answer: RecipeAnswer,
        surface: &mut dyn Surface,
    ) -> bool {
        let mut go = Vec::new();
        let mut had_part = false;
        for part in &mut self.recipe_parts {
            if part.opening != opening || part.answer.is_some() {
                continue;
            }
            had_part = true;
            part.answer = Some(answer);
            if matches!(part.stage, Stage::Asking) {
                go.push(part.number);
            }
        }
        if self
            .approving
            .as_ref()
            .is_some_and(|(number, _)| go.contains(number))
        {
            if self.approval_on_screen() {
                self.view.ui_mut().close_overlay();
                surface.request_redraw();
            }
            self.approving = None;
        }
        if answer == RecipeAnswer::Cancel {
            self.recipe_parts.retain(|part| {
                let cancelled = part.opening == opening && !matches!(part.stage, Stage::Opening(_));
                if cancelled {
                    part.stage.abort();
                }
                !cancelled
            });
        } else {
            for number in go {
                self.open_part(number, answer == RecipeAnswer::Run);
            }
        }
        self.show_approval(surface);
        let empty = had_part
            && answer == RecipeAnswer::Cancel
            && self.tabs.is_empty()
            && self.recipe_parts.is_empty();
        if empty {
            self.close_requested = true;
        }
        empty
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
                part.recipe.name, self.host.name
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
        self.approving = None;
        for part in self.recipe_parts.drain(..) {
            part.stage.abort();
        }
    }
}

/// The approval dialog for `recipe`'s commands: every Tab's Host, starting
/// directory and commands.
fn approval_dialog(recipe: &Recipe) -> Dialog {
    Dialog::new(format!("Run the commands of Recipe {}?", recipe.name))
        .with_body(
            "New Sessions type these commands at their prompts. Check them: other programs \
             can edit your config file.",
        )
        .with_detail(recipe_listing(recipe))
        .with_button(DialogButton::new(CANCEL, "Cancel").as_cancel())
        .with_button(DialogButton::new(OPEN_WITHOUT_RUNNING, "Open without running").as_default())
        .with_button(DialogButton::new(RUN, "Run"))
}

/// What an approval covers, for its dialog: every Tab of `recipe` with its
/// Host, starting directory and commands.
pub(super) fn recipe_listing(recipe: &Recipe) -> String {
    let mut detail = String::new();
    for tab in &recipe.tabs {
        if !detail.is_empty() {
            detail.push('\n');
        }
        let directory = match &tab.directory {
            Some(directory) => directory.as_str(),
            None => "the home directory",
        };
        detail.push_str(&format!("{} on {}, in {directory}", tab.name, tab.host));
        if tab.commands.is_empty() {
            detail.push_str("\n    (no commands)");
        }
        for command in &tab.commands {
            detail.push_str(&format!("\n    $ {command}"));
        }
    }
    detail
}
