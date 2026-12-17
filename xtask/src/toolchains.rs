//! The pinned toolchains: Rust (`rust-toolchain.toml`) and Zig
//! (`.zig-version`).

use std::path::PathBuf;
use std::process::Command;

/// The Rust version `rust-toolchain.toml` pins (its `channel`).
pub fn pinned_rust() -> Result<String, String> {
    let path = crate::workspace_root().join("rust-toolchain.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .find_map(|line| {
            let value = line
                .strip_prefix("channel")?
                .trim()
                .strip_prefix('=')?
                .trim();
            Some(value.trim_matches('"').to_owned())
        })
        .ok_or_else(|| format!("{}: no channel", path.display()))
}

/// `rustc --version` of the toolchain this workspace builds with, checked
/// against the pin.
pub fn rust_version() -> Result<String, String> {
    let output = rustc(&["--version"])?;
    let pinned = pinned_rust()?;
    if !output.starts_with(&format!("rustc {pinned} ")) {
        return Err(format!(
            "{output} is not the Rust that rust-toolchain.toml pins ({pinned})"
        ));
    }
    Ok(output)
}

/// The sysroot of the pinned Rust toolchain.
pub fn rust_sysroot() -> Result<PathBuf, String> {
    rust_version()?;
    Ok(PathBuf::from(rustc(&["--print", "sysroot"])?))
}

fn rustc(args: &[&str]) -> Result<String, String> {
    // Run from the workspace, so rustup applies rust-toolchain.toml.
    let output = Command::new("rustc")
        .args(args)
        .current_dir(crate::workspace_root())
        .env_remove("RUSTUP_TOOLCHAIN")
        .output()
        .map_err(|e| format!("running rustc: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "rustc {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The pinned Zig, found like `tools/zig-cc-x86_64-linux-musl` and
/// `crates/neno-vt/build.rs` find it: `NENO_ZIG`, else `zig` on `PATH`,
/// else `~/.local/bin/zig`, checked against `.zig-version`.
pub fn zig() -> Result<PathBuf, String> {
    let candidates = std::env::var_os("NENO_ZIG")
        .map(PathBuf::from)
        .into_iter()
        .chain(std::iter::once(PathBuf::from("zig")))
        .chain(std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/bin/zig")));
    let wanted = pinned_zig()?;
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
pub fn pinned_zig() -> Result<String, String> {
    let path = crate::workspace_root().join(".zig-version");
    std::fs::read_to_string(&path)
        .map(|text| text.trim().to_owned())
        .map_err(|e| format!("{}: {e}", path.display()))
}
