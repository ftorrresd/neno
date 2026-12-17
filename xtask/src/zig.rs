//! The pinned Zig, found like `tools/zig-cc-x86_64-linux-musl` and
//! `crates/neno-vt/build.rs` find it.

use std::path::PathBuf;
use std::process::Command;

/// `NENO_ZIG`, else `zig` on `PATH`, else `~/.local/bin/zig`, checked
/// against `.zig-version`.
pub fn find() -> Result<PathBuf, String> {
    let candidates = std::env::var_os("NENO_ZIG")
        .map(PathBuf::from)
        .into_iter()
        .chain(std::iter::once(PathBuf::from("zig")))
        .chain(std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/bin/zig")));
    let wanted = pinned_version()?;
    for zig in candidates {
        let Ok(output) = Command::new(&zig).arg("version").output() else {
            continue;
        };
        let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if version == wanted {
            return Ok(zig);
        }
        return Err(format!(
            "{} is Zig {version}, but .zig-version pins {wanted}",
            zig.display()
        ));
    }
    Err(format!(
        "Zig {wanted} not found: install it, or set NENO_ZIG to it"
    ))
}

/// The Zig version `.zig-version` pins.
pub fn pinned_version() -> Result<String, String> {
    let path = crate::workspace_root().join(".zig-version");
    std::fs::read_to_string(&path)
        .map(|text| text.trim().to_owned())
        .map_err(|e| format!("{}: {e}", path.display()))
}
