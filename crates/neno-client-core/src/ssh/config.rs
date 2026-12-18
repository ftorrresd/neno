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

use russh::keys::ssh_key::public::KeyData;

use super::auth::{AgentSocket, AuthMethod};
use super::client::SshTarget;
use super::key_file::{load_certificate, public_key_of};
use super::known_hosts::KnownHostsFiles;

mod warnings;

pub use warnings::ConfigWarning;
use warnings::SkippedMatches;

/// `PreferredAuthentications` when ssh_config doesn't set it (OpenSSH 9.9).
const DEFAULT_PREFERRED_AUTHENTICATIONS: &str =
    "gssapi-with-mic,hostbased,publickey,keyboard-interactive,password";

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
        let (auth, certificate_warnings) = self.auth_methods(&params, &tokens)?;
        target.auth = auth;
        if let Some(timeout) = params.connect_timeout.filter(|t| !t.is_zero()) {
            target.connect_timeout = timeout;
        }
        // ServerAliveInterval 0 is OpenSSH's "off"; neno keeps its own
        // keepalive then, to notice a dropped link.
        if let Some(interval) = params.server_alive_interval.filter(|i| !i.is_zero()) {
            target.keepalive_interval = Some(interval);
        }
        if let Some(attempts) = params.number_of_password_prompts {
            target.password_attempts = u32::try_from(attempts).unwrap_or(u32::MAX);
        }
        if let Some(count) = params.server_alive_count_max {
            target.keepalive_max = count.max(1);
        }
        Ok(ResolvedHost {
            target,
            warnings: [warnings::warnings(&params, &skipped), certificate_warnings].concat(),
        })
    }

    /// The aliases the file defines, read afresh: every name on a `Host`
    /// line, in the file and the files it `Include`s, in file order and
    /// each once. Patterns (with `*` or `?`) and negated names (`!name`)
    /// aren't aliases, nor is anything in a `Match` block. Like `Host`
    /// patterns, aliases are case-sensitive. A missing file has none.
    pub fn aliases(&self) -> Result<Vec<String>, SshConfigError> {
        let config = self.read()?;
        let mut aliases: Vec<String> = Vec::new();
        let blocks = config
            .get_hosts()
            .iter()
            .filter(|block| block.criteria.is_none());
        for clause in blocks.flat_map(|block| &block.pattern) {
            let concrete = !clause.negated && !clause.pattern.contains(['*', '?']);
            if concrete && !aliases.contains(&clause.pattern) {
                aliases.push(clause.pattern.clone());
            }
        }
        Ok(aliases)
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

    /// The authentication methods `ssh` would use, in
    /// `PreferredAuthentications` order (by default publickey, then
    /// keyboard-interactive, then password), each unless turned off. Also
    /// the warnings for certificate files neno can't offer.
    fn auth_methods(
        &self,
        params: &HostParams,
        tokens: &Tokens<'_>,
    ) -> Result<(Vec<AuthMethod>, Vec<ConfigWarning>), SshConfigError> {
        let mut public_key = Vec::new();
        let mut warnings = Vec::new();
        if params.pubkey_authentication != Some(PubkeyAuthentication::No) {
            (public_key, warnings) = self.public_key_methods(params, tokens)?;
        }
        let mut keyboard_interactive = (params.kbd_interactive_authentication != Some(false))
            .then_some(AuthMethod::KeyboardInteractive);
        let mut password =
            (params.password_authentication != Some(false)).then_some(AuthMethod::Password);
        let preferred = params
            .preferred_authentications
            .as_deref()
            .unwrap_or(DEFAULT_PREFERRED_AUTHENTICATIONS);
        let mut methods = Vec::new();
        for name in preferred.split(',').map(str::trim) {
            match name {
                "publickey" => methods.append(&mut public_key),
                "keyboard-interactive" => methods.extend(keyboard_interactive.take()),
                "password" => methods.extend(password.take()),
                // GSSAPI and host-based logins are named by their own
                // warnings, if turned on.
                _ => {}
            }
        }
        Ok((methods, warnings))
    }

    /// Public-key authentication as `ssh` does it: the agent's keys for the
    /// identity files first, then (without `IdentitiesOnly`) its other
    /// keys, then the identity files themselves, each with the
    /// `CertificateFile` that certifies its key, if any, just before it.
    fn public_key_methods(
        &self,
        params: &HostParams,
        tokens: &Tokens<'_>,
    ) -> Result<(Vec<AuthMethod>, Vec<ConfigWarning>), SshConfigError> {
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
        // Each certificate file, with the key it certifies if it can be read.
        let mut certificates: Vec<(PathBuf, Option<KeyData>)> = Vec::new();
        for file in params.certificate_file.iter().flatten() {
            let path = tokens.path("CertificateFile", &file.to_string_lossy())?;
            let key = load_certificate(&path)
                .ok()
                .map(|certificate| certificate.public_key().clone());
            certificates.push((path, key));
        }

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
        let mut paired = vec![false; certificates.len()];
        for key_file in key_files {
            let key = public_key_of(&key_file);
            for (index, (certificate, certified)) in certificates.iter().enumerate() {
                let matches = match (&key, certified) {
                    (Some(key), Some(certified)) => key.key_data() == certified,
                    _ => false,
                };
                if matches && !paired[index] {
                    paired[index] = true;
                    methods.push(AuthMethod::Certificate {
                        certificate: certificate.clone(),
                        key: key_file.clone(),
                    });
                }
            }
            methods.push(AuthMethod::KeyFile(key_file));
        }
        let warnings = certificates
            .iter()
            .zip(paired)
            .filter(|(_, paired)| !paired)
            .map(|((path, _), _)| ConfigWarning::unpaired_certificate(path))
            .collect();
        Ok((methods, warnings))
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
