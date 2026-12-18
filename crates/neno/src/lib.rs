//! The neno Client's desktop app, as a library so tests can drive it: see
//! [`app`]. The `neno` binary is its command line; [`instance`] makes it
//! one process per desktop login.

pub mod app;
mod dbus;
pub mod instance;
