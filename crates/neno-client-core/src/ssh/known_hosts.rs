//! neno's own host-key checking (ADR 0008).
//!
//! The user's OpenSSH known_hosts files are read but never written. neno's
//! own file is read too, and it is the only file neno writes. Both are
//! parsed the same way: fields separated by any whitespace, comma-separated
//! host patterns with `*`, `?` and `!`, hashed host names (`|1|salt|hash`),
//! `[host]:port` for ports other than 22, and `@revoked` lines, which refuse
//! a key whatever else lists it. `@cert-authority` lines are ignored (host
//! certificates are P1). Lines that can't be parsed are skipped, as OpenSSH
//! does.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use hmac::{Hmac, KeyInit, Mac};
use russh::keys::ssh_key::known_hosts::{Entry, HostPatterns, Marker};
use russh::keys::{Algorithm, HashAlg, PublicKey};
use sha1::Sha1;

/// The known_hosts files neno consults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownHostsFiles {
    /// OpenSSH known_hosts files (`UserKnownHostsFile` and the global
    /// files). Read on every check, never written.
    pub openssh: Vec<PathBuf>,
    /// neno's own known_hosts file: read on every check, and the only file
    /// neno writes.
    pub neno: PathBuf,
}

impl KnownHostsFiles {
    /// The files for the current user: OpenSSH's defaults
    /// (`~/.ssh/known_hosts`, `~/.ssh/known_hosts2`,
    /// `/etc/ssh/ssh_known_hosts`, `/etc/ssh/ssh_known_hosts2`) and neno's
    /// own [`default_neno_file`](Self::default_neno_file). `None` without a
    /// home directory.
    pub fn for_current_user() -> Option<KnownHostsFiles> {
        let home = home_dir()?;
        Some(KnownHostsFiles {
            openssh: vec![
                home.join(".ssh/known_hosts"),
                home.join(".ssh/known_hosts2"),
                PathBuf::from("/etc/ssh/ssh_known_hosts"),
                PathBuf::from("/etc/ssh/ssh_known_hosts2"),
            ],
            neno: Self::default_neno_file()?,
        })
    }

    /// `$XDG_CONFIG_HOME/neno/known_hosts`, or `~/.config/neno/known_hosts`.
    pub fn default_neno_file() -> Option<PathBuf> {
        let config = match std::env::var_os("XDG_CONFIG_HOME") {
            Some(dir) if Path::new(&dir).is_absolute() => PathBuf::from(dir),
            _ => home_dir()?.join(".config"),
        };
        Some(config.join("neno/known_hosts"))
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
}

/// The name a Host has in known_hosts files: `host` on port 22, otherwise
/// `[host]:port`. Host names are compared in lower case.
pub fn known_hosts_name(host: &str, port: u16) -> String {
    let host = host.to_ascii_lowercase();
    if port == 22 {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

/// Checks host keys against the known_hosts files and records trusted ones
/// in neno's own file. Files are read afresh on every call.
#[derive(Clone, Debug)]
pub struct KnownHosts {
    files: KnownHostsFiles,
}

/// What the known_hosts files say about the key a Host presented.
#[derive(Clone, Debug)]
pub enum HostKeyCheck {
    /// A line for this Host holds this key.
    Known,
    /// No line for this Host holds a key of this type. The user decides.
    New(NewHostKey),
    /// A line for this Host holds a different key of the same type. The
    /// connection is refused until the user trusts the new key.
    Changed(ChangedHostKey),
    /// An `@revoked` line holds this key. It is always refused.
    Revoked(RevokedHostKey),
}

/// A host key no known_hosts file lists for the Host.
#[derive(Clone, Debug)]
pub struct NewHostKey {
    /// The Host's name or address, as looked up in known_hosts.
    pub host: String,
    /// Its SSH port.
    pub port: u16,
    /// The key the Host presented.
    pub key: PublicKey,
    /// Types of other keys already known for this Host (such as
    /// `ecdsa-sha2-nistp256`). Not empty means the Host now shows a key of a
    /// type it didn't show before, which deserves a closer look.
    pub other_known_algorithms: Vec<String>,
}

/// A host key that differs from the one a known_hosts file lists.
#[derive(Clone, Debug)]
pub struct ChangedHostKey {
    /// The Host's name or address, as looked up in known_hosts.
    pub host: String,
    /// Its SSH port.
    pub port: u16,
    /// The key the Host presented now.
    pub key: PublicKey,
    /// The lines holding the outdated key or keys.
    pub outdated: Vec<KnownHostLine>,
}

/// A host key listed on an `@revoked` line.
#[derive(Clone, Debug)]
pub struct RevokedHostKey {
    /// The Host's name or address, as looked up in known_hosts.
    pub host: String,
    /// Its SSH port.
    pub port: u16,
    /// The key the Host presented.
    pub key: PublicKey,
    /// The `@revoked` line.
    pub line: KnownHostLine,
}

/// One line of a known_hosts file.
#[derive(Clone, Debug)]
pub struct KnownHostLine {
    /// The file.
    pub path: PathBuf,
    /// The line number, from 1.
    pub line: usize,
    /// Whether the file is neno's own (otherwise it is an OpenSSH file).
    pub in_neno_file: bool,
    /// The key on that line.
    pub key: PublicKey,
}

impl NewHostKey {
    /// `SHA256:…`, as OpenSSH shows it.
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.key)
    }

    /// The key type, such as `ssh-ed25519`.
    pub fn algorithm(&self) -> String {
        self.key.algorithm().to_string()
    }

    /// The Host's name in known_hosts (`host` or `[host]:port`).
    pub fn known_hosts_name(&self) -> String {
        known_hosts_name(&self.host, self.port)
    }
}

impl ChangedHostKey {
    /// `SHA256:…` of the key the Host presented now.
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.key)
    }

    /// The Host's name in known_hosts (`host` or `[host]:port`).
    pub fn known_hosts_name(&self) -> String {
        known_hosts_name(&self.host, self.port)
    }

    /// When an OpenSSH known_hosts file holds the outdated key, the command
    /// that removes it, such as `ssh-keygen -R '[dev]:2222'`. neno never
    /// edits OpenSSH's files itself.
    pub fn ssh_keygen_advice(&self) -> Option<String> {
        let mut paths: Vec<&Path> = Vec::new();
        for line in self.outdated.iter().filter(|line| !line.in_neno_file) {
            if !paths.contains(&line.path.as_path()) {
                paths.push(&line.path);
            }
        }
        if paths.is_empty() {
            return None;
        }
        let name = shell_quote(&self.known_hosts_name());
        let default = home_dir().map(|home| home.join(".ssh/known_hosts"));
        let commands: Vec<String> = paths
            .into_iter()
            .map(|path| {
                if Some(path) == default.as_deref() {
                    format!("ssh-keygen -R {name}")
                } else {
                    format!(
                        "ssh-keygen -R {name} -f {}",
                        shell_quote(&path.to_string_lossy())
                    )
                }
            })
            .collect();
        Some(format!(
            "To remove the outdated key from OpenSSH's known_hosts, run: {}",
            commands.join(" and ")
        ))
    }
}

impl RevokedHostKey {
    /// `SHA256:…` of the revoked key.
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.key)
    }
}

fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// Quotes `text` for a POSIX shell if it needs it.
fn shell_quote(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:/@%+=,".contains(c));
    if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// A parsed known_hosts line.
struct Line {
    path: PathBuf,
    number: usize,
    in_neno_file: bool,
    entry: Entry,
}

impl Line {
    fn known_host_line(&self) -> KnownHostLine {
        KnownHostLine {
            path: self.path.clone(),
            line: self.number,
            in_neno_file: self.in_neno_file,
            key: self.entry.public_key().clone(),
        }
    }
}

impl KnownHosts {
    /// Checks against `files`.
    pub fn new(files: KnownHostsFiles) -> KnownHosts {
        KnownHosts { files }
    }

    /// The files it reads.
    pub fn files(&self) -> &KnownHostsFiles {
        &self.files
    }

    /// Checks the key a Host presented. `host` is the name or address
    /// looked up in known_hosts (the `HostKeyAlias` if there is one).
    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> HostKeyCheck {
        let name = known_hosts_name(host, port);
        let lines = self.lines_for(&name);
        let same_key = |line: &&Line| line.entry.public_key().key_data() == key.key_data();

        if let Some(revoked) = lines
            .iter()
            .filter(|line| line.entry.marker() == Some(&Marker::Revoked))
            .find(same_key)
        {
            return HostKeyCheck::Revoked(RevokedHostKey {
                host: host.to_owned(),
                port,
                key: key.clone(),
                line: revoked.known_host_line(),
            });
        }
        let plain: Vec<&Line> = lines
            .iter()
            .filter(|line| line.entry.marker().is_none())
            .collect();
        if plain.iter().any(same_key) {
            return HostKeyCheck::Known;
        }
        let algorithm = key.algorithm();
        let outdated: Vec<KnownHostLine> = plain
            .iter()
            .filter(|line| line.entry.public_key().algorithm() == algorithm)
            .map(|line| line.known_host_line())
            .collect();
        if !outdated.is_empty() {
            return HostKeyCheck::Changed(ChangedHostKey {
                host: host.to_owned(),
                port,
                key: key.clone(),
                outdated,
            });
        }
        let mut other_known_algorithms: Vec<String> = Vec::new();
        for line in &plain {
            let other = line.entry.public_key().algorithm().to_string();
            if !other_known_algorithms.contains(&other) {
                other_known_algorithms.push(other);
            }
        }
        HostKeyCheck::New(NewHostKey {
            host: host.to_owned(),
            port,
            key: key.clone(),
            other_known_algorithms,
        })
    }

    /// The types of the keys known for a Host, in file order. Asking the
    /// Host for one of these first keeps a Host with several key types from
    /// looking new (OpenSSH does the same).
    pub fn known_algorithms(&self, host: &str, port: u16) -> Vec<Algorithm> {
        let mut algorithms = Vec::new();
        for line in self.lines_for(&known_hosts_name(host, port)) {
            if line.entry.marker().is_none() {
                let algorithm = line.entry.public_key().algorithm();
                if !algorithms.contains(&algorithm) {
                    algorithms.push(algorithm);
                }
            }
        }
        algorithms
    }

    /// Records `key` as the Host's key in neno's own file, replacing any
    /// key of the same type neno recorded for it before. OpenSSH's files
    /// are never touched. The file is private (0600) and is replaced
    /// atomically.
    pub fn trust(&self, host: &str, port: u16, key: &PublicKey) -> io::Result<()> {
        let name = known_hosts_name(host, port);
        let path = &self.files.neno;
        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => Path::new("."),
        };
        create_private_dir(dir)?;
        let lock = private_file(&lock_path(path), false)?;
        lock.lock()?;

        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let mut kept = String::with_capacity(text.len() + 128);
        for line in text.lines() {
            let replaced = parse_line(line).is_some_and(|entry| {
                entry.marker().is_none()
                    && entry.public_key().algorithm() == key.algorithm()
                    && names_exactly(entry.host_patterns(), &name)
            });
            if !replaced {
                kept.push_str(line);
                kept.push('\n');
            }
        }
        let mut entry_key = key.clone();
        entry_key.set_comment("");
        let openssh = entry_key.to_openssh().map_err(io::Error::other)?;
        kept.push_str(&format!("{name} {}\n", openssh.trim_end()));

        let temporary = path.with_file_name(format!(
            ".{}.{}.tmp",
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            std::process::id()
        ));
        let mut file = private_file(&temporary, true)?;
        file.write_all(kept.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        File::open(dir)?.sync_all()?;
        lock.unlock()
    }

    /// Every parsed line, of every file, whose host patterns match `name`.
    fn lines_for(&self, name: &str) -> Vec<Line> {
        let openssh = self.files.openssh.iter().map(|path| (path, false));
        let neno = std::iter::once((&self.files.neno, true));
        let mut lines = Vec::new();
        for (path, in_neno_file) in openssh.chain(neno) {
            // A missing or unreadable file lists nothing, as with OpenSSH.
            let Ok(text) = fs::read_to_string(path) else {
                continue;
            };
            for (index, text) in text.lines().enumerate() {
                let Some(entry) = parse_line(text) else {
                    continue;
                };
                if patterns_match(entry.host_patterns(), name) {
                    lines.push(Line {
                        path: path.clone(),
                        number: index + 1,
                        in_neno_file,
                        entry,
                    });
                }
            }
        }
        lines
    }
}

fn parse_line(line: &str) -> Option<Entry> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    Entry::from_str(line).ok()
}

/// Whether a line's host patterns match `name` (already in lower case).
fn patterns_match(patterns: &HostPatterns, name: &str) -> bool {
    match patterns {
        HostPatterns::Patterns(patterns) => {
            let mut matched = false;
            for pattern in patterns {
                let pattern = pattern.to_ascii_lowercase();
                match pattern.strip_prefix('!') {
                    Some(negated) if glob(negated.as_bytes(), name.as_bytes()) => return false,
                    Some(_) => {}
                    None => matched |= glob(pattern.as_bytes(), name.as_bytes()),
                }
            }
            matched
        }
        HostPatterns::HashedName { salt, hash } => hashed_name_matches(salt, hash, name),
    }
}

/// Whether a line names exactly `name` and nothing else (a line neno wrote).
fn names_exactly(patterns: &HostPatterns, name: &str) -> bool {
    match patterns {
        HostPatterns::Patterns(patterns) => {
            patterns.len() == 1 && patterns[0].eq_ignore_ascii_case(name)
        }
        HostPatterns::HashedName { salt, hash } => hashed_name_matches(salt, hash, name),
    }
}

/// `|1|salt|hash`: hash is HMAC-SHA1 of the name, keyed with the salt.
fn hashed_name_matches(salt: &[u8], hash: &[u8; 20], name: &str) -> bool {
    let Ok(mut mac) = <Hmac<Sha1> as KeyInit>::new_from_slice(salt) else {
        return false;
    };
    mac.update(name.as_bytes());
    mac.verify_slice(hash).is_ok()
}

/// OpenSSH's host pattern matching: `*` matches any run of characters, `?`
/// any one character, and the whole name must match.
fn glob(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(&c) if c == b'?' || c == text[t] => {
                p += 1;
                t += 1;
            }
            _ => match star {
                Some((star_p, star_t)) => {
                    p = star_p + 1;
                    t = star_t + 1;
                    star = Some((star_p, star_t + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == b'*')
}

fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".lock");
    path.with_file_name(name)
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

fn private_file(path: &Path, truncate: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(truncate);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}
