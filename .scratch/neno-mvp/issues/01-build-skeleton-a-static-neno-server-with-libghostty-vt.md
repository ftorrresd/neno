# 01: Build skeleton: a static neno-server with libghostty-vt

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The project gets its build and its first runnable binary. `neno-server` is a fully static musl binary with libghostty-vt linked in statically, and `neno-server version` prints its Release identity. CI builds it and runs it on every container Host image that later tickets test against, so the old-distribution promise (ADR 0002) is checked from day one.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

- [ ] A Rust workspace with pinned Rust and Zig toolchains builds libghostty-vt from a pinned `vt-1.x` release tag and links it statically.
- [ ] `neno-server` is fully static (musl, with a faster allocator than musl's default), and CI fails if it gains any dynamic dependency.
- [ ] `neno-server version` prints the Release identity: version, immutable release ID, protocol revision, snapshot format and target.
- [ ] A safe Rust wrapper over the libghostty-vt C API holds all unsafe code. A test creates a terminal, writes bytes and reads the screen back.
- [ ] Container Host images build in CI: AlmaLinux 8 and 9, Ubuntu 20.04 and 24.04, Debian 11 and CentOS 7, each with sshd, an unprivileged test account and no outbound internet.
- [ ] `neno-server version` runs on every one of those images, CentOS 7 included.
- [ ] libghostty-vt's licence is recorded for the release notices.
