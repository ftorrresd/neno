//! What checking the config file needs to know from outside it.

use std::collections::BTreeSet;

use crate::ssh::SshConfig;

/// What [`super::Config::parse`] needs besides the file's text: the
/// aliases of ~/.ssh/config, which are Hosts without an entry in the file,
/// so that Recipes can name them. `neno config check`, [`super::LiveConfig`]
/// and [`super::ConfigEdit`] check alike, with
/// [`CheckContext::for_current_user`].
///
/// The default knows nothing outside the file: no ssh_config.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckContext {
    /// The concrete names of `Host` lines in ~/.ssh/config and the files it
    /// includes ([`SshConfig::aliases`]).
    pub ssh_aliases: BTreeSet<String>,
    /// Why ~/.ssh/config couldn't be read, if it couldn't: no alias is
    /// known then, and the reports of unknown Hosts say why.
    pub ssh_config_problem: Option<String>,
}

impl CheckContext {
    /// The aliases of `ssh`'s file, read now.
    pub fn from_ssh_config(ssh: &SshConfig) -> CheckContext {
        match ssh.aliases() {
            Ok(aliases) => CheckContext {
                ssh_aliases: aliases.into_iter().collect(),
                ssh_config_problem: None,
            },
            Err(error) => CheckContext {
                ssh_aliases: BTreeSet::new(),
                ssh_config_problem: Some(error.to_string()),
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

    /// Whether `name` is an alias in ssh_config.
    pub fn is_ssh_alias(&self, name: &str) -> bool {
        self.ssh_aliases.contains(name)
    }
}
