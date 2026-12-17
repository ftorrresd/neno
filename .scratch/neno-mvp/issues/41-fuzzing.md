# 41: Fuzzing

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The parsers that read untrusted or corruptible input are fuzzed, so malformed frames, damaged state files or odd config can't crash neno.

**Blocked by:** 03 (Re-attach shows the current screen), 07 (Saved screen state on disk), 19 (Config file and Workspace state)

**Status:** ready-for-agent

- [ ] Fuzz targets cover protocol frame decoding, snapshot and journal reading (including truncation and corruption), the config file parser, and terminal byte streams fed to the worker.
- [ ] CI runs each target for a bounded time.
- [ ] Every crash found becomes a regression test.
