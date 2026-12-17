# 03: Re-attach shows the current screen

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Attaching to a Session that kept running shows its screen and scrollback exactly as they are now, then continues live. This is the sync mechanism every Client relies on, including the plain-terminal-output path that ADR 0009 requires in the very first Release.

**Blocked by:** 02 (A Session runs a shell, and attach shows it live)

**Status:** ready-for-agent

- [ ] Every output and resize event carries the Session's generation and a sequence number within that generation.
- [ ] An attach presents the generation and last sequence it has. If the generation matches and the missed range is still in the replay buffer (4 MiB by default), the worker replays it.
- [ ] Otherwise the worker sends a libghostty-vt snapshot (chunked, decompressed within strict bounds) when both sides use the same snapshot format, or plain terminal output from the formatter when they don't, then every later event. Snapshot and subscription share one atomic ordering boundary.
- [ ] An attach can ask for plain terminal output explicitly.
- [ ] Catch-up queues are bounded. An attacher that falls too far behind is re-synced or detached with an explicit error, and the PTY never waits for it (tested with a stalled reader).
- [ ] Test: produce output, detach, produce more, re-attach. The attacher's screen matches the worker's by semantic digest, for both the snapshot and plain-output paths.
