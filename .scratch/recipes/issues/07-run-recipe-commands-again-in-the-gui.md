# 07: 'Run Recipe commands again' in the GUI

**Spec:** `.scratch/recipes/spec.md`

**What to build:** After a reboot, or whenever a Recipe's long-running commands have stopped, the user can restart them in one step from the Tab, under the same approval rule.

**Blocked by:** 02 (Running a Tab's commands again (worker)), 06 (Approval, and running commands from the GUI)

**Status:** resolved

- [x] 'Run Recipe commands again' applies only in a Tab whose Session records a Recipe and Tab that still exist in the config file.
- [x] It needs the Host connected and Control, and is hidden otherwise, following the palette's applicability rules.
- [x] It uses the Recipe Tab's current commands from the config file, and follows ticket 06's approval rule.
- [x] A run already in progress is reported to the user, not queued.
- [x] Tested at the GUI seam, including a deleted Recipe hiding the command.

## Comments

- The Session's Recipe link reaches the window in the `Attached` reply (new field `recipe = 140`, `AttachedSession::recipe()`); a worker of an older Release sends none, so the command stays hidden there.
- "Host not connected" follows the palette's rule (shown disabled, not hidden), as for every command that needs the Host; the GUI tests cover a deleted Recipe, a deleted Tab, a Tab no Recipe created and a read-only Tab hiding it, not a disconnected Host.
- Approval reuses ticket 06's hash over the whole Recipe; the run-again dialog lists every Tab and has only Cancel (Enter) and Run. A Tab without commands gets a banner instead of a run.
- `TabContext.read_only` is filled from `AttachedSession::in_control()` here (M29 isn't merged yet); M29 may replace it.
- Resolved: merged into integration/all-specs in 86a61b4 (branch ticket/R07); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
- Fix pass a9fc68d (merged in 11c5e9e): commands run again only in a Tab still on the Recipe Tab's Host; 2a9cf02's approval hash covers where each Host connects.
- Validation (564e0fc, cf87971): `registry::run_recipe_commands_again_needs_a_recipe_tab_with_control` checks it is disabled while the Host is not connected.
