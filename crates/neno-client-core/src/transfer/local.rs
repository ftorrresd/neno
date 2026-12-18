//! Files on the Client's side of a download: the private partial file
//! next to the destination, and putting the finished file in place without
//! overwriting anything by accident (the same rules as on the Host).

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, CWD, OFlags, RenameFlags};
use rustix::io::Errno;
use sha2::{Digest, Sha256};

use super::IfExists;

/// How many other names [`IfExists::KeepBoth`] tries.
const MAX_KEEP_BOTH: u32 = 9999;

/// The partial file of the Transfer with wire ID `id` in `dir`.
pub(super) fn partial_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!(".neno-transfer-{id}.part"))
}

/// Opens (creating it if needed) a partial file, private to this user and
/// never through a symlink.
pub(super) fn open_partial(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(OFlags::NOFOLLOW.bits() as i32)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other(format!(
            "{} is not a file",
            path.display()
        )));
    }
    if meta.permissions().mode() & 0o777 != 0o600 {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Feeds the first `len` bytes of `path` to a new hasher.
pub(super) fn hash_prefix(path: &Path, len: u64) -> io::Result<Sha256> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut remaining = len;
    let mut buf = vec![0u8; 256 * 1024];
    while remaining > 0 {
        let want = buf.len().min(remaining as usize);
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        hasher.update(&buf[..n]);
        remaining -= n as u64;
    }
    Ok(hasher)
}

/// Why a file couldn't be put in place.
#[derive(Debug)]
pub(super) enum PlaceError {
    /// Something exists under that name (and may not be replaced).
    Exists(PathBuf),
    /// That name is a directory, which no file replaces.
    IsDirectory(PathBuf),
    Io(io::Error),
}

/// Renames `partial` to `dir/name` as `if_exists` allows and syncs the
/// directory. Returns the path the file got.
pub(super) fn place(
    partial: &Path,
    dir: &Path,
    name: &OsStr,
    if_exists: IfExists,
) -> Result<PathBuf, PlaceError> {
    let target = dir.join(name);
    let placed = match if_exists {
        IfExists::Replace => {
            if std::fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_dir()) {
                return Err(PlaceError::IsDirectory(target));
            }
            std::fs::rename(partial, &target).map_err(PlaceError::Io)?;
            target
        }
        IfExists::Refuse => match place_new(partial, &target) {
            Ok(()) => target,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Err(PlaceError::Exists(target));
            }
            Err(error) => return Err(PlaceError::Io(error)),
        },
        IfExists::KeepBoth => {
            let mut placed = None;
            for candidate in std::iter::once(name.to_owned()).chain(other_names(name)) {
                let path = dir.join(&candidate);
                match place_new(partial, &path) {
                    Ok(()) => {
                        placed = Some(path);
                        break;
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(PlaceError::Io(error)),
                }
            }
            placed.ok_or(PlaceError::Exists(target))?
        }
    };
    File::open(dir)
        .and_then(|dir| dir.sync_all())
        .map_err(PlaceError::Io)?;
    Ok(placed)
}

/// Renames `from` to `to` unless `to` exists (`AlreadyExists`):
/// `renameat2(RENAME_NOREPLACE)`, else a hard link and an unlink, else (on
/// a file system with neither) a check and a plain rename.
fn place_new(from: &Path, to: &Path) -> io::Result<()> {
    match rustix::fs::renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => return Ok(()),
        Err(Errno::EXIST) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => {}
        Err(error) => return Err(error.into()),
    }
    match rustix::fs::linkat(CWD, from, CWD, to, AtFlags::empty()) {
        Ok(()) => {
            let _ = std::fs::remove_file(from);
            return Ok(());
        }
        Err(Errno::EXIST) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(Errno::PERM | Errno::NOTSUP | Errno::NOSYS | Errno::MLINK) => {}
        Err(error) => return Err(error.into()),
    }
    if std::fs::symlink_metadata(to).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(from, to)
}

/// `name-1.ext`, `name-2.ext`, … A leading dot doesn't start an extension.
fn other_names(name: &OsStr) -> impl Iterator<Item = OsString> + '_ {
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
        (candidate.len() <= 255).then(|| OsString::from_vec(candidate))
    })
}
