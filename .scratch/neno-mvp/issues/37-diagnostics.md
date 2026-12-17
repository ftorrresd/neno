# 37: Diagnostics

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Users can find out why something doesn't work, including over SSH with no display: both binaries have a doctor command, and the Client starts without a display for diagnostics.

**Blocked by:** 14 (Install neno-server on a Host), 21 (A window shows a live Session)

**Status:** ready-for-agent

- [ ] `neno-server doctor` reports a noexec or full home, missing `XDG_RUNTIME_DIR`, and host policies that kill user processes at logout, each with an explanation.
- [ ] `neno --version` and `neno --doctor` work with no display server.
- [ ] Display libraries are loaded at runtime where possible (ADR 0010), and `neno --doctor` lists any that are missing.
- [ ] The client core surfaces `neno-server doctor` findings when a Session doesn't survive a logout.
