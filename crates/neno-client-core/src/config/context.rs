//! What checking the config file needs to know from outside it.

use std::collections::BTreeSet;
use std::path::Path;

use crate::ssh::SshConfig;

/// What [`super::Config::parse`] needs besides the file's text: the
/// aliases of ~/.ssh/config, which are Hosts without an entry in the file,
/// so that Recipes can name them, and the Themes of the themes folder, which
/// `theme` can name. `neno config check`, [`super::LiveConfig`] and
/// [`super::ConfigEdit`] check alike, with [`CheckContext::for_config_file`];
/// `neno config check` also lists the installed font families.
///
/// The default knows nothing outside the file: no ssh_config, no themes
/// folder, no fonts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckContext {
    /// The concrete names of `Host` lines in ~/.ssh/config and the files it
    /// includes ([`SshConfig::aliases`]).
    pub ssh_aliases: BTreeSet<String>,
    /// Why ~/.ssh/config couldn't be read, if it couldn't: no alias is
    /// known then, and the reports of unknown Hosts say why.
    pub ssh_config_problem: Option<String>,
    /// The font families installed on this computer, for checking
    /// `[font] family` (a family that isn't installed is a warning).
    /// `None` doesn't check it: listing them means reading every font
    /// file, so only `neno config check` does (with neno-render's
    /// `Fonts::families`), and a window says so when it can't use a
    /// family.
    pub font_families: Option<BTreeSet<String>>,
    /// The names of the Themes in the themes folder
    /// ([`super::themes_folder`]), as their files name them. A file with
    /// errors still names its Theme: its errors are the Theme file's, and
    /// the config file naming it is fine.
    pub user_themes: BTreeSet<String>,
}

impl CheckContext {
    /// The aliases of `ssh`'s file, read now.
    pub fn from_ssh_config(ssh: &SshConfig) -> CheckContext {
        match ssh.aliases() {
            Ok(aliases) => CheckContext {
                ssh_aliases: aliases.into_iter().collect(),
                ..CheckContext::default()
            },
            Err(error) => CheckContext {
                ssh_config_problem: Some(error.to_string()),
                ..CheckContext::default()
            },
        }
    }

    /// The aliases of the ~/.ssh/config of the account running neno, read
    /// now. Without a home directory there is no ssh_config.
    pub fn for_current_user() -> CheckContext {
        SshConfig::for_current_user()
            .map(|ssh| CheckContext::from_ssh_config(&ssh))
            .unwrap_or_default()
    }

    /// What checking the config file at `path` needs: the aliases of the
    /// current account's ~/.ssh/config and the Themes of the themes folder
    /// next to the file, read now.
    pub fn for_config_file(path: &Path) -> CheckContext {
        CheckContext::for_current_user().with_themes_folder(&super::themes_folder(path))
    }

    /// This context, knowing the Themes of the themes folder `folder`
    /// (none if it can't be read).
    pub fn with_themes_folder(mut self, folder: &Path) -> CheckContext {
        self.user_themes = super::themes::theme_names(folder);
        self
    }

    /// Whether a Theme named `name` exists, bundled or in the themes
    /// folder; names compare case-insensitively.
    pub fn has_theme(&self, name: &str) -> bool {
        let wanted = name.to_lowercase();
        neno_theme::bundled_theme(name).is_some()
            || self
                .user_themes
                .iter()
                .any(|theme| theme.to_lowercase() == wanted)
    }

    /// Whether `name` is an alias in ssh_config.
    pub fn is_ssh_alias(&self, name: &str) -> bool {
        self.ssh_aliases.contains(name)
    }

    /// Whether a font family named `name` (in any case) is installed;
    /// `None` if the installed families aren't known.
    pub fn has_font_family(&self, name: &str) -> Option<bool> {
        let families = self.font_families.as_ref()?;
        Some(
            families
                .iter()
                .any(|family| family.eq_ignore_ascii_case(name)),
        )
    }
}
