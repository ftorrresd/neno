//! Builds the release's licence notices into `neno` when `NENO_LICENSES`
//! names its LICENSES file (`cargo xtask package` sets it): `neno licenses`
//! prints them. They are zlib-compressed into `OUT_DIR`.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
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
