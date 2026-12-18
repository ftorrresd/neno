# 15: Attach to a Session through the bridge (headless)

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The client core library can list, create, attach and detach Sessions on a Host over SSH, end to end, with no GUI. Each attached Session has a replica terminal in the Client that stays identical to the worker's. This is the main test seam for everything above it.

**Blocked by:** 03 (Re-attach shows the current screen), 05 (Control: the latest attach takes it, others are read-only), 14 (Install neno-server on a Host)

**Status:** resolved

- [x] `neno-server bridge --stdio` runs over a non-PTY exec channel. Hello exchanges Release identity and capabilities, and stdout carries only frames.
- [x] The bridge finds workers through their sockets and Session records and connects to them directly. There is no daemon (ADR 0001).
- [x] The client core API covers listing, creating, attaching and detaching Sessions, terminal input and output, resize and presentation facts.
- [x] Each attached Session has a libghostty-vt replica in the Client fed the same bytes as the worker. Their semantic digests match after attach and during live output.
- [x] One SSH transport per Host carries separate channels for control and terminal streams.
- [x] Attaching an Interrupted Session through the bridge Recovers it.
- [x] The bridge checks the total storage quota (2 GiB by default) when a Client connects.

## Comments

- Recovery here is the minimal one: under a per-Session lock, a fresh login shell with the same ID, name, creation time and working directory, and the generation incremented. The old screen, scrollback, history, banner and presentation facts are not restored yet; ticket 09 adds them from ticket 07's saved state.
- One bridge serves every Session on a Host, whatever Release runs it. Serving each Session by its own Release's bridge is ticket 17.
- Each channel runs its own `neno-server bridge --stdio`: one control channel per Host, one channel per attached Session. The container test checks that all of them run under one sshd session process.
- The total storage quota counts every file under the machine's state and cache directories. Drops must be stored there to count (ticket 32).
- The client core doesn't reconnect: a dropped link closes the Bridge and its terminal channels, and `Bridge::reattach` catches up. Reconnecting is ticket 16.
- Resolved: merged into integration/all-specs in 8daf961 (branch ticket/M15); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
- Fix pass 928f0a3 (merged in 11c5e9e): a worker of another build with the same Release ID is refused (OtherBuild).
- Validation (be133f2, 2ae9c24): `bridge_client::once_the_bridges_exit_only_the_session_workers_remain` checks there is no daemon.
