# 18: Move, and Recovery onto the newest Release

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** A Session on an older Release can be Moved onto the newest one, and Interrupted Sessions Recover onto the newest installed Release, using the plain-terminal-output path whenever snapshot formats differ.

**Blocked by:** 09 (Reboot recovery), 17 (Update neno-server while Sessions keep their Release)

**Status:** resolved

- [x] Move ends the Session's programs and Recovers it on the newer Release, once the caller has confirmed.
- [x] Interrupted Sessions Recover onto the newest installed Release.
- [x] When a snapshot comes from another Release, that Release's own binary exports the screen as plain terminal output, and recovery starts from that. If that binary is gone, recovery falls back to plain text.
- [x] Attaching to a Session whose snapshot format differs from the Client's uses plain-terminal-output sync, and live output after that point is exact.

## Comments

- "Falls back to plain text" is built as: when the Release that saved the screen is gone or its export fails, the newer Release reads what it can itself (the whole saved screen if it knows the format, else the journal after the newest snapshot it can't read) and says so in the banner; snapshot files carry no separate text copy.
- The older test Release claims another libghostty-vt snapshot format through a build-time override (`NENO_TEST_SNAPSHOT_FORMAT`, `cargo xtask build-server --snapshot-format`), since both test Releases are built from the same libghostty-vt.
- Reboots are simulated by killing the worker (SIGKILL), as M17's tests do; no real reboot of a container Host.
- The confirmation dialog and the Move menu entry are the GUI's (M21/M30); the client core offers `MoveOffer::action()`/`warning()` and only takes a confirmed Move.
- Releases older than this one have no `move` capability; a Client still routes their Interrupted Sessions to the newest bridge. Not tested against a real pre-M18 Release.
- A Session attached through a Connection follows a Move by itself (relinks through the newer Release's bridge); this changes M16's relink routing (see notes/client-session.md).
- Resolved: merged into integration/all-specs in 9d5d117 (branch ticket/M18); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
