//! `neno-server licenses`: the licence notices built into this binary.
//!
//! A release build carries its release's LICENSES file, zlib-compressed:
//! `cargo xtask package` writes it and builds with `NENO_LICENSES` naming
//! it (see `build.rs`). Other builds carry a short statement instead.

use std::borrow::Cow;

/// What a build without `NENO_LICENSES` prints.
#[cfg_attr(neno_licenses, allow(dead_code))]
const UNPACKAGED: &str = "\
neno is licensed under the MIT License or the Apache License, Version 2.0,
at your option.

This build carries no third-party licence notices. Release builds do:
`cargo xtask package` writes them to the release's LICENSES file and builds
them into neno and neno-server. The licences of the native code neno links
and of the fonts and Themes it bundles are in licenses/ in its source tree.
";

/// The licence notices.
pub fn notices() -> Cow<'static, str> {
    #[cfg(neno_licenses)]
    {
        static ZLIB: &[u8] = include_bytes!(env!("NENO_LICENSES_ZLIB"));
        let text = miniz_oxide::inflate::decompress_to_vec_zlib(ZLIB)
            .expect("build.rs compressed the notices");
        return Cow::Owned(
            String::from_utf8(text).expect("build.rs checked the notices are UTF-8"),
        );
    }
    #[allow(unreachable_code)]
    Cow::Borrowed(UNPACKAGED)
}
