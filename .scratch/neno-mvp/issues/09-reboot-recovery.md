# 09: Reboot recovery

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** After a Host reboots, its Sessions show up as Interrupted. Attaching one Recovers it: the old screen and scrollback come back, a fresh login shell starts in the same working directory, its command history is restored, and a banner says what happened. Programs are never restarted and commands are never replayed.

**Blocked by:** 07 (Saved screen state on disk), 08 (Bash shell integration)

**Status:** ready-for-agent

- [ ] `neno-server` accepts a test-only override for the boot ID and machine ID, and every test in this ticket uses it to simulate reboots and shared homes.
- [ ] After a simulated reboot, Sessions with saved state and no live worker are listed as Interrupted.
- [ ] Attaching an Interrupted Session Recovers it under a per-Session lock: last valid snapshot, valid journal prefix replayed with side effects off, stale alternate-screen and input modes reset, generation incremented, fresh login shell in the saved directory, history restored, banner printed.
- [ ] A vanished working directory falls back to the home directory with a warning.
- [ ] A damaged snapshot falls back to whatever metadata and history survived.
- [ ] Two attaches at the same moment produce exactly one fresh shell.
- [ ] With a shared home directory, one machine never sees or Recovers another machine's Sessions.
- [ ] No environment variables are restored (ADR 0011).
