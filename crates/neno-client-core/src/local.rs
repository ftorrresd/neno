//! The Local Host (ADR 0019): this computer's own account, a Host reached
//! without SSH through local `neno-server` processes
//! ([`crate::connection::Connection::open_local`]).
//!
//! It is called [`LOCAL_HOST`] (`local`) wherever a Host is named (the
//! config file, Recipes, the Workspace, `neno --connect`), and is shown to
//! the user as this computer's name marked "(local)"
//! ([`crate::config::Host::display_name`]).

/// The Local Host's name. Reserved: no other Host can be called this.
pub const LOCAL_HOST: &str = "local";

/// This computer's host name, as the kernel has it; `None` if it can't be
/// read or is empty.
pub fn host_name() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// What the user sees for the Local Host: this computer's name marked
/// "(local)".
pub fn display_name() -> String {
    let name = host_name().unwrap_or_else(|| "this computer".to_owned());
    format!("{name} (local)")
}
