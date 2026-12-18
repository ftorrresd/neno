# V1 — CI matrix, run locally

Commit tested: `11c5e9e` (integration/all-specs). 2026-12-18, Intel Core Ultra 9 185H, 22 CPUs, WSL2; load average ~9 throughout (the V3 walkthrough was running alongside).
Logs: not committed.

How it was run: `cargo xtask ci static-server` first, its `neno-server` copied aside and passed to the others as `--server-bin` (as CI does with the artifact). For `hosts`, each `CONTAINER_TESTS` target was run with exactly the command and env `run_container_tests` uses (`NENO_CONTAINER_TESTS=1`, `NENO_SERVER_BIN`, the distro filter), but one target at a time so a failure couldn't hide later targets; none failed. `compat` ran as `cargo xtask ci compat --server-bin … --distro D`. The repository has no `v*` tags, so the compat matrix is only this tree against itself as Release `0.1.0-0.older` (another snapshot format). Container images were already built (cached), so wall times exclude image builds.

## Results

| Job | almalinux-8 | almalinux-9 | ubuntu-20.04 | ubuntu-24.04 | debian-11 | centos-7 |
|---|---|---|---|---|---|---|
| hosts (tests passed / wall) | pass 24 / 114 s | pass 52 / 168 s | pass 26 / 114 s | pass 28 / 111 s | pass 29 / 126 s | pass 25 / 136 s |
| compat (tests passed / wall) | pass 3 / 17 s | pass 10 / 18 s | pass 3 / 12 s | pass 4 / 17 s | pass 3 / 10 s | pass 3 / 13 s |

| Job | Result | Wall | Notes |
|---|---|---|---|
| static-server | pass | 1 s (cached build) | fully static, x86-64 baseline, mimalloc; release-id 0.1.0-dev, protocol 1, snapshot ghostty-vt-1.1.0/snapshot-v1 |
| display | pass | 25 s | display (Xvfb + headless Weston), clipboard, x11_input, x11_drop, x11_image_paste, wayland_smoke all ok |
| perf | pass | 68 s | every budget met (below) |
| fuzz | **fail** | 545 s | `config` target crashes (below); the other 7 targets ran 60 s each clean |
| release | pass | 139 s | package in builder image, check-release (incl. audit-elf) passed, smoke under Xvfb and Weston passed, no disallowed dlopen |
| extra: `neno --test display` (container + Xvfb, in no CI job) | pass | 16 s | `a_window_shows_a_live_session_on_almalinux_9` ok |

Flakes: none. Failures: 1 (fuzz `config`). Environment problems: none.

## Failure: fuzz target `config` (fixed in 12f219c: `paths()` splits only at the first 8 dots) — shift overflow in `[keys]` path lookup

```
thread '<unnamed>' panicked at crates/neno-client-core/src/config/keys.rs:261:27:
attempt to shift left with overflow
```
Input: `fuzz/artifacts/config/crash-14daff3cb05d5d9d3c1a52df4456d7ccf6bd6555` (kept as `fuzz/regressions/config/keys-id-with-more-dots-than-a-mask-has-bits` by the fix, 12f219c): a `[keys]` table with a quoted key whose ID has many dots (`"=tz%%…ab.................= { p.......…_s..............new" = "Strl+Shift+N"`).
Rerun alone (`cargo fuzz run --sanitizer=none --fuzz-dir fuzz --target-dir target/fuzz config <input>`): fails again, deterministically → **failure**.

Diagnosis: `paths(id)` in `config/keys.rs` caps the number of split masks at `1 << min(parts-1, 8)`, but the inner loop still tests `mask & (1 << (index - 1))` for every part of the ID. For an ID with 66 or more dot-separated parts, `index - 1 >= 64` and `1usize << 64` overflows. With debug assertions (cargo-fuzz builds, dev builds, `cargo test`) `neno` panics while checking/loading any config whose `[keys]` has such an ID; in the release profile (no overflow checks) the shift wraps and it silently computes wrong paths (no crash). Fix idea: only test bits below the cap (e.g. `index - 1 < 8 && mask & (1 << (index-1)) != 0`, or `checked_shl`), plus the regression input and a unit test.

## Perf (release builds, loaded machine: load avg 8.8–9.4)

| Measurement | Measured | Budget | Result |
|---|---:|---:|---|
| cold-start (first frame, no network) | 25.3 ms | ≤ 300 ms | met |
| client-idle-rss | 24.8 MiB | ≤ 80 MiB | met |
| worker-idle-rss | 5.0 MiB | ≤ 10 MiB | met |
| client-idle-cpu | 0.00 % | < 1 % core | met |
| worker-idle-cpu | 0.00 % | < 1 % core | met |
| server-size (stripped) | 5.4 MiB | ≤ 15 MiB | met |
| client-size (stripped, embedded server + fonts) | 31.7 MiB | ≤ 50 MiB | met |
| input-to-pty p95 | 0.6 ms (p50 0.48) | ≤ 10 ms | met |
| attach (small live Session, container Host) | 28.6 ms median (max 119.6) | ≤ 500 ms | met |

Full report: `target/perf/report.md`.

## Notes

- Since this run: `ci display` also runs `neno --test display` (2376dfe), so the gap below is closed.

- `neno:doctor_hosts` has one test, named `…_on_ubuntu_24_04`, so it runs only in that distro's job (0 tests elsewhere) — by design.
- `neno:display` is in `CONTAINER_TESTS` but `ci hosts` runs without a display, so it is always filtered out there, and `ci display` runs only neno-platform's tests; no CI job runs it. Run by hand above: passes.
- Cleanup: no container of mine left; the running `neno-host-almalinux-9` container (created 11:55) and `/tmp/neno-walkthrough-*` belong to V3. `/tmp/neno-1000` (an `instance-_553.socket` from 11:45, likely the perf run's Xvfb `neno` instance socket dir, possibly V3's) was left in place because ownership is unclear. `df -h /`: 845 G free (12 % used).
