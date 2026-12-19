//! Hosts in the config file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::Severity;
use super::file::HostEntry;
use super::parse::{Part, Problems, Segment, Source};
use crate::local::LOCAL_HOST;
use crate::ssh::{AuthMethod, Destination, ResolvedHost, SshConfig, SshConfigError};

/// A Host from the config file's `[hosts.<name>]` table. Any alias from
/// `~/.ssh/config` is also a Host without an entry ([`Host::alias`]); an
/// entry adds to what ssh_config says, like `ssh -l user -p port -i file`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    /// The Host's name: its key in `[hosts]`, shown in the window title and
    /// the host picker, and what Recipes and the Workspace refer to.
    pub name: String,
    /// The host name, IP address or ssh_config alias to connect to.
    /// `None`: the name.
    pub address: Option<String>,
    /// The remote user. `None`: ssh_config's `User`, else the local user.
    pub user: Option<String>,
    /// The SSH port. `None`: ssh_config's `Port`, else 22.
    pub port: Option<u16>,
    /// A private key file to try before the keys ssh_config names, as
    /// written (`~` is the home directory).
    pub identity_file: Option<PathBuf>,
    /// Whether programs on the Host may write to the local clipboard (OSC
    /// 52). `clipboard-write` in the file; true unless turned off.
    pub clipboard_write: bool,
    /// The Host's own Theme, by name (checked: it exists). `None`: the
    /// default Theme ([`super::Config::theme_name_for`]).
    pub theme: Option<String>,
}

impl Host {
    /// The Local Host ([`LOCAL_HOST`]).
    pub fn local() -> Host {
        Host::alias(LOCAL_HOST)
    }

    /// Whether this is the Local Host, reached without SSH.
    pub fn is_local(&self) -> bool {
        self.name == LOCAL_HOST
    }

    /// What the user sees for the Host in windows, notices and
    /// notifications: its name, or for the Local Host this computer's name
    /// marked "(local)" ([`crate::local::display_name`]). The config file
    /// and the command line use [`Host::name`].
    pub fn display_name(&self) -> String {
        if self.is_local() {
            crate::local::display_name()
        } else {
            self.name.clone()
        }
    }

    /// A Host that is just a name: an alias from `~/.ssh/config`, or a host
    /// name, with everything else from ssh_config.
    pub fn alias(name: impl Into<String>) -> Host {
        Host {
            name: name.into(),
            address: None,
            user: None,
            port: None,
            identity_file: None,
            clipboard_write: true,
            theme: None,
        }
    }

    /// What to resolve through ssh_config ([`crate::ssh::SshConfig::resolve`]):
    /// the address (or the name), with the Host's own user and port.
    pub fn destination(&self) -> Destination {
        Destination {
            host: self.address.clone().unwrap_or_else(|| self.name.clone()),
            user: self.user.clone(),
            port: self.port,
        }
    }

    /// What to connect to, and how: [`Host::destination`] resolved through
    /// ssh_config (read afresh), then the Host's `identity_file` put first,
    /// like `ssh -i`: its key is offered through the agent before
    /// ssh_config's keys, and as a file before their files. It is used
    /// even when ssh_config turns key files off. Call it before every
    /// connect.
    pub fn resolve(&self, ssh: &SshConfig) -> Result<ResolvedHost, SshConfigError> {
        let mut resolved = ssh.resolve(&self.destination())?;
        if let Some(file) = &self.identity_file {
            add_key_file(
                &mut resolved.target.auth,
                expand_home(file, &ssh.local.home),
            );
        }
        Ok(resolved)
    }
}

/// `~` and `~/…` are in `home`, and so are relative paths: neno has no
/// working directory of its own to be relative to.
fn expand_home(path: &Path, home: &Path) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => home.join(path),
    }
}

/// Puts `file` first among the key files of `auth`.
fn add_key_file(auth: &mut Vec<AuthMethod>, file: PathBuf) {
    if let Some(AuthMethod::AgentKeys { key_files, .. }) = auth
        .iter_mut()
        .find(|method| matches!(method, AuthMethod::AgentKeys { .. }))
    {
        key_files.insert(0, file.clone());
    } else if let Some((index, socket)) =
        auth.iter()
            .enumerate()
            .find_map(|(index, method)| match method {
                AuthMethod::Agent(socket) => Some((index, socket.clone())),
                _ => None,
            })
    {
        let key_files = vec![file.clone()];
        auth.insert(index, AuthMethod::AgentKeys { socket, key_files });
    }
    // Before the first key file; else after the agent; else first.
    let first_file = auth
        .iter()
        .position(|method| {
            matches!(
                method,
                AuthMethod::KeyFile(_) | AuthMethod::Certificate { .. }
            )
        })
        .or_else(|| {
            auth.iter()
                .rposition(|method| {
                    matches!(method, AuthMethod::Agent(_) | AuthMethod::AgentKeys { .. })
                })
                .map(|agent| agent + 1)
        })
        .unwrap_or(0);
    auth.insert(first_file, AuthMethod::KeyFile(file));
}

/// The Hosts of `[hosts]`, in file order, checked. Entries with errors are
/// left out.
pub(super) fn hosts(
    entries: BTreeMap<String, HostEntry>,
    context: &super::CheckContext,
    source: &Source<'_>,
    problems: &mut Problems<'_, '_>,
) -> Vec<Host> {
    let mut hosts: Vec<(usize, Host)> = Vec::new();
    for (name, entry) in entries {
        let path = [Segment::Key("hosts".into()), Segment::Key(name.clone())];
        let field = |key: &str| {
            let mut path = path.to_vec();
            path.push(Segment::Key(key.into()));
            path
        };
        let errors_before = problems.error_count();
        if name == LOCAL_HOST {
            local_host_problems(&entry, &field, problems);
        } else {
            ssh_host_problems(&name, &entry, &path, &field, problems);
        }
        let theme = super::theme::host_theme(&name, entry.theme, context, problems);
        if problems.error_count() > errors_before {
            continue;
        }
        hosts.push((
            source.key_offset(&path),
            Host {
                name,
                address: entry.address,
                user: entry.user,
                port: entry.port.map(|port| port.0),
                identity_file: entry.identity_file.map(PathBuf::from),
                clipboard_write: entry.clipboard_write.unwrap_or(true),
                theme,
            },
        ));
    }
    hosts.sort_by_key(|(offset, _)| *offset);
    hosts.into_iter().map(|(_, host)| host).collect()
}

/// Reports the settings `[hosts.local]` can't have: the Local Host is
/// this computer, reached without SSH (ADR 0019).
fn local_host_problems(
    entry: &HostEntry,
    field: &dyn Fn(&str) -> Vec<Segment>,
    problems: &mut Problems<'_, '_>,
) {
    for (key, _) in entry.ssh_settings().iter().filter(|(_, set)| *set) {
        problems.error(
            &field(key),
            Part::Key,
            format!(
                "`local` is the Local Host, this computer, reached without SSH: \
                 it has no `{key}`. To reach this computer over SSH, give the Host \
                 another name"
            ),
        );
    }
}

/// Reports what's wrong with the entry of a Host reached over SSH, and
/// warns when its name is another spelling of `local`.
fn ssh_host_problems(
    name: &str,
    entry: &HostEntry,
    path: &[Segment],
    field: &dyn Fn(&str) -> Vec<Segment>,
    problems: &mut Problems<'_, '_>,
) {
    if let Some(problem) = name_problem(name) {
        problems.error(path, Part::Key, problem);
    } else if entry.address.is_none() && address_problem(name).is_some() {
        problems.error(
            path,
            Part::Key,
            "this name isn't a host name or ~/.ssh/config alias, so the Host needs an `address`",
        );
    }
    if let Some(warning) = local_spelling_warning(name) {
        problems.add(Severity::Warning, path, Part::Key, warning);
    }
    if let Some(problem) = entry.address.as_deref().and_then(address_problem) {
        problems.error(&field("address"), Part::Value, problem);
    }
    if let Some(problem) = entry.user.as_deref().and_then(user_problem) {
        problems.error(&field("user"), Part::Value, problem);
    }
    if entry.identity_file.as_deref() == Some("") {
        problems.error(&field("identity-file"), Part::Value, "the path is empty");
    }
}

/// A warning for a Host name that is `local` in another case, such as
/// `Local`: it names a Host reached over SSH, not the Local Host.
pub(super) fn local_spelling_warning(name: &str) -> Option<String> {
    (name != LOCAL_HOST && name.eq_ignore_ascii_case(LOCAL_HOST)).then(|| {
        format!(
            "`{name}` is a Host reached over SSH: `local` is the Local Host, this \
             computer, and Host names are case-sensitive. Write `local` for this computer"
        )
    })
}

/// Warns about an ssh_config alias called `local`: the Local Host shadows
/// it. The warning is at `[hosts.local]`, if the file has it.
pub(super) fn shadowed_alias(context: &super::CheckContext, problems: &mut Problems<'_, '_>) {
    if !context.is_ssh_alias(LOCAL_HOST) {
        return;
    }
    let path = [
        Segment::Key("hosts".into()),
        Segment::Key(LOCAL_HOST.into()),
    ];
    problems.add(
        Severity::Warning,
        &path,
        Part::Key,
        "~/.ssh/config has a `Host local` alias, which neno never connects to: \
         `local` is the Local Host, this computer. To reach that alias's host, \
         give the alias another name",
    );
}

fn name_problem(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("a Host's name can't be empty")
    } else if name.chars().any(char::is_control) {
        Some("a Host's name can't contain control characters")
    } else if name.trim() != name {
        Some("a Host's name can't start or end with a space")
    } else {
        None
    }
}

fn address_problem(address: &str) -> Option<&'static str> {
    if address.is_empty() {
        Some("the address is empty")
    } else if address.chars().any(|c| c.is_whitespace() || c.is_control()) {
        Some("an address can't contain spaces or control characters")
    } else if address.starts_with('-') {
        Some("an address can't start with `-`")
    } else {
        None
    }
}

fn user_problem(user: &str) -> Option<&'static str> {
    if user.is_empty() {
        Some("the user name is empty")
    } else if user.chars().any(char::is_control) {
        Some("a user name can't contain control characters")
    } else {
        None
    }
}
