# 05: Per-Host Themes

**Spec:** `.scratch/themes/spec.md`

**What to build:** A Host can have its own Theme, so a production Host's window looks different from everything else, chrome included.

**Blocked by:** 02 (Chrome takes its colours from the Theme), neno-mvp 26 (One window per Host, and the host picker)

**Status:** resolved

- [x] A `theme` setting in a Host's entry overrides the default for that Host's window, chrome included.
- [x] A Host without its own Theme uses the default Theme.
- [x] A Host that is only a `~/.ssh/config` alias can have an entry holding just the alias and its Theme.
- [x] The configuration skill covers per-Host Themes, and CI checks the examples.

## Comments

- `ConfigEdit::set_host` (the Add host form) leaves a Host's `theme` as it is; the picker (ticket 06) writes it with `ConfigEdit::set(&["hosts", name, "theme"], …)`, which creates a minimal entry for an alias-only Host (tested in `config_edit.rs`).
- Verified at Seam 2 in `crates/neno/tests/windows.rs` (title bar and terminal pixels of two Host windows, and saves that change one Host's Theme or the default); no golden image for a per-Host Theme (the Theme goldens already cover the drawing).
- A Host's `theme` is checked against the bundled Themes only, like the top-level one; themes 04 extends both through the same `config/theme.rs` check.
- Resolved: merged into integration/all-specs in 9197ddc (branch ticket/T05); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
- Fix pass 7f55a47 (merged in 11c5e9e): a Host `theme` naming no Theme falls back to the default with a warning (`config_theme::a_host_theme_that_does_not_exist_is_a_warning_at_the_host`).
