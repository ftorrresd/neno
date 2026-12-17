//! The user's ssh_config: turning a Host's address, which may be any alias
//! from `~/.ssh/config`, into the [`SshTarget`] that `ssh` would connect to.
//!
//! The file is read afresh by every [`SshConfig::resolve`], so edits apply
//! on the next connect.

use std::fs::File;
use std::io::{self, BufReader};
use std::path::PathBuf;

use sha1::{Digest, Sha1};
use ssh2_config::{HostParams, HostQuery, ParseRule, PubkeyAuthentication};

use super::auth::{AgentSocket, AuthMethod};
use super::client::SshTarget;
use super::known_hosts::KnownHostsFiles;

mod warnings;

pub use warnings::ConfigWarning;
use warnings::SkippedMatches;

/// The key files `ssh` tries when ssh_config names none (OpenSSH 9.9; the
/// XMSS and DSA keys it also lists can't be used by neno).
const DEFAULT_IDENTITY_FILES: [&str; 5] = [
    "id_rsa",
    "id_ecdsa",
    "id_ecdsa_sk",
    "id_ed25519",
    "id_ed25519_sk",
];

/// The user's ssh_config, and what's needed to resolve a [`Destination`]
/// against it.
#[derive(Clone, Debug)]
pub struct SshConfig {
    /// The ssh_config file, normally `~/.ssh/config`. A missing file is the
    /// same as an empty one.
    pub path: PathBuf,
    /// The local account connecting.
    pub local: LocalAccount,
    /// neno's own known_hosts file, which every resolved target uses
    /// (ADR 0008).
    pub neno_known_hosts: PathBuf,
}

/// The local account that connects: the defaults and `%` tokens of
/// ssh_config come from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalAccount {
    /// The user name (`%u`, and the remote user when nothing sets one).
    pub user: String,
    /// The home directory (`~`, `%d`).
    pub home: PathBuf,
    /// The user ID (`%i`).
    pub uid: u32,
    /// The local machine's host name (`%l`; `%L` is its first label).
    pub host_name: String,
}

/// What a Host names: an ssh_config alias or a host name, and the user and
/// port the Host sets itself, if any. Like `ssh -l user -p port alias`, the
/// Host's own user and port win over ssh_config's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    /// The alias or host name, as `Host` patterns see it.
    pub host: String,
    /// The remote user, if the Host sets one.
    pub user: Option<String>,
    /// The port, if the Host sets one.
    pub port: Option<u16>,
}

impl LocalAccount {
    /// The account running neno: its user ID; its name and home directory
    /// from `/etc/passwd`, or from `USER` (`LOGNAME`) and `HOME` for
    /// accounts only a directory service knows; `HOME` wins when set, as
    /// for the known_hosts files. `None` without a name or home directory.
    pub fn current() -> Option<LocalAccount> {
        use std::os::unix::fs::MetadataExt;

        let uid = std::fs::metadata("/proc/self").ok()?.uid();
        let passwd = std::fs::read_to_string("/etc/passwd").ok();
        let entry = passwd.as_deref().and_then(|passwd| {
            passwd.lines().find_map(|line| {
                let fields: Vec<&str> = line.split(':').collect();
                (fields.len() >= 7 && fields[2].parse() == Ok(uid)).then(|| (fields[0], fields[5]))
            })
        });
        let variable = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let user = match entry {
            Some((name, _)) => name.to_owned(),
            None => variable("USER").or_else(|| variable("LOGNAME"))?,
        };
        let home = variable("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .or_else(|| entry.map(|(_, home)| PathBuf::from(home)))?;
        let host_name = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .map(|name| name.trim().to_owned())
            .unwrap_or_default();
        Some(LocalAccount {
            user,
            home,
            uid,
            host_name,
        })
    }
}

impl Destination {
    /// An alias or host name, with user and port left to ssh_config.
    pub fn new(host: impl Into<String>) -> Destination {
        Destination {
            host: host.into(),
            user: None,
            port: None,
        }
    }
}

/// A [`Destination`] resolved through ssh_config.
#[derive(Clone, Debug)]
pub struct ResolvedHost {
    /// What to connect to, and how.
    pub target: SshTarget,
    /// The directives that apply to this Host but that neno doesn't honour,
    /// although they change how `ssh` would connect. Show them to the user.
    pub warnings: Vec<ConfigWarning>,
}

/// Why ssh_config couldn't be used.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SshConfigError {
    /// The file exists but couldn't be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The ssh_config file.
        path: PathBuf,
        /// The I/O error.
        #[source]
        source: io::Error,
    },
    /// The file, or a file it includes, isn't valid ssh_config.
    #[error("{} is not valid ssh_config: {reason}", path.display())]
    Parse {
        /// The ssh_config file.
        path: PathBuf,
        /// What the parser said.
        reason: String,
    },
    /// ssh_config refuses connections to this Host (`RefuseConnection`).
    #[error("ssh_config refuses connections to {host}: {message}")]
    Refused {
        /// The alias or host name.
        host: String,
        /// The message `RefuseConnection` gives.
        message: String,
    },
    /// A `%` token or `${VARIABLE}` couldn't be expanded.
    #[error("ssh_config {directive} {value:?}: {reason}")]
    Expand {
        /// The directive, such as `IdentityFile`.
        directive: &'static str,
        /// Its value, as written.
        value: String,
        /// What's wrong with it.
        reason: String,
    },
}

impl SshConfig {
    /// `~/.ssh/config` of the account running neno, with neno's default
    /// known_hosts file. `None` without a home directory.
    pub fn for_current_user() -> Option<SshConfig> {
        let local = LocalAccount::current()?;
        Some(SshConfig {
            path: local.home.join(".ssh/config"),
            local,
            neno_known_hosts: KnownHostsFiles::default_neno_file()?,
        })
    }

    /// Resolves `destination` the way `ssh` does, reading the file afresh.
    pub fn resolve(&self, destination: &Destination) -> Result<ResolvedHost, SshConfigError> {
        let skipped = SkippedMatches::default();
        let hook = skipped.clone();
        let config = self.read()?.match_hook(move |context| hook.decide(context));
        let mut query = HostQuery::new(&destination.host).local_user(&self.local.user);
        if let Some(user) = &destination.user {
            query = query.user(user);
        }
        let params = config.query_with(&query);
        if let Some(message) = &params.refuse_connection {
            return Err(SshConfigError::Refused {
                host: destination.host.clone(),
                message: message.clone(),
            });
        }

        // Like ssh: `HostName` knows only `%h` (the alias) and `%%`, and the
        // resolved name is lower-cased.
        let host = match &params.host_name {
            None => destination.host.clone(),
            Some(name) => expand("HostName", name, false, |token| {
                (token == 'h').then(|| destination.host.clone())
            })?,
        }
        .to_ascii_lowercase();
        let user = destination
            .user
            .clone()
            .or(params.user.clone())
            .unwrap_or_else(|| self.local.user.clone());
        let port = destination.port.or(params.port).unwrap_or(22);
        let tokens = Tokens {
            local: &self.local,
            alias: &destination.host,
            host: &host,
            user: &user,
            port,
            host_key_alias: params.host_key_alias.as_deref(),
        };

        let known_hosts = KnownHostsFiles {
            openssh: self.known_hosts_files(&params, &tokens)?,
            neno: self.neno_known_hosts.clone(),
        };
        let mut target = SshTarget::new(host.clone(), port, user.clone(), known_hosts);
        target.host_key_alias = params.host_key_alias.clone();
        target.auth = self.auth_methods(&params, &tokens)?;
        if let Some(timeout) = params.connect_timeout.filter(|t| !t.is_zero()) {
            target.connect_timeout = timeout;
        }
        // ServerAliveInterval 0 is OpenSSH's "off"; neno keeps its own
        // keepalive then, to notice a dropped link.
        if let Some(interval) = params.server_alive_interval.filter(|i| !i.is_zero()) {
            target.keepalive_interval = Some(interval);
        }
        if let Some(count) = params.server_alive_count_max {
            target.keepalive_max = count.max(1);
        }
        Ok(ResolvedHost {
            target,
            warnings: warnings::warnings(&params, &skipped),
        })
    }

    /// `UserKnownHostsFile` (with `~`, tokens and variables) and
    /// `GlobalKnownHostsFile` (with `~`), or their defaults. `none` means no
    /// files.
    fn known_hosts_files(
        &self,
        params: &HostParams,
        tokens: &Tokens<'_>,
    ) -> Result<Vec<PathBuf>, SshConfigError> {
        let is_none = |files: &[String]| files.len() == 1 && files[0].eq_ignore_ascii_case("none");
        let mut paths = Vec::new();
        match &params.user_known_hosts_file {
            Some(files) if is_none(files) => {}
            Some(files) => {
                for file in files {
                    paths.push(tokens.path("UserKnownHostsFile", file)?);
                }
            }
            None => paths.extend(
                ["known_hosts", "known_hosts2"].map(|name| self.local.home.join(".ssh").join(name)),
            ),
        }
        match &params.global_known_hosts_file {
            Some(files) if is_none(files) => {}
            Some(files) => paths.extend(files.iter().map(|file| tokens.tilde(file))),
            None => paths.extend(
                ["/etc/ssh/ssh_known_hosts", "/etc/ssh/ssh_known_hosts2"].map(PathBuf::from),
            ),
        }
        Ok(paths)
    }

    /// Public-key authentication as `ssh` does it: the agent's keys for the
    /// identity files first, then (without `IdentitiesOnly`) its other
    /// keys, then the identity files themselves.
    fn auth_methods(
        &self,
        params: &HostParams,
        tokens: &Tokens<'_>,
    ) -> Result<Vec<AuthMethod>, SshConfigError> {
        if params.pubkey_authentication == Some(PubkeyAuthentication::No) {
            return Ok(Vec::new());
        }
        let key_files: Vec<PathBuf> = match &params.identity_file {
            Some(files) => files
                .iter()
                .map(|file| tokens.path("IdentityFile", &file.to_string_lossy()))
                .collect::<Result<_, _>>()?,
            None => DEFAULT_IDENTITY_FILES
                .iter()
                .map(|name| self.local.home.join(".ssh").join(name))
                .filter(|path| path.exists())
                .collect(),
        };
        let mut methods = Vec::new();
        if let Some(socket) = self.agent_socket(params, tokens)? {
            if !key_files.is_empty() {
                methods.push(AuthMethod::AgentKeys {
                    socket: socket.clone(),
                    key_files: key_files.clone(),
                });
            }
            if params.identities_only != Some(true) {
                methods.push(AuthMethod::Agent(socket));
            }
        }
        methods.extend(key_files.into_iter().map(AuthMethod::KeyFile));
        Ok(methods)
    }

    /// The agent `IdentityAgent` names: `none`, `SSH_AUTH_SOCK` (the
    /// default), `$VARIABLE` (read now; unset means no agent) or a path.
    fn agent_socket(
        &self,
        params: &HostParams,
        tokens: &Tokens<'_>,
    ) -> Result<Option<AgentSocket>, SshConfigError> {
        let Some(agent) = params.identity_agent.as_deref() else {
            return Ok(Some(AgentSocket::Env));
        };
        if agent.eq_ignore_ascii_case("none") {
            return Ok(None);
        }
        if agent == "SSH_AUTH_SOCK" {
            return Ok(Some(AgentSocket::Env));
        }
        if let Some(variable) = agent.strip_prefix('$') {
            return Ok(std::env::var_os(variable)
                .filter(|path| !path.is_empty())
                .map(|path| AgentSocket::Path(PathBuf::from(path))));
        }
        Ok(Some(AgentSocket::Path(
            tokens.path("IdentityAgent", agent)?,
        )))
    }

    fn read(&self) -> Result<ssh2_config::SshConfig, SshConfigError> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(ssh2_config::SshConfig::default());
            }
            Err(source) => {
                return Err(SshConfigError::Read {
                    path: self.path.clone(),
                    source,
                });
            }
        };
        ssh2_config::SshConfig::default()
            .home_dir(&self.local.home)
            .parse(&mut BufReader::new(file), ParseRule::ALLOW_UNKNOWN_FIELDS)
            .map_err(|error| SshConfigError::Parse {
                path: self.path.clone(),
                reason: error.to_string(),
            })
    }
}

/// Expands `%` tokens with `token` (which knows every token but `%%`), and
/// with `environment`, `${VARIABLE}`s, in one pass like OpenSSH's
/// `percent_dollar_expand`. An unknown token or an unset variable is an
/// error, as in `ssh`.
fn expand(
    directive: &'static str,
    value: &str,
    environment: bool,
    token: impl Fn(char) -> Option<String>,
) -> Result<String, SshConfigError> {
    let error = |reason: String| SshConfigError::Expand {
        directive,
        value: value.to_owned(),
        reason,
    };
    let mut expanded = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find(['%', '$']) {
        expanded.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(variable) = tail.strip_prefix("${").filter(|_| environment) {
            let Some(end) = variable.find('}') else {
                return Err(error("unterminated ${".to_owned()));
            };
            let name = &variable[..end];
            match std::env::var(name) {
                Ok(text) => expanded.push_str(&text),
                Err(_) => return Err(error(format!("environment variable {name} is not set"))),
            }
            rest = &variable[end + 1..];
        } else if let Some(after) = tail.strip_prefix('%') {
            let mut chars = after.chars();
            match chars.next() {
                Some('%') => expanded.push('%'),
                Some(name) => match token(name) {
                    Some(text) => expanded.push_str(&text),
                    None => return Err(error(format!("unknown token %{name}"))),
                },
                None => return Err(error("ends with a lone %".to_owned())),
            }
            rest = chars.as_str();
        } else {
            expanded.push('$');
            rest = &tail[1..];
        }
    }
    expanded.push_str(rest);
    Ok(expanded)
}

/// The values of the `%` tokens of ssh_config(5) for one connection.
struct Tokens<'a> {
    local: &'a LocalAccount,
    /// The alias or host name the Host names (`%n`).
    alias: &'a str,
    /// The resolved host name (`%h`).
    host: &'a str,
    /// The remote user (`%r`).
    user: &'a str,
    /// The port (`%p`).
    port: u16,
    /// `HostKeyAlias`, if set (`%k`, which is `%n` otherwise).
    host_key_alias: Option<&'a str>,
}

impl Tokens<'_> {
    fn value(&self, token: char) -> Option<String> {
        let local_host = self.local.host_name.as_str();
        Some(match token {
            'C' => {
                // OpenSSH's connection hash: SHA-1 of %l%h%p%r%j.
                let digest = Sha1::digest(
                    format!("{local_host}{}{}{}", self.host, self.port, self.user).as_bytes(),
                );
                digest.iter().map(|byte| format!("{byte:02x}")).collect()
            }
            'd' => self.local.home.to_string_lossy().into_owned(),
            'h' => self.host.to_owned(),
            'i' => self.local.uid.to_string(),
            // ProxyJump isn't supported, so there is never a jump host.
            'j' => String::new(),
            'k' => self.host_key_alias.unwrap_or(self.alias).to_owned(),
            'L' => local_host.split('.').next().unwrap_or_default().to_owned(),
            'l' => local_host.to_owned(),
            'n' => self.alias.to_owned(),
            'p' => self.port.to_string(),
            'r' => self.user.to_owned(),
            'u' => self.local.user.clone(),
            _ => return None,
        })
    }

    /// A path option (`IdentityFile`, `UserKnownHostsFile`, …): `~`, then
    /// `${VARIABLE}`s and `%` tokens.
    fn path(&self, directive: &'static str, value: &str) -> Result<PathBuf, SshConfigError> {
        let value = self.tilde(value).to_string_lossy().into_owned();
        expand(directive, &value, true, |token| self.value(token)).map(PathBuf::from)
    }

    /// `~` and `~/…` in the local home directory.
    fn tilde(&self, value: &str) -> PathBuf {
        match value.strip_prefix('~') {
            Some("") => self.local.home.clone(),
            Some(rest) if rest.starts_with('/') => self.local.home.join(&rest[1..]),
            _ => PathBuf::from(value),
        }
    }
}
