//! `cargo xtask ci walkthrough [--distro NAME]... [--screens DIR]`: the
//! live walkthrough (`crates/neno/tests/walkthrough/`): a release build
//! of `neno` with this tree's static `neno-server` embedded, on a private
//! Xvfb against container Hosts, driven like a user, with screenshots.
//!
//! Runs here, not in the display image: it needs podman for the Hosts and
//! `Xvfb` on this machine. Every step runs on AlmaLinux 9; any other
//! distro named runs steps 1–3. Screenshots go to `--screens DIR`
//! (default `target/walkthrough/<distro>/`).

use std::path::PathBuf;

use crate::{
    OLDER_RELEASE_ID, OLDER_SNAPSHOT_FORMAT, build_server, build_server_claiming, cargo,
    option_value, run, target_dir,
};

pub fn ci_walkthrough(args: &[&str]) -> Result<(), String> {
    let server = build_server(None)?;
    let older = build_server_claiming(Some(OLDER_RELEASE_ID), Some(OLDER_SNAPSHOT_FORMAT))?;
    run(cargo()
        .args(["build", "--release", "--package", "neno", "--bin", "neno"])
        .env("NENO_EMBED_SERVER", &server))?;
    let neno = target_dir().join("release/neno");
    let screens = option_value(args, "--screens")
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| target_dir().join("walkthrough"));
    let mut command = cargo();
    command
        .args(["test", "--package", "neno", "--test", "walkthrough", "--"])
        .args(option_value(args, "--distro"))
        .env("NENO_WALKTHROUGH_TESTS", "1")
        .env("NENO_DISPLAY_TESTS", "1")
        .env("NENO_CONTAINER_TESTS", "1")
        .env("NENO_SERVER_BIN", &server)
        .env("NENO_OLDER_SERVER_BIN", &older)
        .env("NENO_WALKTHROUGH_NENO", &neno)
        .env("NENO_WALKTHROUGH_SCREENS", &screens);
    run(&mut command)
}
