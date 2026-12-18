# 08: Recipe failures show as Alerts

**Spec:** `.scratch/recipes/spec.md`

**What to build:** When a Recipe command fails, the user sees it the way they see any Alert: on the Tab, on the desktop, and in the new-tab menu if the Session is detached.

**Blocked by:** 01 (The worker runs a Tab's commands at the prompt), neno-mvp 36 (Alerts)

**Status:** resolved

- [x] A Recipe-failure Alert marks a background Tab and raises a desktop notification naming the command and its exit status.
- [x] A detached Session with a Recipe-failure Alert is marked in the new-tab menu.
- [x] The Tab being looked at gets no extra Alert, as with other Alerts.
- [x] Tested at the GUI seam with a failing command in a background Tab and in a detached Session.

## Comments

- No product code changed: the worker's failure Alert (R01) already reaches the window through M36's path. The notification reads `<Tab> on <Host>` / ``A command failed: `cmd` exited with status N. …``. Tests: four Recipe-failure cases in `crates/neno/tests/alerts.rs` (Sessions made by `neno-server session create --recipe --tab --command`, attached through the new-tab menu, since the Recipe GUI (05–07) isn't built).
- A real desktop notification daemon is not exercised (WSLg has none); the tests use the window's fake Notifier.
- Resolved: merged into integration/all-specs in a6468b2 (branch ticket/R08); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
