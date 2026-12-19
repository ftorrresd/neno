//! "Run Recipe commands again" (`recipe.run_again`, ADR 0017): the active
//! Tab's Session records the Recipe and Tab that created it, and the
//! command types that Tab's commands into it again, as the config file
//! has them now (after a reboot, say, when Recovery ran nothing).
//!
//! - **When it applies.** Only in a Tab whose Session records a Recipe and
//!   Tab that are still in the config file, that Tab still on this
//!   window's Host, with the Host connected and
//!   the window in Control ([`Window::recipe_tab`] fills the command
//!   context).
//! - **Approval.** The same rule as opening the Recipe: unless this exact
//!   Recipe content ([`approval_hash`]) was approved on this computer, a
//!   dialog lists every Tab's Host, starting directory and commands, and
//!   only "Run" runs them (and remembers the approval).
//! - **One run at a time.** The worker refuses a run while one is in
//!   progress; the window says so in a banner, and queues nothing.
//!
//! The commands go to the worker in the request and are never stored.

use neno_client_core::config::Recipe;
use neno_client_core::recipes::approval_hash;
use neno_proto::{Error, ErrorCode};
use neno_render::ui::{Banner, BannerKind, Dialog, DialogButton};

use super::super::surface::Surface;
use super::Window;
use super::dialogs::OpenDialog;
use super::recipes::recipe_listing;

/// The run-again dialog's buttons.
const RUN: &str = "recipe-run-again";
const CANCEL: &str = "recipe-run-again-cancel";

/// A run-again dialog on screen: what it asks about.
pub(super) struct RunAgain {
    /// The Tab whose Session runs the commands.
    tab: u64,
    /// The Recipe as the dialog shows it, and its Tab's name.
    recipe: Recipe,
    tab_name: String,
    hash: String,
}

impl Window {
    /// The Recipe and Tab of the config file that the active Tab's Session
    /// records, if both still exist and that Tab is still on this window's
    /// Host (moved to another, its commands are meant for that Host).
    pub(super) fn recipe_tab(&self) -> Option<(&Recipe, &str)> {
        let active = self.active_tab()?;
        let host = active.connection().name();
        let link = active.session()?.recipe()?;
        let recipe = self.recipe_book.iter().find(|r| r.name == link.recipe)?;
        let tab = recipe
            .tabs
            .iter()
            .find(|tab| tab.name == link.tab && tab.host == *host)?;
        Some((recipe, tab.name.as_str()))
    }

    /// Runs the active Tab's Recipe commands again, asking first unless
    /// the Recipe's content was approved on this computer.
    pub(super) fn run_recipe_again(&mut self, surface: &mut dyn Surface) {
        let (Some(tab), Some((recipe, tab_name))) = (self.active, self.recipe_tab()) else {
            return;
        };
        let recipe = recipe.clone();
        let tab_name = tab_name.to_owned();
        let hash = approval_hash(&recipe, &self.recipe_hosts);
        if self.approvals.is_approved(&recipe.name, &hash) {
            self.send_run_again(tab, &recipe, &tab_name, surface);
            return;
        }
        self.menu = None;
        self.close_palette(surface);
        if self.view.ui().overlay().is_some() {
            // Another dialog asks something first; the user can ask again.
            return;
        }
        let dialog = run_again_dialog(&recipe, &tab_name);
        let run = RunAgain {
            tab,
            recipe,
            tab_name,
            hash,
        };
        self.open_dialog(OpenDialog::RunAgain(run), dialog, surface);
    }

    /// The Recipe whose run-again dialog the window shows, if it shows one.
    pub fn run_again_asked(&self) -> Option<&str> {
        match &self.dialog {
            Some(OpenDialog::RunAgain(run)) => Some(run.recipe.name.as_str()),
            _ => None,
        }
    }

    /// The run-again dialog was answered (`None`: dismissed).
    pub(super) fn run_again_answered(
        &mut self,
        run: RunAgain,
        button: Option<&str>,
        surface: &mut dyn Surface,
    ) {
        if button == Some(RUN) {
            self.approvals.approve(&run.recipe.name, &run.hash);
            self.send_run_again(run.tab, &run.recipe, &run.tab_name, surface);
        }
    }

    /// Asks the Tab's worker to run the Recipe Tab's commands.
    fn send_run_again(
        &mut self,
        tab: u64,
        recipe: &Recipe,
        tab_name: &str,
        surface: &mut dyn Surface,
    ) {
        let commands = recipe
            .tabs
            .iter()
            .find(|t| t.name == tab_name)
            .map(|t| t.commands.clone())
            .unwrap_or_default();
        if commands.is_empty() {
            self.run_again_banner(
                format!(
                    "Tab {tab_name} of Recipe {} has no commands to run.",
                    recipe.name
                ),
                surface,
            );
            return;
        }
        let Some(target) = self.tabs.iter_mut().find(|t| t.id == tab) else {
            return;
        };
        let sent = match target.attached() {
            Some(session) => session.run_commands(commands).map_err(|e| e.to_string()),
            None => Err("the Session isn't attached".to_owned()),
        };
        match sent {
            Ok(()) => target.running_again = true,
            Err(error) => self.run_again_banner(
                format!("Recipe {}'s commands weren't run: {error}", recipe.name),
                surface,
            ),
        }
    }

    /// The worker answered a run-again request of Tab `tab`.
    pub(super) fn ran_again(
        &mut self,
        tab: u64,
        result: Result<(), Error>,
        surface: &mut dyn Surface,
    ) {
        let Err(error) = result else {
            return;
        };
        let name = self
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .map(|t| t.label())
            .unwrap_or_default();
        let text = match error.code() {
            ErrorCode::RunInProgress => format!(
                "Nothing was run in {name}: its Recipe commands are still running. \
                 Run them again once the last one has stopped."
            ),
            ErrorCode::NotInControl => {
                format!("Nothing was run in {name}: another computer has Control of it.")
            }
            ErrorCode::NoRecipe => format!("Nothing was run in {name}: no Recipe created it."),
            _ => format!("Nothing was run in {name}: {}", error.message),
        };
        self.run_again_banner(text, surface);
    }

    fn run_again_banner(&mut self, text: String, surface: &mut dyn Surface) {
        eprintln!("neno: {text}");
        let id = self.next_banner_id();
        self.show_banner(
            Banner::new(id, BannerKind::Warning, text).dismissible(),
            surface,
        );
    }
}

/// The run-again dialog: what the approval covers (every Tab of the
/// Recipe), and which Tab's commands run now.
fn run_again_dialog(recipe: &Recipe, tab: &str) -> Dialog {
    Dialog::new(format!("Run the commands of Recipe {} again?", recipe.name))
        .with_body(format!(
            "This Session types Tab {tab}'s commands at its prompt. They changed since you \
             last approved them, or you never did: check them, other programs can edit your \
             config file."
        ))
        .with_detail(recipe_listing(recipe))
        .with_button(DialogButton::new(CANCEL, "Cancel").as_default())
        .with_button(DialogButton::new(RUN, "Run"))
}
