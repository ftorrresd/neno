//! Embeds a `neno-server` Release when `NENO_EMBED_SERVER` names one.
//!
//! `NENO_EMBED_SERVER` is the path of a static `neno-server`; its SHA-256 is
//! taken here, so `ServerRelease::embedded()` can make the Host prove it
//! received exactly these bytes. Its Release ID is the Client's own:
//! `NENO_RELEASE_ID`, or `<version>-dev` (the rule `neno-server`'s build uses).

use std::env;
use std::fs;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

fn main() {
    println!("cargo::rerun-if-env-changed=NENO_EMBED_SERVER");
    println!("cargo::rerun-if-env-changed=NENO_RELEASE_ID");
    println!("cargo::rustc-check-cfg=cfg(neno_embedded_server)");
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let release_id = env::var("NENO_RELEASE_ID")
        .ok()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| format!("{version}-dev"));
    println!("cargo::rustc-env=NENO_CLIENT_RELEASE_ID={release_id}");

    let Some(path) = env::var_os("NENO_EMBED_SERVER").filter(|p| !p.is_empty()) else {
        return;
    };
    let path = fs::canonicalize(PathBuf::from(&path)).unwrap_or_else(|error| {
        panic!(
            "NENO_EMBED_SERVER={}: {error}",
            PathBuf::from(&path).display()
        )
    });
    println!("cargo::rerun-if-changed={}", path.display());
    let binary = fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let sha256: String = Sha256::digest(&binary)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    println!("cargo::rustc-cfg=neno_embedded_server");
    println!("cargo::rustc-env=NENO_EMBEDDED_SERVER={}", path.display());
    println!("cargo::rustc-env=NENO_EMBEDDED_SERVER_SHA256={sha256}");
}
