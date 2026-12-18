//! Drops on the Host: files the Client copied for a Session to refer to by
//! path, kept in the Session's private Drops folder under the machine's
//! cache directory ([`Layout::drops_dir`]).
//!
//! - A Session's Drops are deleted when it Ends: by its worker
//!   (`worker::end`), or by `session terminate` for an Interrupted Session
//!   (`sessions::terminate`).
//! - Nothing does housekeeping while no Client is connected (ADR 0001), so
//!   each bridge cleans up when a Client connects ([`clean_up`]): Drops older
//!   than [`MAX_AGE`], and the Drops folders of Sessions that no longer
//!   exist.
//! - A Drop may go into a folder inside the Drops folder ([`folder`]), so a
//!   folder Dropped whole keeps its layout.

use std::ffi::OsStr;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::layout::{Layout, ensure_private_dir};
use crate::record::SessionId;
use crate::transfer::files;

/// Drops older than this are deleted when a Client connects: seven days.
pub const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// Deletes a Session's Drops (it Ended).
pub fn delete(layout: &Layout, session: &SessionId) -> io::Result<()> {
    match fs::remove_dir_all(layout.drops_dir(session)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Cleans up when a Client connects: deletes Drops last changed more than
/// [`MAX_AGE`] before `now` (a folder Dropped whole goes when everything in
/// it is that old), and the Drops folders of Sessions that are gone.
pub fn clean_up(layout: &Layout, now: SystemTime) {
    let root = layout.machine_cache_dir().join("drops");
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let session = entry
            .file_name()
            .to_str()
            .and_then(|name| SessionId::parse(name).ok());
        let gone = match &session {
            Some(session) => !layout.session_dir(session).exists(),
            None => true,
        };
        if gone {
            let _ = remove(&path);
            continue;
        }
        let Ok(drops) = fs::read_dir(&path) else {
            continue;
        };
        for drop in drops.flatten() {
            let path = drop.path();
            if newest_change(&path).is_some_and(|changed| older_than(changed, now)) {
                let _ = remove(&path);
            }
        }
    }
}

/// The folder `relative` inside a Session's Drops folder, created private
/// (each part 0700, never through a symlink). `relative` is one or more
/// ordinary names joined by `/`. With `new` (the partial file's name of
/// the Transfer asking), its first part is a folder made for it: the next
/// free name if that one is taken (`name-1`, …), unless the partial file
/// is already in one of them (a retry).
pub fn folder(
    layout: &Layout,
    session: &SessionId,
    relative: &[u8],
    new: Option<&str>,
) -> Result<PathBuf, String> {
    // `a//b` and a trailing `/` are fine; `.` and `..` are not, and nothing
    // is created unless every part is fine.
    let parts = relative
        .split(|&b| b == b'/')
        .filter(|part| !part.is_empty())
        .map(files::check_name)
        .collect::<Result<Vec<_>, _>>()?;
    let mut dir = layout.drops_dir(session);
    ensure_private_dir(&dir).map_err(|error| error.to_string())?;
    let mut rest = &parts[..];
    if let (Some(partial), Some((top, others))) = (new, parts.split_first()) {
        dir = new_folder(&dir, top, others, partial)?;
        rest = others;
    }
    for name in rest {
        dir.push(name);
        ensure_private_dir(&dir).map_err(|error| error.to_string())?;
    }
    Ok(dir)
}

/// Makes the folder `top` in `drops` (or the first free name after it),
/// or finds the one a retry's `partial` file is in (under `others`).
fn new_folder(
    drops: &Path,
    top: &OsStr,
    others: &[&OsStr],
    partial: &str,
) -> Result<PathBuf, String> {
    let candidates = std::iter::once(top.to_owned()).chain(files::other_names(top));
    for name in candidates {
        let dir = drops.join(&name);
        let mut inner = dir.clone();
        inner.extend(others);
        if fs::symlink_metadata(inner.join(partial)).is_ok_and(|meta| meta.is_file()) {
            ensure_private_dir(&dir).map_err(|error| error.to_string())?;
            return Ok(dir);
        }
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("{}: {error}", dir.display())),
        }
    }
    Err(format!("no free name for {}", top.to_string_lossy()))
}

/// Whether `relative` names no folder at all (the Drops folder itself).
pub fn is_top(relative: &[u8]) -> bool {
    relative.split(|&b| b == b'/').all(<[u8]>::is_empty)
}

fn older_than(changed: SystemTime, now: SystemTime) -> bool {
    now.duration_since(changed).is_ok_and(|age| age > MAX_AGE)
}

/// When `path` or anything in it last changed.
fn newest_change(path: &Path) -> Option<SystemTime> {
    let meta = fs::symlink_metadata(path).ok()?;
    let mut newest = meta.modified().ok()?;
    if meta.is_dir()
        && let Ok(entries) = fs::read_dir(path)
    {
        for entry in entries.flatten() {
            if let Some(changed) = newest_change(&entry.path()) {
                newest = newest.max(changed);
            }
        }
    }
    Some(newest)
}

fn remove(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_folder_is_the_drops_folder() {
        assert!(is_top(b""));
        assert!(is_top(b"/"));
        assert!(!is_top(b"a"));
    }
}
