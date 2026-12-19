//! A Recipe's parts in this window (ADR 0017): the Client hands a window
//! showing each Host the Recipe uses (else a new one) that Host's Tabs
//! ([`Window::open_recipe`]), with the Host's Connection; the window finds
//! or creates their Sessions once that Host is connected, then opens a Tab
//! for each, in Recipe order after the Host's Tabs already open, and shows
//! the Tab to focus.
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

use neno_client_core::bridge::{NewSession, RecipeLink, RecipeSession, SessionSummary};
use neno_client_core::config::{Config, Recipe, RecipeTab};
use neno_client_core::connection::ConnectionState;
use neno_client_core::recipes::{HostTabs, approval_hash, recipe_session, runs_commands};
use neno_render::ui::{Banner, BannerKind, Dialog, DialogButton};
use tokio::task::AbortHandle;

use super::super::approvals::RecipeApprovals;

use std::rc::Rc;

use super::super::core::{HostLink, Message};
use super::super::host_connection::{HostConnection, HostName};
use super::super::surface::Surface;
use super::dialogs::OpenDialog;
use super::tabs::Start;
use super::value_step::StepItem;
use super::{Window, WindowRequest};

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

/// A Recipe's part on one Host in the window: waiting for the Host, for
/// the user's approval, or under way.
pub(super) struct RecipePart {
    number: u64,
    /// The Host's Connection.
    host: Rc<HostConnection>,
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
async fn open_session(link: &HostLink, new: &NewSession) -> Result<RecipeSession, String> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let error = match link.open_recipe_session(new).await {
            Ok(found) => return Ok(found),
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

impl Window {
    /// Opens `recipe`'s Tabs on `host`'s Host (`tabs`, from
    /// [`neno_client_core::recipes::RecipePlan`]), once the Host is
    /// connected, and shows `focus` (the Tab named so, if it is on this
    /// Host), else the first of them. The window shows the Host from now
    /// on. Sessions created now run their
    /// commands only with the user's approval. `opening` numbers the app's
    /// opening of the Recipe, whose parts share one answer.
    pub(crate) fn open_recipe(
        &mut self,
        opening: u64,
        recipe: &Arc<Recipe>,
        tabs: &HostTabs,
        focus: Option<&str>,
        host: Rc<HostConnection>,
    ) {
        let number = self.next_part;
        self.next_part += 1;
        if self.shown_host(host.name()).is_none() {
            self.window_host(&host);
            // Its group's header and banner catch up.
            self.inbox.post(Message::Joined);
        }
        let reached = host.reached();
        self.recipe_parts.push(RecipePart {
            number,
            host,
            opening,
            recipe: recipe.clone(),
            hash: approval_hash(recipe, &self.recipe_hosts),
            tabs: tabs.tabs.clone(),
            focus: focus.map(str::to_owned),
            answer: None,
            stage: Stage::Waiting,
        });
        if reached {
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
        let Some(OpenDialog::Approval(number)) = &self.dialog else {
            return None;
        };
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

    /// Whether a Recipe's part waits for or works on the Host called
    /// `host`, so that reaching it opens the part's Tabs instead of a new
    /// Session.
    pub(super) fn has_recipe_part_on(&self, host: &HostName) -> bool {
        (self.recipe_parts.iter()).any(|part| part.host.name() == host)
    }

    /// Starts every part that waited for its Host, if it is connected.
    pub(super) fn start_recipe_parts(&mut self) {
        let waiting: Vec<u64> = self
            .recipe_parts
            .iter()
            .filter(|part| matches!(part.stage, Stage::Waiting) && part.host.reached())
            .map(|part| part.number)
            .collect();
        for number in waiting {
            let Some(part) = self.recipe_parts.iter_mut().find(|p| p.number == number) else {
                continue;
            };
            let Some(link) = part.host.link() else {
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
        let Some(part) = self.recipe_parts.iter_mut().find(|p| p.number == number) else {
            return;
        };
        let Some(link) = part.host.link() else {
            return;
        };
        let inbox = self.inbox.clone();
        let (cols, rows) = (self.grid.cols, self.grid.rows);
        let recipe = part.recipe.name.clone();
        let tabs = part.tabs.clone();
        // Nobody chose to leave the commands out: the listing said no Tab
        // with commands would be created.
        let unchosen = !run && part.answer != Some(RecipeAnswer::OpenWithoutRunning);
        let task = self.core.runtime.spawn(async move {
            let mut sessions = Vec::new();
            let mut unrun = Vec::new();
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
                    Ok(found) => {
                        if unchosen && found.created && !tab.commands.is_empty() {
                            unrun.push(tab.name.clone());
                        }
                        sessions.push(found.session);
                    }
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
                unrun,
            });
        });
        part.stage = Stage::Opening(task.abort_handle());
    }

    /// Shows the approval dialog of the first part waiting for an answer,
    /// unless the window shows a dialog or menu already (it asks once that
    /// one closes).
    pub(super) fn show_approval(&mut self, surface: &mut dyn Surface) {
        if self.dialog.is_some() || self.view.ui().overlay().is_some() {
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
        let number = part.number;
        self.open_dialog(OpenDialog::Approval(number), dialog, surface);
    }

    /// The approval dialog of part `number` was answered (`None`:
    /// dismissed).
    pub(super) fn approval_answered(
        &mut self,
        number: u64,
        button: Option<&str>,
        surface: &mut dyn Surface,
    ) {
        let answer = match button {
            Some(RUN) => RecipeAnswer::Run,
            Some(OPEN_WITHOUT_RUNNING) => RecipeAnswer::OpenWithoutRunning,
            _ => RecipeAnswer::Cancel,
        };
        let Some(part) = self.recipe_parts.iter().find(|p| p.number == number) else {
            return;
        };
        let opening = part.opening;
        if answer == RecipeAnswer::Run {
            self.approvals.approve(&part.recipe.name, &part.hash);
        }
        self.requests
            .push(WindowRequest::RecipeAnswered { opening, answer });
        self.recipe_answered(opening, answer, surface);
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
        self.close_dialog_if(
            |open| matches!(open, OpenDialog::Approval(number) if go.contains(number)),
            surface,
        );
        if answer == RecipeAnswer::Cancel {
            let mut left = Vec::new();
            self.recipe_parts.retain(|part| {
                let cancelled = part.opening == opening && !matches!(part.stage, Stage::Opening(_));
                if cancelled {
                    part.stage.abort();
                    left.push(part.host.name().clone());
                }
                !cancelled
            });
            for host in left {
                self.host_left(&host, surface);
            }
        } else {
            for number in go {
                self.open_part(number, answer == RecipeAnswer::Run);
            }
        }
        self.show_next_dialog(surface);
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
        unrun: Vec<String>,
        surface: &mut dyn Surface,
    ) {
        let Some(index) = self.recipe_parts.iter().position(|p| p.number == number) else {
            return;
        };
        let part = self.recipe_parts.remove(index);
        let mut opened: Vec<(String, u64)> = Vec::new();
        for (tab, session) in part.tabs.iter().zip(&sessions) {
            let shown = (self.tabs.iter())
                .find(|t| {
                    t.connection().name() == part.host.name()
                        && t.session_id() == Some(session.session_id.as_str())
                })
                .map(|t| t.id);
            let id = match shown {
                Some(id) => Some(id),
                None => self.open_tab_with(
                    part.host.clone(),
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
        if !unrun.is_empty() {
            let text = unrun_notice(&part.recipe.name, &unrun);
            let id = self.next_banner_id();
            self.show_banner(
                Banner::new(id, BannerKind::Info, text).dismissible(),
                surface,
            );
        }
        if let Some(error) = error {
            let what = format!(
                "Recipe {} couldn't open all its Tabs on {}",
                part.recipe.name,
                part.host.display_name()
            );
            if self.tabs.is_empty() {
                self.show_failure(&what, &error, surface);
            } else {
                eprintln!("neno: {what}: {error}");
                let id = self.next_banner_id();
                self.show_banner(
                    Banner::new(id, BannerKind::Warning, format!("{what}: {error}")).dismissible(),
                    surface,
                );
            }
        }
        // A Host none of whose Tabs opened goes.
        self.host_left(part.host.name(), surface);
    }

    /// Opens the Recipe called `name` (the app does: it may use other
    /// Hosts' windows).
    pub(super) fn request_recipe(&mut self, name: &str) {
        self.requests
            .push(WindowRequest::OpenRecipe(name.to_owned()));
    }

    /// Stops the parts under way: the window is closing.
    pub(super) fn cancel_recipe_parts(&mut self) {
        if matches!(self.dialog, Some(OpenDialog::Approval(_))) {
            self.dialog = None;
        }
        for part in self.recipe_parts.drain(..) {
            part.stage.abort();
        }
    }
}

/// What a window says of Tabs of `recipe` that were created without their
/// commands, though nobody chose that.
fn unrun_notice(recipe: &str, tabs: &[String]) -> String {
    let (which, their, sessions) = match tabs {
        [tab] => (format!("Tab {tab}"), "its", "Session"),
        _ => (format!("Tabs {}", tabs.join(", ")), "their", "Sessions"),
    };
    format!(
        "Recipe {recipe}'s {which} started without running {their} commands: {their} \
         {sessions} ended while the Recipe opened. \"Run Recipe commands again\" runs them."
    )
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

#[cfg(test)]
mod tests {
    use super::unrun_notice;

    #[test]
    fn the_notice_names_the_tabs_whose_commands_did_not_run() {
        assert_eq!(
            unrun_notice("api", &["server".to_owned()]),
            "Recipe api's Tab server started without running its commands: its Session ended \
             while the Recipe opened. \"Run Recipe commands again\" runs them."
        );
        assert_eq!(
            unrun_notice("api", &["server".to_owned(), "logs".to_owned()]),
            "Recipe api's Tabs server, logs started without running their commands: their \
             Sessions ended while the Recipe opened. \"Run Recipe commands again\" runs them."
        );
    }
}
