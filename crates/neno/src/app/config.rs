//! The config file as the app uses it: reloaded when it is saved, with a
//! bad file leaving the last good configuration in effect.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use neno_client_core::config::{Config, ConfigWatcher, LiveConfig, Reload};
use neno_theme::ThemeCatalogue;

use super::commands::Commands;
use super::core::Wake;

/// The configuration the app's windows use, and what is wrong with the
/// config file, if anything. [`AppConfig::watch`] the file, then call
/// [`AppConfig::reload_if_changed`] whenever the event loop wakes, and
/// hand the result to every window
/// ([`Connection::configure`](super::Connection::configure)).
pub struct AppConfig {
    live: LiveConfig,
    commands: Commands,
    /// Set by the watcher when the file may have changed.
    changed: Arc<AtomicBool>,
    watcher: Option<ConfigWatcher>,
}

impl AppConfig {
    /// The configuration `live` holds: the file's, or the defaults if it
    /// can't be used.
    pub fn new(live: LiveConfig) -> AppConfig {
        AppConfig {
            commands: Commands::from_config(live.config()),
            live,
            changed: Arc::new(AtomicBool::new(false)),
            watcher: None,
        }
    }

    /// Watches the config file: after it may have changed, `wake` is called
    /// (on the watcher's thread) and the next
    /// [`AppConfig::reload_if_changed`] reads it again.
    pub fn watch(&mut self, wake: Wake) -> io::Result<()> {
        let changed = self.changed.clone();
        let watcher = ConfigWatcher::start(self.live.path(), move || {
            changed.store(true, Ordering::Release);
            wake();
        })?;
        self.watcher = Some(watcher);
        Ok(())
    }

    /// Reads the file again if the watcher said it may have changed:
    /// `None` if it didn't. Cheap enough to call on every wake.
    pub fn reload_if_changed(&mut self) -> Option<Reload> {
        if !self.changed.swap(false, Ordering::AcqRel) {
            return None;
        }
        let reload = self.live.reload();
        if reload == Reload::Applied {
            self.commands = Commands::from_config(self.live.config());
        }
        Some(reload)
    }

    /// Has the next [`AppConfig::reload_if_changed`] read the file again
    /// (the app itself just changed it).
    pub fn mark_changed(&self) {
        self.changed.store(true, Ordering::Release);
    }

    /// The configuration in effect.
    pub fn config(&self) -> &Arc<Config> {
        self.live.config()
    }

    /// The config file as last read: its path, warnings and problem.
    pub fn live(&self) -> &LiveConfig {
        &self.live
    }

    /// The commands and the keys bound to them.
    pub fn commands(&self) -> &Commands {
        &self.commands
    }

    /// Why the config file as saved isn't in effect, for the windows to
    /// show: its path, the first error's line and message.
    pub fn problem(&self) -> Option<String> {
        self.live.problem().map(ToString::to_string)
    }

    /// What the config file in effect warns about, for the windows to
    /// show (a Theme it names that is gone, a key of a Recipe it no longer
    /// has): its path, the first warning's line and message.
    pub fn warning(&self) -> Option<String> {
        let warnings = self.live.warnings();
        let first = warnings.first()?;
        let mut shown = format!("{}, {first}", self.live.path().display());
        match warnings.len() {
            1 => {}
            2 => shown.push_str(" (and 1 more warning)"),
            n => shown.push_str(&format!(" (and {} more warnings)", n - 1)),
        }
        Some(shown)
    }

    /// Every Theme by name: bundled, and from the themes folder.
    pub fn themes(&self) -> &ThemeCatalogue {
        self.live.themes()
    }

    /// Why a Theme file as saved isn't in effect, for the windows to show:
    /// the first such file's path, its first error's line and message, and
    /// how many other files have errors.
    pub fn theme_problem(&self) -> Option<String> {
        let problems = self.live.theme_problems();
        let first = problems.first()?;
        let mut shown = first.path.display().to_string();
        if let Some(error) = first.errors.first() {
            shown.push_str(&format!(", {error}"));
        }
        match problems.len() {
            1 => {}
            2 => shown.push_str(" (and 1 more Theme file)"),
            n => shown.push_str(&format!(" (and {} more Theme files)", n - 1)),
        }
        Some(shown)
    }
}
