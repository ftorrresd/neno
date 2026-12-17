//! The items most recently run from the command palette, shared by every
//! window and kept in the Workspace state file across restarts.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use neno_client_core::workspace::{Workspace, WorkspaceError};
use neno_commands::{ItemKey, RecentItems};

/// The palette's recent list: the latest 50 items run from any window's
/// palette, most recent first. Cheap to clone; clones share the list.
#[derive(Clone, Debug, Default)]
pub struct RecentList {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug, Default)]
struct Inner {
    items: RecentItems,
    /// The Workspace state file it is saved in; `None`: kept in memory
    /// only.
    file: Option<PathBuf>,
}

impl RecentList {
    /// A list that is kept in memory only, starting empty.
    pub fn in_memory() -> RecentList {
        RecentList::default()
    }

    /// The list saved in the Workspace state file at `path` (none if there
    /// is no file yet), saved there again after each change. A file that
    /// can't be read, or that a newer neno wrote, is left alone: the list
    /// then starts empty and is kept in memory only.
    pub fn load(path: PathBuf) -> RecentList {
        let (items, file) = match Workspace::load(&path) {
            Ok(workspace) => (workspace.recent, Some(path)),
            Err(error) => {
                eprintln!("neno: the recent commands aren't kept: {error}");
                (RecentItems::default(), None)
            }
        };
        RecentList {
            inner: Arc::new(Mutex::new(Inner { items, file })),
        }
    }

    /// The list at the Workspace state file's usual place
    /// ([`Workspace::default_path`]), or in memory without a home.
    pub fn at_default_path() -> RecentList {
        match Workspace::default_path() {
            Some(path) => RecentList::load(path),
            None => RecentList::in_memory(),
        }
    }

    /// The items, most recent first.
    pub fn items(&self) -> RecentItems {
        self.lock().items.clone()
    }

    /// Records that `key` was just run, and saves the list.
    pub fn record(&self, key: ItemKey) {
        let mut inner = self.lock();
        inner.items.record(key);
        if let Some(path) = &inner.file
            && let Err(error) = save(path, &inner.items)
        {
            eprintln!("neno: the recent commands aren't kept: {error}");
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Writes `items` into the Workspace state file, keeping what else it
/// holds.
fn save(path: &Path, items: &RecentItems) -> Result<(), WorkspaceError> {
    let mut workspace = Workspace::load(path)?;
    workspace.recent = items.clone();
    workspace.save(path)
}
