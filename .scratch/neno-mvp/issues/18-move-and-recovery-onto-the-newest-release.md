# 18: Move, and Recovery onto the newest Release

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** A Session on an older Release can be Moved onto the newest one, and Interrupted Sessions Recover onto the newest installed Release, using the plain-terminal-output path whenever snapshot formats differ.

**Blocked by:** 09 (Reboot recovery), 17 (Update neno-server while Sessions keep their Release)

**Status:** ready-for-agent

- [ ] Move ends the Session's programs and Recovers it on the newer Release, once the caller has confirmed.
- [ ] Interrupted Sessions Recover onto the newest installed Release.
- [ ] When a snapshot comes from another Release, that Release's own binary exports the screen as plain terminal output, and recovery starts from that. If that binary is gone, recovery falls back to plain text.
- [ ] Attaching to a Session whose snapshot format differs from the Client's uses plain-terminal-output sync, and live output after that point is exact.
