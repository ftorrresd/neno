//! How much storage neno's saved state takes on this machine.
//!
//! Each worker keeps its own Session within its quota. Nothing watches the
//! total while no Client is connected, because there is no daemon
//! (ADR 0001): the bridge adds it up when a Client connects and before it
//! starts a Session.

use std::fs;
use std::io;
use std::path::Path;

use crate::layout::Layout;

/// The total storage quota unless the Client sets another: 2 GiB.
pub const DEFAULT_TOTAL_QUOTA: u64 = 2 * 1024 * 1024 * 1024;

/// Bytes in this machine's state and cache directories: every Session's
/// saved state, and Drops.
pub fn used(layout: &Layout) -> u64 {
    size_of(&layout.machine_state_dir()) + size_of(&layout.machine_cache_dir())
}

/// The bytes of every regular file under `dir`, not following symlinks.
/// Files that vanish while it counts, or can't be read, count as nothing.
fn size_of(dir: &Path) -> u64 {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return 0,
        Err(_) => return 0,
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => size_of(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |meta| meta.len()),
            _ => 0,
        })
        .sum()
}
