//! The Recipes whose commands the user approved on this computer (ADR
//! 0017), shared by every window and kept in the Workspace state file, so
//! that the same content never asks twice.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use neno_client_core::workspace::{RecipeApproval, Workspace, WorkspaceError};

/// The approvals of Recipes' commands, by Recipe name and content hash
/// ([`neno_client_core::recipes::approval_hash`]). Cheap to clone; clones
/// share them.
#[derive(Clone, Debug, Default)]
pub struct RecipeApprovals {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug, Default)]
struct Inner {
    /// What is kept in memory: the file's approvals, and those given since
    /// (also when the file can't be written).
    approvals: Workspace,
    /// The Workspace state file they are saved in; `None`: kept in memory
    /// only.
    file: Option<PathBuf>,
}

impl RecipeApprovals {
    /// Approvals kept in memory only, starting with none.
    pub fn in_memory() -> RecipeApprovals {
        RecipeApprovals::default()
    }

    /// The approvals saved in the Workspace state file at `path`, saved
    /// there again after each new one. A file that can't be read, or that a
    /// newer neno wrote, is left alone: approvals are then kept in memory
    /// only, so each Recipe asks again after a restart.
    pub fn load(path: PathBuf) -> RecipeApprovals {
        let (approvals, file) = match Workspace::load(&path) {
            Ok(workspace) => (workspace.recipe_approvals, Some(path)),
            Err(error) => {
                eprintln!("neno: approvals of Recipe commands aren't kept: {error}");
                (Vec::new(), None)
            }
        };
        let approvals = Workspace {
            recipe_approvals: approvals,
            ..Workspace::default()
        };
        RecipeApprovals {
            inner: Arc::new(Mutex::new(Inner { approvals, file })),
        }
    }

    /// The approvals at the Workspace state file's usual place
    /// ([`Workspace::default_path`]), or in memory without a home.
    pub fn at_default_path() -> RecipeApprovals {
        match Workspace::default_path() {
            Some(path) => RecipeApprovals::load(path),
            None => RecipeApprovals::in_memory(),
        }
    }

    /// Whether the Recipe `recipe` with this content was approved here.
    pub fn is_approved(&self, recipe: &str, hash: &str) -> bool {
        self.lock().approvals.is_approved(recipe, hash)
    }

    /// Records the user's approval of the Recipe `recipe` with this
    /// content, and saves it.
    pub fn approve(&self, recipe: &str, hash: &str) {
        let mut inner = self.lock();
        inner.approvals.approve(recipe, hash);
        if let Some(path) = &inner.file
            && let Err(error) = save(path, &inner.approvals.recipe_approvals)
        {
            eprintln!("neno: the approval of Recipe {recipe}'s commands isn't kept: {error}");
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Writes `approvals` into the Workspace state file, keeping what else it
/// holds.
fn save(path: &Path, approvals: &[RecipeApproval]) -> Result<(), WorkspaceError> {
    let mut workspace = Workspace::load(path)?;
    workspace.recipe_approvals = approvals.to_vec();
    workspace.save(path)
}
