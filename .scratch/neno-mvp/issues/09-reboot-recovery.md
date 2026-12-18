# 09: Reboot recovery

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** After a Host reboots, its Sessions show up as Interrupted. Attaching one Recovers it: the old screen and scrollback come back, a fresh login shell starts in the same working directory, its command history is restored, and a banner says what happened. Programs are never restarted and commands are never replayed.

**Blocked by:** 07 (Saved screen state on disk), 08 (Bash shell integration)

**Status:** resolved

- [x] `neno-server` accepts a test-only override for the boot ID and machine ID, and every test in this ticket uses it to simulate reboots and shared homes.
- [x] After a simulated reboot, Sessions with saved state and no live worker are listed as Interrupted.
- [x] Attaching an Interrupted Session Recovers it under a per-Session lock: last valid snapshot, valid journal prefix replayed with side effects off, stale alternate-screen and input modes reset, generation incremented, fresh login shell in the saved directory, history restored, banner printed.
- [x] A vanished working directory falls back to the home directory with a warning.
- [x] A damaged snapshot falls back to whatever metadata and history survived.
- [x] Two attaches at the same moment produce exactly one fresh shell.
- [x] With a shared home directory, one machine never sees or Recovers another machine's Sessions.
- [x] No environment variables are restored (ADR 0011).

## Comments

- Reboots are simulated (`NENO_TEST_BOOT_ID`, SIGKILL of worker and shell); a real reboot and systemd's shutdown order are unverified. For the shutdown race, SIGTERM now stops a worker keeping its Session Interrupted, and a shell killed by a signal waits 1 s for that SIGTERM before its Session Ends (tested with HUP-then-TERM, not with systemd).
- History restore verified for bash 4.2–5.2 (all six container Hosts); zsh restores its own at first precmd (M10) and was not tested here against this Recovery.
- The debug `session attach` also Recovers (it used to report "not running"); `session terminate` deletes an Interrupted Session under the recovery lock.
- session.json gained `limits` (replay buffer, storage quota, snapshot interval) so a Recovered worker keeps the Session's own; older records fall back to the defaults.
- Recovery onto another Release or snapshot format is left to M18; an unreadable snapshot from another format shows the "could not be read" warning.
- Resolved: merged into integration/all-specs in c2cf027 (branch ticket/M09); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
- Validation (be133f2, 356ea1b): `recovery::the_journal_is_replayed_without_side_effects` checks no query reply, clipboard write or Alert comes from the replayed journal.
