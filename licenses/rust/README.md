# The Rust standard library

Both binaries link the Rust standard library (`std`, `core`, `alloc` and the
crates they are built from). It is MIT OR Apache-2.0; some of its parts are
under other permissive licences, which its `COPYRIGHT-library.html` lists.

That file ships with the Rust toolchain (`share/doc/rust/COPYRIGHT-library.html`
in the sysroot), so it is not copied here: `cargo xtask package` reads it
from the toolchain that `rust-toolchain.toml` pins and quotes it, as text,
in the release's `LICENSES`.
