# Validation of the four specs

What was checked after every ticket of `neno-mvp`, `themes`, `command-palette` and `recipes` had been merged into `integration/all-specs`, and what the later rounds closed.

## What was run

- **Traceability** (read-only, at 11c5e9e, after the review fix pass): every acceptance criterion of every ticket mapped to the tests that check it, with a verdict (covered, weak, manual, uncovered). Four files:
  `trace-mvp-01-14.md`, `trace-mvp-15-28.md`, `trace-mvp-29-42.md`, `trace-themes-palette-recipes.md`.
- **CI matrix** (`ci-matrix.md`, at 11c5e9e): every `cargo xtask ci` job run locally: `hosts` and `compat` on all six distros, `static-server`, `display`, `perf`, `fuzz`, `release`. All passed except `fuzz` (`config`: a shift overflow in `[keys]`).
- **Live walkthrough** (`walkthrough.md`, on 564e0fc plus its own fixes): the real `neno` on Xvfb against container Hosts, 13 steps on almalinux-9, steps 1–3 on ubuntu-24.04 and centos-7 (`cargo xtask ci walkthrough`). Screenshots are not committed.

## Totals

338 criteria. At 11c5e9e: 312 covered, 19 weak, 4 manual, 3 uncovered. After the later rounds: **333 covered, 1 weak, 4 manual, 0 uncovered**. The trace tables show the final tree: each row a later round closed says so in its note ("Closed after validation"), with the new tests.

- Still weak: MVP 08, real Starship. `starship_works_as_without_neno` runs only with `NENO_STARSHIP`, which no job sets; a Starship-like prompt is tested.
- Manual by design, left unticked in their tickets: MVP 23 (IME, checklist K3, K4), MVP 25 (GNOME title bar, S2, S3), MVP 34 (GNOME/KDE screenshot paste, C3), MVP 42 (a Release records the checklist; none recorded yet). The checklist is `docs/release-checklist.md`.

## What the later rounds closed

- **be133f2** (server and client-core test gaps): MVP 02 (a worker refuses to detach once a thread runs; the hostname fallback for the machine key), 06 (a detached idle worker never wakes up; overnight is checklist E5), 07 (journal sync cadence; snapshot commit order), 09 (journal replayed without side effects), 15 (only workers remain after the bridges exit), 17 (features a Hello leaves out are skipped), recipes 01 (the run stops when the Session Ends).
- **564e0fc** (GUI, xtask and docs test gaps): MVP 13 (ssh_config warnings shown in the window: a product fix), 20, 21 (winit pin from `cargo metadata`; glyph cache hits), 33 (a Drop's path shown, not typed, after its Tab closed or its Session was Recovered), 38, 39, 40, themes 01 (a background Tab repainted), palette 01, recipes 03, recipes 07.
- **89ff9bc** (walkthrough): a product fix, the whole frame presented after an X11 Expose (ade247e, display test `x11_expose`).
- **50728dc** (validation fixes, `fix/validation`): the fuzz `config` crash (12f219c, with a regression input), `ci display` running `neno --test display` (2376dfe), a bridge failing at once says why (0a9660c, the `reconnect` flake), steadier `saved_state` and `alerts` tests, checklist item E5.
