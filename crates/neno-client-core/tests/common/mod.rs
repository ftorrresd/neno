//! What the client core's tests share.

use std::path::{Path, PathBuf};
use std::process::Command;

use neno_client_core::install::ServerRelease;

/// A `neno-server` for this computer: `NENO_SERVER_BIN`, else the one
/// cargo built (`cargo test --workspace` builds it; on its own, `cargo
/// build -p neno-server` first).
pub fn server_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("NENO_SERVER_BIN").filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    // The test runs from somewhere under target/<profile>, where cargo
    // puts the binaries.
    let exe = std::env::current_exe().expect("the test's own path");
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join("neno-server"))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "no neno-server near {}: run `cargo build -p neno-server` (or set NENO_SERVER_BIN)",
                exe.display()
            )
        })
}

/// The `neno-server` at `path` as a Release, with the Release ID it
/// reports itself.
pub fn release_of(path: &Path) -> ServerRelease {
    let output = Command::new(path).arg("version").output().expect("run it");
    let identity = String::from_utf8(output.stdout).unwrap();
    let release_id = identity
        .lines()
        .find_map(|line| line.strip_prefix("release-id: "))
        .expect("a release-id line")
        .to_owned();
    ServerRelease::from_binary(release_id, std::fs::read(path).unwrap()).expect("a Release")
}
