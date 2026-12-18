//! Where neno-server keeps its files on a Host (ADR 0005).
//!
//! - Session state: `$XDG_STATE_HOME/neno/machines/<machine>/sessions/<session>/`
//!   (`XDG_STATE_HOME` defaults to `~/.local/state`).
//! - Cache: `$XDG_CACHE_HOME/neno/machines/<machine>/` (`XDG_CACHE_HOME`
//!   defaults to `~/.cache`), with each Session's Drops in
//!   `drops/<session>/`.
//! - Worker sockets: `$XDG_RUNTIME_DIR/neno/<session>.sock`, or
//!   `/tmp/neno-<uid>/<session>.sock` when `XDG_RUNTIME_DIR` is unset or
//!   unusable, or the path would not fit in a socket address.
//!
//! `<machine>` is `/etc/machine-id` (then `/var/lib/dbus/machine-id`), or
//! `host-<hostname>` when neither holds an ID, so machines that share a home
//! directory never see each other's Sessions. Tests simulate machines that
//! share a home with [`MACHINE_ID_OVERRIDE`]. Every directory neno creates
//! is 0700 and every file 0600.

use std::env;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::record::SessionId;

/// The longest socket path: `sun_path` is 108 bytes including the NUL.
pub(crate) const MAX_SOCKET_PATH: usize = 107;

/// The directories this user's neno-server uses on this machine.
#[derive(Clone, Debug)]
pub struct Layout {
    state_home: PathBuf,
    cache_home: PathBuf,
    runtime_dir: Option<PathBuf>,
    machine: String,
    uid: u32,
}

impl Layout {
    /// Reads `HOME`, the XDG variables and the machine ID.
    pub fn from_env() -> io::Result<Layout> {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .ok_or_else(|| io::Error::other("HOME is not set to an absolute path"))?;
        Ok(Layout {
            state_home: xdg_dir("XDG_STATE_HOME").unwrap_or_else(|| home.join(".local/state")),
            cache_home: xdg_dir("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache")),
            runtime_dir: xdg_dir("XDG_RUNTIME_DIR"),
            machine: machine_key(),
            uid: rustix::process::getuid().as_raw(),
        })
    }

    /// This machine's state directory.
    pub fn machine_state_dir(&self) -> PathBuf {
        self.machines_dir().join(&self.machine)
    }

    /// The directory holding every machine's state directory: machines that
    /// share a home directory each have their own in it.
    pub fn machines_dir(&self) -> PathBuf {
        self.state_home.join("neno/machines")
    }

    /// This machine's cache directory.
    pub fn machine_cache_dir(&self) -> PathBuf {
        self.cache_home.join("neno/machines").join(&self.machine)
    }

    /// The directory holding one directory per Session.
    pub fn sessions_dir(&self) -> PathBuf {
        self.machine_state_dir().join("sessions")
    }

    /// One Session's state directory.
    pub fn session_dir(&self, session: &SessionId) -> PathBuf {
        self.sessions_dir().join(session.as_str())
    }

    /// One Session's Drops folder: files the Client copied to the Host for
    /// it (counted in the total storage quota, like everything under the
    /// cache directory).
    pub fn drops_dir(&self, session: &SessionId) -> PathBuf {
        self.machine_cache_dir()
            .join("drops")
            .join(session.as_str())
    }

    /// Where a worker may put its socket, best first.
    pub fn socket_paths(&self, session: &SessionId) -> Vec<PathBuf> {
        let name = format!("{}.sock", session.as_str());
        let mut dirs = Vec::new();
        if let Some(runtime_dir) = &self.runtime_dir {
            dirs.push(runtime_dir.join("neno"));
        }
        dirs.push(PathBuf::from(format!("/tmp/neno-{}", self.uid)));
        dirs.into_iter()
            .map(|dir| dir.join(&name))
            .filter(|path| path.as_os_str().len() <= MAX_SOCKET_PATH)
            .collect()
    }
}

/// An XDG base directory variable, if it holds an absolute path (the XDG
/// spec says to ignore relative ones).
pub(crate) fn xdg_dir(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
}

/// Test-only: an environment variable whose value neno-server reads as
/// this machine's ID instead of `/etc/machine-id`, so that tests can
/// simulate machines sharing a home directory. Workers inherit it from
/// whoever creates them; Sessions' shells never see it.
pub const MACHINE_ID_OVERRIDE: &str = "NENO_TEST_MACHINE_ID";

/// `/etc/machine-id`, then `/var/lib/dbus/machine-id`, then the hostname
/// (or [`MACHINE_ID_OVERRIDE`]).
fn machine_key() -> String {
    if let Some(id) = env::var_os(MACHINE_ID_OVERRIDE).filter(|id| !id.is_empty()) {
        return file_name_safe(id.as_bytes());
    }
    let uname = rustix::system::uname();
    machine_key_from(
        &[
            Path::new("/etc/machine-id"),
            Path::new("/var/lib/dbus/machine-id"),
        ],
        uname.nodename().to_bytes(),
    )
}

/// The first of `id_files` that holds a machine ID, else
/// `host-<hostname>`.
fn machine_key_from(id_files: &[&Path], hostname: &[u8]) -> String {
    for path in id_files {
        if let Ok(id) = fs::read_to_string(path) {
            let id = id.trim();
            if !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return id.to_ascii_lowercase();
            }
        }
    }
    format!("host-{}", file_name_safe(hostname))
}

/// `name` with every byte but `[A-Za-z0-9._-]` replaced by `_`, and no
/// leading dots, so it can name a directory.
fn file_name_safe(name: &[u8]) -> String {
    let name: String = name
        .iter()
        .map(|&b| {
            if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' {
                b as char
            } else {
                '_'
            }
        })
        .collect();
    name.trim_start_matches('.').to_owned()
}

/// Creates `dir` and any missing parents with mode 0700, then checks that it
/// is a real directory owned by this user and private to it.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    match DirBuilder::new().recursive(true).mode(0o700).create(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(io::Error::new(
                error.kind(),
                format!("{}: {error}", dir.display()),
            ));
        }
    }
    let meta = fs::symlink_metadata(dir)?;
    if !meta.file_type().is_dir() {
        return Err(io::Error::other(format!(
            "{} is not a directory",
            dir.display()
        )));
    }
    if meta.uid() != rustix::process::getuid().as_raw() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} belongs to another user", dir.display()),
        ));
    }
    if meta.mode() & 0o777 != 0o700 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_machine_id_the_hostname_names_the_machine() {
        let dir = std::env::temp_dir().join(format!("neno-layout-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing");
        // The container Hosts' /etc/machine-id is empty.
        let empty = dir.join("empty");
        fs::write(&empty, "\n").unwrap();
        let garbage = dir.join("garbage");
        fs::write(&garbage, "not an ID\n").unwrap();
        let id = dir.join("id");
        fs::write(&id, "0123456789ABCDEF0123456789abcdef\n").unwrap();

        let key = |files: &[&Path], hostname: &[u8]| machine_key_from(files, hostname);
        assert_eq!(key(&[&missing, &empty], b"build-01"), "host-build-01");
        assert_eq!(key(&[&garbage], b"..odd host/name"), "host-odd_host_name");
        assert_eq!(
            key(&[&empty, &id], b"build-01"),
            "0123456789abcdef0123456789abcdef",
            "the second file when the first holds none"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
