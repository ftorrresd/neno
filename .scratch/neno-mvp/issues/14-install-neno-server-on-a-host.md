# 14: Install neno-server on a Host

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** On first connect, the client core installs its own `neno-server` Release into the user's home directory, with no root, no internet access on the Host and no SFTP (ADR 0004). Installation is idempotent and safe when two Clients do it at once. Every way it can fail produces a specific explanation.

**Blocked by:** 01 (Build skeleton: a static neno-server with libghostty-vt), 11 (SSH with keys or the agent, and neno's own host-key checking)

**Status:** ready-for-agent

- [ ] A minimal shell probe finds the architecture and a user-writable install location.
- [ ] The `neno-server` binary embedded in the Client is streamed over an SSH exec channel into a private, uniquely named staging directory.
- [ ] The installer checks the size, runs the staged binary once to report its own SHA-256, compares it with the expected value, and only then activates the Release atomically next to any existing Releases.
- [ ] Installing twice is a no-op, and two concurrent installs converge on one correct install. An interrupted upload is never activated.
- [ ] Unsupported platform, noexec home, read-only home, full disk, permission errors and stale locks each produce their own message.
- [ ] Login scripts that print text are detected before the bridge starts, and the error explains it.
- [ ] Installation works on a Host with SFTP disabled.
