//! The XDG base directories neno keeps its files in.

use std::path::{Path, PathBuf};

/// `$XDG_CONFIG_HOME/neno/<name>`, or `~/.config/neno/<name>`. `None`
/// without either variable (or with neither absolute).
pub(crate) fn config_file(name: &str) -> Option<PathBuf> {
    Some(base("XDG_CONFIG_HOME", ".config")?.join("neno").join(name))
}

/// `$XDG_STATE_HOME/neno/<name>`, or `~/.local/state/neno/<name>`. `None`
/// without either variable (or with neither absolute).
pub(crate) fn state_file(name: &str) -> Option<PathBuf> {
    Some(
        base("XDG_STATE_HOME", ".local/state")?
            .join("neno")
            .join(name),
    )
}

/// The base directory `variable` names if it is absolute, else `fallback`
/// under an absolute `$HOME`.
fn base(variable: &str, fallback: &str) -> Option<PathBuf> {
    match std::env::var_os(variable) {
        Some(dir) if Path::new(&dir).is_absolute() => Some(PathBuf::from(dir)),
        _ => Some(
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute())?
                .join(fallback),
        ),
    }
}
