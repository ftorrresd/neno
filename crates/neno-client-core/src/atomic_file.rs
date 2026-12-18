//! Replacing a file atomically: readers see the old contents or the new,
//! never a mix, and a crash leaves one of the two. And reading such a file
//! back with a cap on its size, since anything may have written it.

use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Replaces `path` with `contents`, with permissions `mode`: writes a
/// temporary file next to it, syncs it, renames it over `path` and syncs
/// the folder. Creates the folder (mode 0700) if it is missing.
pub(crate) fn write(path: &Path, contents: &[u8], mode: u32) -> io::Result<()> {
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let (temporary, mut file) = create_temporary(path, mode)?;
    let result = (|| {
        // The umask may have taken bits away.
        file.set_permissions(Permissions::from_mode(mode))?;
        file.write_all(contents)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    File::open(dir)?.sync_all()
}

/// A new, uniquely named `.<name>.<pid>.<n>.tmp` next to `path`.
fn create_temporary(path: &Path, mode: u32) -> io::Result<(PathBuf, File)> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "no file name"))?
        .to_string_lossy();
    loop {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let temporary = path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temporary)
        {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

/// The largest config file neno reads (it is text the user writes).
pub(crate) const MAX_CONFIG_LEN: u64 = 4 * 1024 * 1024;

/// The largest state file of neno's own (the Workspace, the Update
/// answers) it reads: what it writes is far smaller.
pub(crate) const MAX_STATE_LEN: u64 = 16 * 1024 * 1024;

/// Reads a whole file of at most `limit` bytes; a longer one is
/// [`ErrorKind::InvalidData`], and no more than `limit` bytes of it are
/// read.
pub(crate) fn read_capped(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("the file is larger than {} KiB", limit / 1024),
        ));
    }
    Ok(bytes)
}

/// [`read_capped`] for UTF-8 text.
pub(crate) fn read_text_capped(path: &Path, limit: u64) -> io::Result<String> {
    String::from_utf8(read_capped(path, limit)?)
        .map_err(|_| io::Error::new(ErrorKind::InvalidData, "the file is not UTF-8 text"))
}
