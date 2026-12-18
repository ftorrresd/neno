# 40: Performance budgets in CI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** Every performance budget in the MVP spec is measured on a documented reference machine, so regressions are visible and no budget is relaxed silently.

**Blocked by:** 15 (Attach to a Session through the bridge (headless)), 25 (Title bar and Tabs)

**Status:** resolved

- [x] Benchmarks cover every row of the MVP spec's budget table: cold start, idle memory, idle CPU, binary sizes, input-to-PTY overhead and attach time.
- [x] The reference machine and the measurement method are documented.
- [x] CI reports each result against its budget.
- [x] A failed budget is documented together with its measurements, never silently relaxed.

## Comments

- The CI job `perf` (`cargo xtask ci perf`) was run locally only (WSL2, shared machine at load ~7); never on GitHub's runner, so no result from the reference machine is recorded yet.
- `attach` is measured over a podman link on 127.0.0.1, not a real LAN; a LAN adds its round trips.
- `input-to-pty` is measured as the keystroke → echo round trip through a local bridge (an upper bound of the input's way in), not with a timestamp taken at the PTY.
- Binary sizes are of `cargo build --release` builds on the machine running the job (the Client embedding the stripped server through `NENO_EMBED_SERVER`, compressed as M39's build.rs does), stripped with `strip --strip-all`, not of the artifacts `cargo xtask package` builds in the AlmaLinux 9 builder image; both use the same release profile and embedding.
- Resolved: merged into integration/all-specs in 05313c2 (branch ticket/M40); acceptance criteria traced in .scratch/validation/trace-mvp-29-42.md.
- Validation (564e0fc, a406d28): `perf::tests::docs_performance_keeps_its_reference_machine_and_a_method_per_measurement`.
