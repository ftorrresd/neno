# 03: Re-attach shows the current screen

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Attaching to a Session that kept running shows its screen and scrollback exactly as they are now, then continues live. This is the sync mechanism every Client relies on, including the plain-terminal-output path that ADR 0009 requires in the very first Release.

**Blocked by:** 02 (A Session runs a shell, and attach shows it live)

**Status:** resolved

- [x] Every output and resize event carries the Session's generation and a sequence number within that generation.
- [x] An attach presents the generation and last sequence it has. If the generation matches and the missed range is still in the replay buffer (4 MiB by default), the worker replays it.
- [x] Otherwise the worker sends a libghostty-vt snapshot (chunked, decompressed within strict bounds) when both sides use the same snapshot format, or plain terminal output from the formatter when they don't, then every later event. Snapshot and subscription share one atomic ordering boundary.
- [x] An attach can ask for plain terminal output explicitly.
- [x] Catch-up queues are bounded. An attacher that falls too far behind is re-synced or detached with an explicit error, and the PTY never waits for it (tested with a stalled reader).
- [x] Test: produce output, detach, produce more, re-attach. The attacher's screen matches the worker's by semantic digest, for both the snapshot and plain-output paths.

## Comments

- Built on branch `ticket/M03`. Tests: `crates/neno-server/tests/reattach.rs` (replay, snapshot, plain on request, plain for another snapshot format, other generation, stalled reader, re-sync), `crates/neno-vt/tests/sync.rs`, `crates/neno-proto/tests/snapshot.rs`, `crates/neno-client-core/tests/replica.rs`, and the debug attach CLI re-attach test in `tests/session.rs`.
- Deviation: the generation is the constant 1 (`worker/sync.rs`, `FIRST_GENERATION`) and isn't persisted; Recovery (M09) must persist it and increment it.
- Deviation: the per-connection catch-up queue limit is the replay buffer size (`--replay-buffer`, 4 MiB by default), not a separate setting. An attacher that overflows it is re-synced with a fresh snapshot once; overflowing again before that catch-up is written drops it with `ErrorCode::FellBehind`.
- Deviation: `PROTOCOL_REVISION` stays 1 (nothing is released yet); the new fields default so older peers still decode.
- Plain terminal output keeps only the active screen: with a full-screen program on the alternate screen, the primary screen and its scrollback are lost (as the spec allows). Default colours are not sent, only colours a program changed.
- Found, not fixed (M01): `neno_vt::Terminal::screen_text()` returns the scrollback as well as the visible screen, against its doc comment.
- Resolved: merged into integration/all-specs in 873b8b6 (branch ticket/M03); acceptance criteria traced in .scratch/validation/trace-mvp-01-14.md.
