//! Releases installed side by side on a Host (ADR 0009), as one of them
//! sees it: where it is installed, and deleting the older Releases that
//! nothing uses any more.
//!
//! Clients install each Release in `<root>/releases/<release ID>/neno-server`
//! (the layout is the Client's `install` module's; `root` is
//! `$XDG_DATA_HOME/neno`), and each Session runs on the Release that started
//! it. A Release is deleted once no Session uses it, so homes don't fill up
//! with old binaries. "Uses" is read broadly, because a Release deleted too
//! early strands its Sessions (no bridge of it can start, and a newer
//! Release can't read its saved screen without it):
//!
//! - any Session record names it, on any machine: machines that share the
//!   home directory share the Releases too, and each keeps its Sessions in
//!   its own directory under [`Layout::machines_dir`];
//! - any program of this user runs from its binary on this machine, such as
//!   a bridge that another Client just started, or a worker still starting.
//!   A worker whose Session directory is gone doesn't count: its Session
//!   has Ended and it is on its way out.
//!
//! Only Releases older than the one doing the deleting are considered:
//! newer ones belong to a newer neno, which would only install them again.
//! A Release is moved into `<root>/staging/` and deleted from there, so an
//! installer never sees half of one; leftovers there are deleted by the
//! next install.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::layout::{Layout, ensure_private_dir};
use crate::record::SessionId;
use crate::release::ReleaseIdentity;

/// The binary's name in a Release's directory.
const BINARY: &str = "neno-server";

/// Where this Release is installed.
#[derive(Clone, Debug)]
pub struct Install {
    /// The install directory, holding `releases/` and `staging/`.
    root: PathBuf,
    /// This Release's ID.
    own: &'static str,
}

impl Install {
    /// This Release's install, read from the path this process runs from.
    /// Fails unless that is `<root>/releases/<this Release's ID>/neno-server`.
    pub fn current() -> io::Result<Install> {
        let exe = fs::read_link("/proc/self/exe")?;
        let own = ReleaseIdentity::current().release_id;
        let releases = exe
            .parent()
            .filter(|_| exe.file_name() == Some(OsStr::new(BINARY)))
            .filter(|dir| dir.file_name() == Some(OsStr::new(own)))
            .and_then(Path::parent)
            .filter(|dir| dir.file_name() == Some(OsStr::new("releases")));
        match releases.and_then(Path::parent) {
            Some(root) => Ok(Install {
                root: root.to_owned(),
                own,
            }),
            None => Err(io::Error::other(format!(
                "this neno-server runs from {}, which is not an installed Release \
                 (<install directory>/releases/{own}/{BINARY})",
                exe.display()
            ))),
        }
    }

    fn releases_dir(&self) -> PathBuf {
        self.root.join("releases")
    }

    fn binary(&self, release: &str) -> PathBuf {
        self.releases_dir().join(release).join(BINARY)
    }

    /// Every installed Release older than this one.
    fn older(&self) -> io::Result<Vec<String>> {
        let mut older = Vec::new();
        for entry in fs::read_dir(self.releases_dir())? {
            let Ok(id) = entry?.file_name().into_string() else {
                continue;
            };
            if is_release_id(&id)
                && neno_proto::release::compare(&id, self.own) == std::cmp::Ordering::Less
            {
                older.push(id);
            }
        }
        older.sort_by(|a, b| neno_proto::release::compare(a, b));
        Ok(older)
    }
}

/// The binary of `release` in the install directory this Release runs
/// from, or, when it doesn't run from an install (a development build),
/// in the one the environment names (`$XDG_DATA_HOME/neno`, as Clients
/// install there). `None` unless it is there and executable: a newer
/// Release runs it to export a Session that `release` saved (ADR 0009).
pub fn installed_binary(release: &str) -> Option<PathBuf> {
    if !is_release_id(release) {
        return None;
    }
    let binary = install_root()?.join("releases").join(release).join(BINARY);
    rustix::fs::access(&binary, rustix::fs::Access::EXEC_OK)
        .is_ok()
        .then_some(binary)
}

/// The install directory: the one this Release runs from, else the one
/// the environment names (a development build).
pub fn install_root() -> Option<PathBuf> {
    match Install::current() {
        Ok(install) => Some(install.root),
        Err(_) => install_root_from_env(),
    }
}

/// The Releases installed in `root`, sorted oldest first; none if it can't
/// be read.
pub fn installed_in(root: &Path) -> Vec<String> {
    let mut ids: Vec<String> = read_dir_or_empty(&root.join("releases"))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|dir| {
            let id = dir.file_name()?.to_str()?.to_owned();
            (is_release_id(&id) && dir.join(BINARY).is_file()).then_some(id)
        })
        .collect();
    ids.sort_by(|a, b| neno_proto::release::compare(a, b));
    ids
}

/// `${XDG_DATA_HOME:-$HOME/.local/share}/neno`, where Clients install
/// Releases (an XDG_DATA_HOME that isn't absolute doesn't count).
fn install_root_from_env() -> Option<PathBuf> {
    let absolute = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let data_home =
        absolute("XDG_DATA_HOME").or_else(|| Some(absolute("HOME")?.join(".local/share")))?;
    Some(data_home.join("neno"))
}

/// Deletes every installed Release older than this one that no Session
/// uses and no program runs from (see the module docs), and returns their
/// IDs, oldest first.
pub fn remove_unused(layout: &Layout) -> io::Result<Vec<String>> {
    let install = Install::current()?;
    let mut candidates = install.older()?;
    if candidates.is_empty() {
        return Ok(candidates);
    }
    let used = used_by_sessions(layout)?;
    let running = running_programs(layout);
    candidates.retain(|id| !used.contains(id) && !running.contains(&install.binary(id)));
    let mut removed = Vec::new();
    for id in candidates {
        match remove(&install, &id) {
            Ok(()) => removed.push(id),
            Err(error) => eprintln!("neno-server: cannot delete Release {id}: {error}"),
        }
    }
    Ok(removed)
}

/// The Releases named by Session records, on every machine.
fn used_by_sessions(layout: &Layout) -> io::Result<BTreeSet<String>> {
    /// The one field read from a record of any Release.
    #[derive(Deserialize)]
    struct RecordRelease {
        release_id: String,
    }
    let mut used = BTreeSet::new();
    for machine in read_dir_or_empty(&layout.machines_dir())? {
        for session in read_dir_or_empty(&machine.join("sessions"))? {
            let path = session.join(crate::record::RECORD_FILE);
            let record = match crate::saved::read_capped(&path, crate::record::MAX_RECORD_LEN) {
                Ok(record) => record,
                // Ended meanwhile, or still being created (its worker runs,
                // which `running_programs` sees).
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                // Such a Session can't be listed or attached either.
                Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                    eprintln!("neno-server: ignoring the damaged record: {error}");
                    continue;
                }
                Err(error) => return Err(error),
            };
            match serde_json::from_slice::<RecordRelease>(&record) {
                Ok(record) => {
                    used.insert(record.release_id);
                }
                // Such a Session can't be listed or attached either.
                Err(error) => eprintln!(
                    "neno-server: ignoring the damaged record {}: {error}",
                    path.display()
                ),
            }
        }
    }
    Ok(used)
}

/// The paths of the directory's entries; none if it doesn't exist.
fn read_dir_or_empty(dir: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read_dir(dir) {
        Ok(entries) => entries.map(|entry| Ok(entry?.path())).collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// The executables of the programs this user runs on this machine
/// (others' are unreadable, and can't run from this user's private
/// install directory), except workers of Sessions that have Ended.
fn running_programs(layout: &Layout) -> BTreeSet<PathBuf> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return BTreeSet::new();
    };
    entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            entry.file_name().to_str()?.parse::<u32>().ok()?;
            let exe = fs::read_link(entry.path().join("exe")).ok()?;
            if is_ending_worker(layout, &entry.path()) {
                return None;
            }
            // A binary deleted while it runs reads as "<path> (deleted)".
            let exe = exe.to_str().map_or(exe.clone(), |path| {
                PathBuf::from(path.strip_suffix(" (deleted)").unwrap_or(path))
            });
            Some(exe)
        })
        .collect()
}

/// Whether the process at `/proc/<pid>` is `neno-server worker --session
/// ID` and that Session's directory is gone: its Session has Ended (the
/// directory goes first) and the worker is exiting. A starting worker's
/// directory is made before it starts.
fn is_ending_worker(layout: &Layout, proc_dir: &Path) -> bool {
    let Ok(cmdline) = fs::read(proc_dir.join("cmdline")) else {
        return false;
    };
    let args: Vec<&[u8]> = cmdline.split(|&b| b == 0).collect();
    let session = match args.as_slice() {
        [_, b"worker", b"--session", session, ..] => *session,
        _ => return false,
    };
    std::str::from_utf8(session)
        .ok()
        .and_then(|session| SessionId::parse(session).ok())
        .is_some_and(|session| !layout.session_dir(&session).exists())
}

/// Moves a Release into the staging directory, then deletes it.
fn remove(install: &Install, id: &str) -> io::Result<()> {
    let staging = install.root.join("staging");
    ensure_private_dir(&staging)?;
    let aside = staging.join(format!("removed.{id}.{}", std::process::id()));
    fs::rename(install.releases_dir().join(id), &aside)?;
    match fs::remove_dir_all(&aside) {
        // An installer cleaning the staging directory got there first.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Whether `id` can name a Release: 1-64 characters from `[A-Za-z0-9._+-]`,
/// not starting with `.` (the rule `build.rs` applies).
fn is_release_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}
