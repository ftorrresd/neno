# 01: Build skeleton: a static neno-server with libghostty-vt

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The project gets its build and its first runnable binary. `neno-server` is a fully static musl binary with libghostty-vt linked in statically, and `neno-server version` prints its Release identity. CI builds it and runs it on every container Host image that later tickets test against, so the old-distribution promise (ADR 0002) is checked from day one.

**Blocked by:** None (can start immediately)

**Status:** resolved

- [x] A Rust workspace with pinned Rust and Zig toolchains builds libghostty-vt from a pinned `vt-1.x` release tag and links it statically.
- [x] `neno-server` is fully static (musl, with a faster allocator than musl's default), and CI fails if it gains any dynamic dependency.
- [x] `neno-server version` prints the Release identity: version, immutable release ID, protocol revision, snapshot format and target.
- [x] A safe Rust wrapper over the libghostty-vt C API holds all unsafe code. A test creates a terminal, writes bytes and reads the screen back.
- [x] Container Host images build in CI: AlmaLinux 8 and 9, Ubuntu 20.04 and 24.04, Debian 11 and CentOS 7, each with sshd, an unprivileged test account and no outbound internet.
- [x] `neno-server version` runs on every one of those images, CentOS 7 included.
- [x] libghostty-vt's licence is recorded for the release notices.

## Comments

- CI: `.github/workflows/ci.yml` has never run on GitHub (nothing was pushed). Every job was run locally with its command instead, and all passed: `cargo xtask ci test`, `cargo xtask ci static-server` and `cargo xtask ci hosts` (all six distros). Not checked: whether the `--internal` podman network plus 127.0.0.1 port publishing works with the podman 4.9 on GitHub's ubuntu-24.04 runners. It works with rootless podman 5.8 here.
- libghostty-vt is built from the official `libghostty-vt-1.1.0` release tarball, the release of tag `vt-1.1.0`, not from a git checkout of the tag. PACKAGING-LIBGHOSTTY.md asks for the tarball, because a checkout builds the Ghostty app. Its SHA-256s and minisign signatures were verified.
- Builds without `NENO_RELEASE_ID` report release ID `0.1.0-dev`, so they don't have unique IDs. `cargo xtask build-server --release-id ID` sets a real one. The release pipeline that picks IDs comes later.
- Snapshot format is `ghostty-vt-1.1.0/snapshot-v1`. The library version is part of the name because libghostty-vt says snapshot format 1 may still break between releases.
- The Debian 11 image installs from snapshot.debian.org, at the date its base image records. The live bullseye-security pool now returns 404.
- Resolved: merged into integration/all-specs in c16534c (branch ticket/M01); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
- Fix pass 905b23e (merged in 11c5e9e): `Terminal::screen_text` is the screen alone and the scrollback is read apart; `terminal::the_screen_text_is_the_screen_and_the_scrollback_is_apart`.
