# 06: Approval, and running commands from the GUI

**Spec:** `.scratch/recipes/spec.md`

**What to build:** Opening a Recipe can now run its commands, but only after the user has seen and approved them, and again whenever they change. Coding agents can edit the config file, so this is the guard against a silent edit (ADR 0017).

**Blocked by:** 05 (Opening Recipes from the GUI (Tabs only))

**Status:** resolved

- [x] Before commands run, a dialog lists each Tab's Host, starting directory and commands, with 'Run', 'Open without running' and 'Cancel'.
- [x] 'Run' opens the Recipe with its commands, 'Open without running' opens the Tabs without commands, and 'Cancel' opens nothing.
- [x] An approval is stored in the Workspace state file, keyed by the Recipe name and a hash of every Tab's Host, starting directory and commands.
- [x] Unchanged content never asks again on this computer. Any change to a command, Host or starting directory asks again.
- [x] Reopening a Recipe that creates no new Sessions runs nothing and asks nothing.
- [x] Tested at the GUI seam: golden images of the dialog, each choice's outcome, and asking again after a change.

## Comments

- Approval is asked per window, once that Host's part knows (by listing its Sessions) that it would create a Session with commands; one answer covers every window of the same opening (`WindowRequest::RecipeAnswered`). Tabs on another Host that run nothing open without waiting for the answer, so "Cancel" can't undo those.
- "Cancel" closes a window left with no Tab and nothing waiting (one opened for the Recipe); a window with Tabs stays.
- Enter presses "Open without running" (the default button), not "Run": the dialog appears asynchronously, once a Host connects, while the user may be typing.
- One approval is kept per Recipe name (the latest content approved); switching back to older content asks again.
- A dialog listing many Tabs can be taller than a small window (the widget kit doesn't scroll dialogs).
- "Run Recipe commands again" (ticket 07) should use `RecipeApprovals` + `recipes::approval_hash` and the same dialog (`approval_dialog` in `app/connection/recipes.rs`).
- Resolved: merged into integration/all-specs in 86a61b4 (branch ticket/R06); acceptance criteria traced in .scratch/validation/trace-themes-palette-recipes.md.
- Fix pass 2a9cf02 (merged in 11c5e9e): the approval hash also covers where each Host connects.
- Fix pass f407b82 (merged in 11c5e9e): a notice names the Tabs whose commands did not run (`recipes::tests::the_notice_names_the_tabs_whose_commands_did_not_run`).
