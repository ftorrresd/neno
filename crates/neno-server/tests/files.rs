//! Where a Session's files and socket live (ADR 0005): per-machine state and
//! cache directories under the XDG homes, sockets under `XDG_RUNTIME_DIR` or
//! a short private fallback, directories 0700 and files 0600.

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use common::{Sandbox, is_socket};

/// This machine's key: `/etc/machine-id`, read independently of neno.
fn machine_key() -> String {
    let id = fs::read_to_string("/etc/machine-id").unwrap_or_default();
    let id = id.trim();
    if !id.is_empty() {
        return id.to_owned();
    }
    let hostname = fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
    format!("host-{}", hostname.trim())
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .permissions()
        .mode()
        & 0o777
}

fn fallback_socket(session: &str) -> PathBuf {
    let uid = rustix::process::getuid().as_raw();
    PathBuf::from(format!("/tmp/neno-{uid}/{session}.sock"))
}

#[test]
fn session_state_lives_in_a_private_per_machine_directory() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();

    let machine_state = sandbox.state_home.join("neno/machines").join(machine_key());
    let session_dir = machine_state.join("sessions").join(&session);
    let machine_cache = sandbox.cache_home.join("neno/machines").join(machine_key());
    for dir in [
        sandbox.state_home.join("neno"),
        sandbox.state_home.join("neno/machines"),
        machine_state.clone(),
        machine_state.join("sessions"),
        session_dir.clone(),
        machine_cache,
    ] {
        assert_eq!(mode(&dir), 0o700, "{}", dir.display());
    }
    let files = files_in(&session_dir);
    assert!(!files.is_empty());
    for file in files {
        let wanted = if file.is_dir() { 0o700 } else { 0o600 };
        assert_eq!(mode(&file), wanted, "{}", file.display());
    }
}

/// Everything under `dir`, at any depth.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(files_in(&path));
        }
        files.push(path);
    }
    files
}

#[test]
fn the_socket_lives_in_a_private_directory_under_xdg_runtime_dir() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();

    let socket = sandbox.socket_path(&session);
    assert!(is_socket(&socket), "{}", socket.display());
    assert_eq!(mode(&socket), 0o600);
    assert_eq!(mode(socket.parent().unwrap()), 0o700);
}

#[test]
fn without_xdg_runtime_dir_the_socket_lives_in_a_private_directory_in_tmp() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session_with(|command| {
        command.env_remove("XDG_RUNTIME_DIR");
    });

    let socket = fallback_socket(&session);
    assert!(is_socket(&socket), "{}", socket.display());
    let dir = fs::symlink_metadata(socket.parent().unwrap()).unwrap();
    assert_eq!(dir.mode() & 0o777, 0o700);
    assert_eq!(dir.uid(), rustix::process::getuid().as_raw());

    // Attaching from a login that has no XDG_RUNTIME_DIR either works.
    let mut attach = sandbox.server();
    attach
        .env_remove("XDG_RUNTIME_DIR")
        .args(["session", "attach", &session]);
    let mut attacher = common::Attacher::spawn(attach);
    attacher.type_bytes(b"echo fallback-ok\n");
    attacher.wait_for_line("the shell's answer", |line| line == "fallback-ok");
}

#[test]
fn a_runtime_dir_too_long_for_a_socket_address_falls_back_to_tmp() {
    let sandbox = Sandbox::new();
    let long = sandbox.runtime_dir.join("x".repeat(100));
    fs::create_dir_all(&long).unwrap();
    let session = sandbox.create_session_with(|command| {
        command.env("XDG_RUNTIME_DIR", &long);
    });

    assert!(is_socket(&fallback_socket(&session)));
}
