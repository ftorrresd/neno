//! Bakes the Release identity's build-time parts into the binary.
//!
//! `NENO_RELEASE_ID` names the Release. Release builds set it (see
//! `cargo xtask build-server`); without it, the binary is `<version>-dev`.

use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=NENO_RELEASE_ID");
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let release_id = env::var("NENO_RELEASE_ID")
        .ok()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| format!("{version}-dev"));
    // Release IDs name directories on Hosts.
    let valid = release_id.len() <= 64
        && !release_id.starts_with('.')
        && release_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b));
    if !valid {
        eprintln!(
            "NENO_RELEASE_ID {release_id:?} must be 1-64 characters from [A-Za-z0-9._+-], not starting with '.'"
        );
        std::process::exit(1);
    }
    println!("cargo:rustc-env=NENO_RELEASE_ID={release_id}");
    println!(
        "cargo:rustc-env=NENO_TARGET={}",
        env::var("TARGET").unwrap()
    );
}
