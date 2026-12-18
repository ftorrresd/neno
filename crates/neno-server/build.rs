//! Bakes the Release identity's build-time parts into the binary.
//!
//! `NENO_RELEASE_ID` names the Release. Release builds set it (see
//! `cargo xtask build-server`); without it, the binary is `<version>-dev`.
//!
//! `NENO_LICENSES` names the release's LICENSES file, which `neno-server
//! licenses` prints; it is built in zlib-compressed. `cargo xtask package`
//! sets it.

use std::env;
use std::fs;
use std::path::PathBuf;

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
    embed_licenses();
}

/// Compresses the file `NENO_LICENSES` names into `OUT_DIR`.
fn embed_licenses() {
    println!("cargo::rerun-if-env-changed=NENO_LICENSES");
    println!("cargo::rustc-check-cfg=cfg(neno_licenses)");
    let Some(path) = env::var_os("NENO_LICENSES").filter(|p| !p.is_empty()) else {
        return;
    };
    let path = PathBuf::from(path);
    println!("cargo::rerun-if-changed={}", path.display());
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("NENO_LICENSES={}: {error}", path.display()));
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("LICENSES.zlib");
    fs::write(
        &out,
        miniz_oxide::deflate::compress_to_vec_zlib(text.as_bytes(), 9),
    )
    .unwrap_or_else(|error| panic!("{}: {error}", out.display()));
    println!("cargo::rustc-cfg=neno_licenses");
    println!("cargo::rustc-env=NENO_LICENSES_ZLIB={}", out.display());
}
