//! Files on the Host's side of a Transfer: where a path points, partial
//! files, and putting a finished file in place without overwriting
//! anything by accident.
//!
//! An upload is written to a partial file next to its destination,
//! `.neno-transfer-<transfer id>.part` (0600), so the final rename stays on
//! one file system and is atomic. An interrupted upload leaves its partial
//! file; the next attempt with the same Transfer ID finds it and goes on
//! from its end. Every operation goes through the destination directory's
//! descriptor, so the partial and the final name are always in the same
//! directory even if a path component is swapped meanwhile.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, FileType, Mode, OFlags, RenameFlags};
use rustix::io::Errno;
use sha2::{Digest, Sha256};

/// Partial files older than this, left by Transfers that never finished,
/// are deleted when another upload goes to the same directory.
pub const STALE_PARTIAL_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// The prefix and suffix of partial files' names.
const PARTIAL_PREFIX: &str = ".neno-transfer-";
const PARTIAL_SUFFIX: &str = ".part";

/// How many other names [`IfExists::KeepBoth`] tries.
const MAX_KEEP_BOTH: u32 = 9999;

/// What to do when the destination exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfExists {
    Refuse,
    Replace,
    KeepBoth,
}

/// Why a file couldn't be put in place.
#[derive(Debug)]
pub enum PlaceError {
    /// Something exists under that name (and may not be replaced).
    Exists(PathBuf),
    /// That name is a directory, which no file replaces.
    IsDirectory(PathBuf),
    Io(io::Error),
}

/// A request's path on the Host: `~` and `~/…` are the home directory,
/// relative paths are relative to it, and empty is the home directory.
pub fn expand(path: &[u8], home: &Path) -> PathBuf {
    let path = Path::new(OsStr::from_bytes(path));
    if path.as_os_str().is_empty() || path == Path::new("~") {
        return home.to_owned();
    }
    if let Ok(rest) = path.strip_prefix("~") {
        return home.join(rest);
    }
    home.join(path)
}

/// Checks that `name` is one ordinary path component.
pub fn check_name(name: &[u8]) -> Result<&OsStr, String> {
    if name.is_empty() {
        return Err("the file has no name".to_owned());
    }
    if name.len() > 255 {
        return Err("the file name is longer than 255 bytes".to_owned());
    }
    if name == b"." || name == b".." || name.contains(&b'/') || name.contains(&0) {
        return Err(format!(
            "{:?} is not a file name",
            String::from_utf8_lossy(name)
        ));
    }
    Ok(OsStr::from_bytes(name))
}

/// Checks a Transfer ID: 8 to 64 ASCII letters, digits and `-`.
pub fn check_transfer_id(id: &str) -> Result<(), String> {
    let ok =
        (8..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(format!("{id:?} is not a valid Transfer ID"))
    }
}

/// The partial file of Transfer `id`.
pub fn partial_name(id: &str) -> String {
    format!("{PARTIAL_PREFIX}{id}{PARTIAL_SUFFIX}")
}

/// Opens `dir` to work in it.
pub fn open_dir(dir: &Path) -> io::Result<OwnedFd> {
    rustix::fs::open(
        dir,
        OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)
}

/// What `name` in `dir` is, without following a symlink: `None` if
/// nothing has that name.
pub fn kind_at(dir: &OwnedFd, name: &OsStr) -> io::Result<Option<FileType>> {
    match rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(FileType::from_raw_mode(stat.st_mode))),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The size of the regular file `name` in `dir`; `None` if there is none.
pub fn size_at(dir: &OwnedFd, name: &str) -> io::Result<Option<u64>> {
    match rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => {
            Ok(Some(stat.st_size as u64))
        }
        Ok(_) => Ok(None),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Opens (creating it if needed) the partial file `name` in `dir`, private
/// to this user. It must be a regular file of this user's: a symlink or
/// anything else there is refused.
pub fn open_partial(dir: &OwnedFd, name: &str) -> io::Result<File> {
    let fd = rustix::fs::openat(
        dir,
        name,
        OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?;
    let stat = rustix::fs::fstat(&fd)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || stat.st_uid != rustix::process::getuid().as_raw()
    {
        return Err(io::Error::other(format!(
            "{name} is not a file of this user's"
        )));
    }
    if stat.st_mode & 0o777 != 0o600 {
        rustix::fs::fchmod(&fd, Mode::from_raw_mode(0o600))?;
    }
    Ok(File::from(fd))
}

/// Deletes `name` in `dir`, if it is there.
pub fn remove_at(dir: &OwnedFd, name: &str) {
    let _ = rustix::fs::unlinkat(dir, name, AtFlags::empty());
}

/// Deletes partial files in `dir` that no Transfer has touched for
/// [`STALE_PARTIAL_AGE`], except `keep`.
pub fn remove_stale_partials(dir: &Path, dir_fd: &OwnedFd, keep: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(PARTIAL_PREFIX) || !name.ends_with(PARTIAL_SUFFIX) || name == keep {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let old = meta
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > STALE_PARTIAL_AGE);
        if meta.is_file() && old {
            remove_at(dir_fd, name);
        }
    }
}

/// Feeds the first `len` bytes of `file` to `hasher`.
pub fn hash_prefix(file: &File, len: u64, hasher: &mut Sha256) -> io::Result<()> {
    let mut reader = file.try_clone()?;
    std::io::Seek::seek(&mut reader, std::io::SeekFrom::Start(0))?;
    let mut remaining = len;
    let mut buf = vec![0u8; 256 * 1024];
    while remaining > 0 {
        let want = buf.len().min(remaining as usize);
        let n = reader.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        hasher.update(&buf[..n]);
        remaining -= n as u64;
    }
    Ok(())
}

/// Bytes free for this user on the file system `fd` is on.
pub fn free_space(fd: impl std::os::fd::AsFd) -> io::Result<u64> {
    let stat = rustix::fs::fstatvfs(fd)?;
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}

/// Renames the finished partial file `partial` in `dir` to `name`, as
/// `if_exists` allows, and makes the rename durable. Returns the name the
/// file got (another one only with [`IfExists::KeepBoth`]).
pub fn place(
    dir: &OwnedFd,
    dir_path: &Path,
    partial: &str,
    name: &OsStr,
    if_exists: IfExists,
) -> Result<OsString, PlaceError> {
    let placed = match if_exists {
        IfExists::Replace => {
            if kind_at(dir, name).map_err(PlaceError::Io)? == Some(FileType::Directory) {
                return Err(PlaceError::IsDirectory(dir_path.join(name)));
            }
            rustix::fs::renameat(dir, partial, dir, name).map_err(|e| PlaceError::Io(e.into()))?;
            name.to_owned()
        }
        IfExists::Refuse => {
            place_new(dir, partial, name).map_err(|error| exists_or(error, dir_path, name))?;
            name.to_owned()
        }
        IfExists::KeepBoth => {
            let mut placed = None;
            for candidate in std::iter::once(name.to_owned()).chain(other_names(name)) {
                match place_new(dir, partial, &candidate) {
                    Ok(()) => {
                        placed = Some(candidate);
                        break;
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(PlaceError::Io(error)),
                }
            }
            placed.ok_or_else(|| PlaceError::Exists(dir_path.join(name)))?
        }
    };
    // The rename is only durable once the directory is.
    rustix::fs::fsync(dir).map_err(|e| PlaceError::Io(e.into()))?;
    Ok(placed)
}

fn exists_or(error: io::Error, dir_path: &Path, name: &OsStr) -> PlaceError {
    if error.kind() == io::ErrorKind::AlreadyExists {
        PlaceError::Exists(dir_path.join(name))
    } else {
        PlaceError::Io(error)
    }
}

/// Renames `partial` to `name` unless `name` exists (`AlreadyExists`).
/// `renameat2(RENAME_NOREPLACE)` where the kernel and file system have it,
/// else a hard link and an unlink, both atomic; only on a file system with
/// neither is there a check before a plain rename.
pub fn place_new(dir: &OwnedFd, partial: &str, name: &OsStr) -> io::Result<()> {
    match rustix::fs::renameat_with(dir, partial, dir, name, RenameFlags::NOREPLACE) {
        Ok(()) => return Ok(()),
        Err(Errno::EXIST) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => {}
        Err(error) => return Err(error.into()),
    }
    match rustix::fs::linkat(dir, partial, dir, name, AtFlags::empty()) {
        Ok(()) => {
            remove_at(dir, partial);
            return Ok(());
        }
        Err(Errno::EXIST) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(Errno::PERM | Errno::NOTSUP | Errno::NOSYS | Errno::MLINK) => {}
        Err(error) => return Err(error.into()),
    }
    if kind_at(dir, name)?.is_some() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    rustix::fs::renameat(dir, partial, dir, name).map_err(io::Error::from)
}

/// `name-1.ext`, `name-2.ext`, … for [`IfExists::KeepBoth`]. A leading dot
/// doesn't start an extension (`.profile-1`).
pub fn other_names(name: &OsStr) -> impl Iterator<Item = OsString> + '_ {
    let bytes = name.as_bytes();
    let split = bytes
        .iter()
        .rposition(|&b| b == b'.')
        .filter(|&dot| dot > 0)
        .unwrap_or(bytes.len());
    let (stem, ext) = bytes.split_at(split);
    (1..=MAX_KEEP_BOTH).filter_map(move |n| {
        let mut candidate = stem.to_vec();
        candidate.extend_from_slice(format!("-{n}").as_bytes());
        candidate.extend_from_slice(ext);
        // Stay within NAME_MAX.
        (candidate.len() <= 255).then(|| OsString::from_vec(candidate))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(name: &str) -> Vec<String> {
        other_names(OsStr::new(name))
            .take(2)
            .map(|n| n.into_string().unwrap())
            .collect()
    }

    #[test]
    fn other_names_keep_the_extension() {
        assert_eq!(names("shot.png"), ["shot-1.png", "shot-2.png"]);
        assert_eq!(
            names("archive.tar.gz"),
            ["archive.tar-1.gz", "archive.tar-2.gz"]
        );
        assert_eq!(names("README"), ["README-1", "README-2"]);
        assert_eq!(names(".profile"), [".profile-1", ".profile-2"]);
    }

    #[test]
    fn paths_are_relative_to_home() {
        let home = Path::new("/home/me");
        assert_eq!(expand(b"", home), home);
        assert_eq!(expand(b"~", home), home);
        assert_eq!(expand(b"~/a/b", home), Path::new("/home/me/a/b"));
        assert_eq!(expand(b"a/b", home), Path::new("/home/me/a/b"));
        assert_eq!(expand(b"/tmp/x", home), Path::new("/tmp/x"));
        assert_eq!(expand(b"~other/x", home), Path::new("/home/me/~other/x"));
    }

    #[test]
    fn names_are_one_component() {
        assert!(check_name(b"a.txt").is_ok());
        for bad in [&b""[..], b".", b"..", b"a/b", b"a\0b"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_transfer_id("0123abcd-ef").is_ok());
        assert!(check_transfer_id("short").is_err());
        assert!(check_transfer_id("../../etc/passwd").is_err());
    }
}
