# 39: Release packaging and ELF audits

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Releases are produced reproducibly with every artifact, and CI proves the runtime dependency contract (ADRs 0002 and 0010) on every release build.

**Blocked by:** 14 (Install neno-server on a Host), 37 (Diagnostics)

**Status:** ready-for-agent

- [ ] A release produces the Client binary (with the embedded server), the standalone `neno-server`, SHA256SUMS, the release manifest, LICENSES, an SBOM and separate debug symbols.
- [ ] One immutable release ID is shared by both binaries. The manifest holds a separate hash for each artifact, and a packaging test checks the embedded server's hash against it.
- [ ] An ELF audit fails on any DT_NEEDED entry outside the Client allowlist, any glibc symbol newer than 2.34, any dynamic dependency in `neno-server`, or instructions beyond the conservative x86-64 baseline.
- [ ] Runtime tracing records every library loaded with dlopen during GUI and server smoke runs.
- [ ] Licence notices are available from the binary.
- [ ] The Client builds in an AlmaLinux 9-compatible sysroot with pinned toolchains.
