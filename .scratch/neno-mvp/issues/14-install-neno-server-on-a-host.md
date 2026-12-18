# 14: Install neno-server on a Host

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** On first connect, the client core installs its own `neno-server` Release into the user's home directory, with no root, no internet access on the Host and no SFTP (ADR 0004). Installation is idempotent and safe when two Clients do it at once. Every way it can fail produces a specific explanation.

**Blocked by:** 01 (Build skeleton: a static neno-server with libghostty-vt), 11 (SSH with keys or the agent, and neno's own host-key checking)

**Status:** resolved

- [x] A minimal shell probe finds the architecture and a user-writable install location.
- [x] The `neno-server` binary embedded in the Client is streamed over an SSH exec channel into a private, uniquely named staging directory.
- [x] The installer checks the size, runs the staged binary once to report its own SHA-256, compares it with the expected value, and only then activates the Release atomically next to any existing Releases.
- [x] Installing twice is a no-op, and two concurrent installs converge on one correct install. An interrupted upload is never activated.
- [x] Unsupported platform, noexec home, read-only home, full disk, permission errors and stale locks each produce their own message.
- [x] Login scripts that print text are detected before the bridge starts, and the error explains it.
- [x] Installation works on a Host with SFTP disabled.

## Comments

- Built in `neno_client_core::install` (`ensure_installed`, `probe`), with `neno-server version --sha256` on the server side. Layout on the Host: `${XDG_DATA_HOME:-~/.local/share}/neno/releases/<release-id>/neno-server`, private `staging/` directories, and an `install.lock` symlink naming its holder. Tests: `crates/neno-client-core/tests/install.rs` (23 tests, all six distros, run by `cargo xtask ci hosts`).
- Deviation: the container tests upload the binary from `NENO_SERVER_BIN` (`ServerRelease::from_binary`), because there is no Client binary yet. `ServerRelease::embedded()` embeds a server when built with `NENO_EMBED_SERVER`; a test checks the embedded bytes, digest and Release ID, but nothing installs through it end to end. It is not compressed yet: compression and the manifest check belong to ticket 39.
- Deviation: the lock only saves duplicate uploads. Correctness comes from verifying before an atomic no-clobber rename. Locks whose holder is provably dead (process gone, or taken before the last reboot) are removed and reported (`stale_locks_removed`). A live holder gets `InstallBusy` after `lock_wait`. A lock from another machine sharing the home gets `StaleLock` with the path to delete.
- Noisy login scripts are caught by the probe, which runs first on every connect, so before the bridge (ticket 15) ever starts. Only text on stdout is rejected; text on stderr is harmless and allowed (tested).
- Unverified: login shells other than bash (zsh, fish, csh, tcsh). The exec line `sh -c 'eval "$(head -c N)"' …` was designed to parse the same in all of them, but the test images only have bash.
- Unverified: real NFS-shared homes (the other-machine lock was simulated) and real disk quotas (EDQUOT is classified by its message; only ENOSPC on a tmpfs was tested).
- Unverified: `ExecRefused`, the case where SELinux or fapolicyd forbids running programs from home. The containers have no such policy; only the noexec mount was tested.
- Unverified: a SIGKILL of the install shell in the middle of an upload leaves `head` waiting on stdin. The Client then fails after `step_timeout` (60 s), and the next install removes the dead lock and the staged upload (tested with a simulated dead holder).
- No fsync before activation, because CentOS 7's `sync` takes no file argument. A binary truncated by a crash just after activation fails the next connect's verification and is replaced (tested as "a damaged Release is replaced").
- `neno-test-hosts` gained `HostOptions` and `Host::start_with`. Ticket 12 adds a similar `start_with_sshd_options`; whichever merges second should fold it into `HostOptions::sshd_args`.
- Install layout and the API for tickets 15, 17, 18, 37 and 39 are recorded in the shared notes (`install.md`).
- Resolved: merged into integration/all-specs in 344cedb (branch ticket/M14); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
