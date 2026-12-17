# 07: Saved screen state on disk

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** A Session's screen and scrollback are continuously saved to disk, so they can survive the worker dying or the Host rebooting. An export command prints the saved screen as plain terminal output, which makes the saved state checkable now and lets a newer Release read an older one's state later.

**Blocked by:** 03 (Re-attach shows the current screen)

**Status:** ready-for-agent

- [ ] A snapshot is written every 30 seconds while the screen has changed. An idle Session writes nothing.
- [ ] A journal records output, resizes and other state changes in order, each with generation and sequence, and is synced every second.
- [ ] Writes go to a temporary file, then fsync, rename and a directory sync. An old snapshot and the journal it covers are retired only after the new snapshot is committed.
- [ ] Each worker enforces its Session's storage quota (100 MiB by default).
- [ ] The export command reads a Session's saved snapshot and journal and prints the main screen and scrollback as plain terminal output, also after its worker has been killed.
- [ ] A truncated or partly written journal is read up to its last valid record (tested).
