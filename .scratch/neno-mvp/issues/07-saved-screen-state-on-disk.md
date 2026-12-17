# 07: Saved screen state on disk

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** A Session's screen and scrollback are continuously saved to disk, so they can survive the worker dying or the Host rebooting. An export command prints the saved screen as plain terminal output, which makes the saved state checkable now and lets a newer Release read an older one's state later.

**Blocked by:** 03 (Re-attach shows the current screen)

**Status:** ready-for-agent

- [x] A snapshot is written every 30 seconds while the screen has changed. An idle Session writes nothing.
- [x] A journal records output, resizes and other state changes in order, each with generation and sequence, and is synced every second.
- [x] Writes go to a temporary file, then fsync, rename and a directory sync. An old snapshot and the journal it covers are retired only after the new snapshot is committed.
- [x] Each worker enforces its Session's storage quota (100 MiB by default).
- [x] The export command reads a Session's saved snapshot and journal and prints the main screen and scrollback as plain terminal output, also after its worker has been killed.
- [x] A truncated or partly written journal is read up to its last valid record (tested).

## Comments

- M07 (branch `ticket/M07`): the snapshot interval is 30 s in code (`DEFAULT_SNAPSHOT_INTERVAL`); the tests shorten it with the hidden `--snapshot-interval-ms` instead of waiting 30 s. "Idle writes nothing" is checked by file mtimes and sizes over 2 s.
- The order temp file, fsync, rename, directory fsync and the 1 s journal sync are checked by reading the code only (no strace here); durability across power loss is not tested. Retiring only after the commit is tested by killing the worker at five moments of a flood with 20 ms snapshots.
- "Other state changes": every ordered event the worker publishes (output, resize) is journaled. Presentation facts are not: session.json keeps the latest, and they don't change the screen.
- The quota counts every file in the Session directory and its subdirectories (M08's history) except `worker.log`. A snapshot only starts if it fits uncompressed, so a quota smaller than the saved state plus one uncompressed snapshot leaves saving stopped (logged) while the Session keeps working; events while saving is stopped are lost from disk until the next snapshot.
- The generation is now saved in session.json (`generation`) and in the saved files' names; M09 must increment it on Recovery.
- A snapshot written by a Release with another libghostty-vt snapshot format is not read; export falls back to older files. `session export --output FILE` (bytes to FILE, JSON on stdout) is the hand-off for a newer Release (M18), not used by anything yet.
- Outside this ticket's modules: `neno-server` now builds mimalloc with `no_thp`. With transparent huge pages an idle worker used 10.2 MB RSS and 14.3 MB after its first snapshot (past the 10 MiB budget); now 4.5 MB and 4.6 MB (static build, THP `madvise`, WSL2).
