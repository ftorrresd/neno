# 41: Fuzzing

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The parsers that read untrusted or corruptible input are fuzzed, so malformed frames, damaged state files or odd config can't crash neno.

**Blocked by:** 03 (Re-attach shows the current screen), 07 (Saved screen state on disk), 19 (Config file and Workspace state)

**Status:** resolved

- [x] Fuzz targets cover protocol frame decoding, snapshot and journal reading (including truncation and corruption), the config file parser, and terminal byte streams fed to the worker.
- [x] CI runs each target for a bounded time.
- [x] Every crash found becomes a regression test.

## Comments

- CI runs each target for a bounded time: verified with `cargo xtask ci fuzz` locally (the `fuzz` job in `.github/workflows/ci.yml` runs exactly that, 60 s per target; after the merge into `integration/all-specs`, `--seconds 5` ran all 8 targets and found nothing). The GitHub job itself has not run yet.
- Targets are built on stable Rust without a sanitizer (no nightly): under ASan the `terminal` target hit libFuzzer's 2 GiB limit with a small live heap, and ASan doesn't instrument the Zig-built libghostty-vt. Each target ran 60-90 s locally with nothing left to find.
- Not fuzzed: the worker's query filter and shell-integration FIFO (M10's modules), the ssh_config and known_hosts readers, the transfer protocol (M32). A crafted snapshot with valid checksums can still make libghostty-vt map large pages (its pages bypass neno-vt's 256 MiB allocation cap); terminal sizes are capped at 4096 cells.
- One finding is libghostty-vt behaviour neno can't fix (a restored alternate screen rewraps differently after a resize): kept as an ignored test in `crates/neno-vt/tests/sync.rs`, and the `terminal` target stops comparing its replica after such a resize.
- Resolved: merged into integration/all-specs in 8caa045 (branch ticket/M41); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
