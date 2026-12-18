# 39: Release packaging and ELF audits

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Releases are produced reproducibly with every artifact, and CI proves the runtime dependency contract (ADRs 0002 and 0010) on every release build.

**Blocked by:** 14 (Install neno-server on a Host), 37 (Diagnostics)

**Status:** resolved

- [x] A release produces the Client binary (with the embedded server), the standalone `neno-server`, SHA256SUMS, the release manifest, LICENSES, an SBOM and separate debug symbols.
- [x] One immutable release ID is shared by both binaries. The manifest holds a separate hash for each artifact, and a packaging test checks the embedded server's hash against it.
- [x] An ELF audit fails on any DT_NEEDED entry outside the Client allowlist, any glibc symbol newer than 2.34, any dynamic dependency in `neno-server`, or instructions beyond the conservative x86-64 baseline.
- [x] Runtime tracing records every library loaded with dlopen during GUI and server smoke runs.
- [x] Licence notices are available from the binary.
- [x] The Client builds in an AlmaLinux 9-compatible sysroot with pinned toolchains.

## Comments

- `cargo xtask package [--release-id ID]` builds `target/package/<ID>/` (neno, neno-server, their `.debug` files, LICENSES, `sbom.cdx.json` in CycloneDX 1.5, `manifest.json`, SHA256SUMS) and runs `cargo xtask check-release DIR`, the packaging test; `cargo xtask smoke DIR` does the traced smoke runs; `cargo xtask ci release` (CI job `release`) does all three. Verified locally with ID `0.1.0-m39`.
- The builder sysroot is AlmaLinux 9 itself (`tools/images/builder-almalinux-9`, base image pinned by digest; glibc, gcc and binutils versions go into the manifest); Rust and Zig come from the host's pinned toolchains, mounted read-only.
- The GUI smoke runs open a window on a Host that doesn't resolve (no Session is drawn); headless Weston has no keyboard, so xkbcommon is exercised only on X11. On Wayland the Client also dlopens libX11 and libX11-xcb (allowed by ADR 0010; see diagnostics notes on tiny-xlib).
- neno-server is static, so its tracing is `strace -f` of its own processes (shells it starts are left out); it opened no shared object.
- Reproducibility: paths are remapped and the toolchains and sysroot pinned, and two `neno-server` builds in separate target directories came out byte-identical; the Client was built only once.
- Unverified: the GitHub `release` job itself was not run (never pushed); on GitHub it builds libghostty-vt in the container on a cache miss (the build container has the network for that).
- Resolved: merged into integration/all-specs in 5ee61a9 (branch ticket/M39); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
- Validation (564e0fc, bbf0293): `package::tests::the_release_images_bases_are_pinned_by_digest`, `the_toolchains_are_pinned_to_exact_versions`, `a_build_uses_the_mounted_pinned_toolchains`.
